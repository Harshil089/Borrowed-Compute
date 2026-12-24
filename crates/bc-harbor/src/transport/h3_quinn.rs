//! HTTP/3 over QUIC, via quinn + h3-quinn + h3.
//!
//! One connection per request: the endpoint is created per exchange so the QUIC
//! connection ID, ALPN offer and transport parameters are pinned to the profile and
//! never shared between probes. The verifier accepts on trust — chain questions belong
//! to the certificate probes, not the transport.
//!
//! API shape (h3 0.0.9, verified against the crate source): `h3::client::new(conn)` is
//! async and yields `(driver, send_request)`; the driver only closes the connection,
//! quinn drives the streams internally, so the driver is held for its lifetime and not
//! polled. `send_request` takes an `http::Request<()>`; the body travels via
//! `send_data(Bytes)` and `finish()`. The response arrives as `http::Response<()>` and
//! the body via `recv_data()` chunks until `None`.

use std::sync::Arc;

use async_trait::async_trait;
use bytes::Buf as _;

use crate::error::{Error, Result};
use crate::transport::{Request, Response, Transport};

/// HTTP/3 over QUIC.
#[derive(Debug, Default)]
pub struct H3Quinn {
    /// The profile name stamped into the error and cassette trail.
    profile: String,
}

impl H3Quinn {
    /// Pins a profile name (QUIC parameters come from the pinned profile).
    pub fn new(profile: impl Into<String>) -> Self {
        Self { profile: profile.into() }
    }

    fn port(&self, req: &Request) -> u16 {
        if req.port != 0 { req.port } else { 443 }
    }

    /// A client config accepting certificates on trust, chain checks delegated to the
    /// certificate probes.
    pub fn client_config() -> Result<rustls::ClientConfig> {
        use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
        use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
        use rustls::{DigitallySignedStruct, SignatureScheme};

        #[derive(Debug)]
        struct AcceptAny;

        impl ServerCertVerifier for AcceptAny {
            fn verify_server_cert(
                &self,
                _end_entity: &CertificateDer<'_>,
                _intermediates: &[CertificateDer<'_>],
                _server_name: &ServerName<'_>,
                _ocsp_response: &[u8],
                _now: UnixTime,
            ) -> std::result::Result<ServerCertVerified, rustls::Error> {
                Ok(ServerCertVerified::assertion())
            }

            fn verify_tls12_signature(
                &self,
                _message: &[u8],
                _cert: &CertificateDer<'_>,
                _dss: &DigitallySignedStruct,
            ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
                Ok(HandshakeSignatureValid::assertion())
            }

            fn verify_tls13_signature(
                &self,
                _message: &[u8],
                _cert: &CertificateDer<'_>,
                _dss: &DigitallySignedStruct,
            ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
                Ok(HandshakeSignatureValid::assertion())
            }

            fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
                vec![
                    SignatureScheme::RSA_PSS_SHA256,
                    SignatureScheme::RSA_PSS_SHA384,
                    SignatureScheme::RSA_PSS_SHA512,
                    SignatureScheme::ECDSA_NISTP256_SHA256,
                    SignatureScheme::ECDSA_NISTP384_SHA384,
                    SignatureScheme::ED25519,
                ]
            }
        }

        Ok(rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny))
            .with_no_client_auth())
    }
}

#[async_trait]
impl Transport for H3Quinn {
    fn name(&self) -> String {
        format!("h3_quinn({})", self.profile)
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        let start = std::time::Instant::now();
        let port = self.port(req);

        // Endpoint on an ephemeral port. ALPN rides on the rustls config (quinn 0.11
        // reads it off the converted client config), so "h3" is offered exactly once.
        let mut endpoint = quinn::Endpoint::client("[::]:0".parse().expect("valid socket address"))
            .map_err(|e| Error::transport(self.name(), format!("endpoint: {e}")))?;
        let mut crypto = Self::client_config()?;
        crypto.alpn_protocols = vec![b"h3".to_vec()];
        let quic_config = quinn::crypto::rustls::QuicClientConfig::try_from(crypto)
            .map_err(|e| Error::transport(self.name(), format!("quic config: {e}")))?;
        let client_config = quinn::ClientConfig::new(Arc::new(quic_config));
        endpoint.set_default_client_config(client_config);

        // Connect: the scope layer resolved the host already; this re-resolves only the
        // literal (or asks the resolver for the same name), and the socket target is the
        // host:port the request carries.
        let addr = tokio::net::lookup_host((req.host.as_str(), port))
            .await
            .map_err(|e| Error::transport(self.name(), format!("resolve: {e}")))?
            .next()
            .ok_or_else(|| Error::unresolved(req.host.clone()))?;
        let quic_conn = endpoint
            .connect(addr, req.host.as_str())
            .map_err(|e| Error::transport(self.name(), format!("connect: {e}")))?
            .await
            .map_err(|e| Error::transport(self.name(), format!("connect: {e}")))?;

        let quic = h3_quinn::Connection::new(quic_conn);
        // The driver closes the connection when every sender drops; quinn drives the
        // streams, so the driver is held (not polled) for the exchange's lifetime.
        let (_driver, mut send_request) = h3::client::new(quic)
            .await
            .map_err(|e| Error::transport(self.name(), format!("h3 client: {e}")))?;

        // The request: method, absolute URI, headers in fingerprint order, body ().
        let mut builder = http::Request::builder()
            .method(req.method.parse::<http::Method>().map_err(|e| Error::transport(self.name(), format!("method: {e}")))?);
        for (name, value) in &req.headers {
            let (n, v) = (
                http::HeaderName::from_bytes(name.as_bytes()).map_err(|e| Error::transport(self.name(), format!("header name: {e}")))?,
                http::HeaderValue::from_str(value).map_err(|e| Error::transport(self.name(), format!("header value: {e}")))?,
            );
            builder = builder.header(n, v);
        }
        let uri = format!("https://{}:{}{}", req.host, port, req.path);
        let parts = builder
            .uri(uri.parse::<http::Uri>().map_err(|e| Error::transport(self.name(), format!("uri: {e}")))?);
        let parts = parts.body(()).map_err(|e| Error::transport(self.name(), format!("request: {e}")))?;

        let mut stream = send_request
            .send_request(parts)
            .await
            .map_err(|e| Error::transport(self.name(), format!("send: {e}")))?;

        // Body first (the server may read it before answering), then finish, then the
        // response and its body.
        if !req.body.is_empty() {
            stream
                .send_data(bytes::Bytes::from(req.body.clone()))
                .await
                .map_err(|e| Error::transport(self.name(), format!("body: {e}")))?;
        }
        stream
            .finish()
            .await
            .map_err(|e| Error::transport(self.name(), format!("finish: {e}")))?;

        let response = stream
            .recv_response()
            .await
            .map_err(|e| Error::transport(self.name(), format!("response: {e}")))?;
        let status = response.status().as_u16();
        let headers: Vec<(String, String)> = response
            .headers()
            .iter()
            .map(|(name, value)| (name.as_str().to_string(), value.to_str().unwrap_or_default().to_string()))
            .collect();

        let mut body_bytes: Vec<u8> = Vec::new();
        while let Some(chunk) = stream
            .recv_data()
            .await
            .map_err(|e| Error::transport(self.name(), format!("read: {e}")))?
        {
            let mut chunk = chunk;
            while chunk.has_remaining() {
                body_bytes.extend_from_slice(chunk.chunk());
                chunk.advance(chunk.remaining());
            }
        }

        Ok(Response { status, headers, body: body_bytes, wall_ms: start.elapsed().as_millis() as u64 })
    }
}