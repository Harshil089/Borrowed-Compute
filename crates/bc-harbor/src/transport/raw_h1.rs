//! Raw HTTP/1.1 over TCP: the request is serialised by hand, so every byte of the
//! request line and header block is under our control (request-smuggling and
//! header-order oracles depend on it). TLS via tokio-rustls when the port is 443 or the
//! caller pins the TLS variant.
//!
//! Certificates are accepted on trust here and re-checked by the certificate-chain
//! probe: the transport layer never fails a probe on chain questions.

use std::sync::Arc;

use async_trait::async_trait;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::{Error, Result};
use crate::transport::{connect, Request, Response, Transport};

/// HTTP/1.1 over a plain or TLS TCP socket.
#[derive(Debug, Default)]
pub struct RawH1 {
    /// When true, wrap the socket in TLS (constructed with [`RawH1::tls`]).
    tls: bool,
}

impl RawH1 {
    /// A plain-HTTP transport.
    pub fn plain() -> Self {
        Self { tls: false }
    }

    /// A TLS transport (ALPN offered as `http/1.1` only: the raw layer never negotiates
    /// H2; the H2 and H3 transports own those).
    pub fn tls() -> Self {
        Self { tls: true }
    }

    fn port(&self, req: &Request) -> u16 {
        if req.port != 0 {
            req.port
        } else if self.tls {
            443
        } else {
            80
        }
    }
}

#[async_trait]
impl Transport for RawH1 {
    fn name(&self) -> String {
        if self.tls { "raw_h1_tls".to_string() } else { "raw_h1".to_string() }
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        let port = self.port(req);
        let stream = connect(&req.host, port).await?;

        // Serialise by hand: request line, then headers in fingerprint order, Host
        // included, then a blank line and the body.
        let mut out = crate::transport::request_line(req);
        let mut host_seen = false;
        for (name, value) in &req.headers {
            out.push_str(&format!("{name}: {value}\r\n"));
            host_seen |= name.eq_ignore_ascii_case("host");
        }
        if !host_seen {
            out.push_str(&format!("host: {}\r\n", req.host_header()));
        }
        out.push_str("connection: close\r\n");
        if !req.body.is_empty() {
            out.push_str(&format!("content-length: {}\r\n", req.body.len()));
        }
        out.push_str("\r\n");

        let mut io: Box<dyn BiIo> = if self.tls {
            let config = tls_config()?;
            let tls = tokio_rustls::TlsConnector::from(Arc::new(config));
            let name = rustls::pki_types::ServerName::try_from(req.host.clone())
                .map_err(|e| Error::transport("raw_h1_tls", format!("server name: {e}")))?;
            let tls_stream = tls.connect(name, stream).await.map_err(|e| Error::transport("raw_h1_tls", e.to_string()))?;
            Box::new(tls_stream)
        } else {
            Box::new(stream)
        };
        io.write_all(out.as_bytes()).await.map_err(|e| Error::transport(self.name(), e.to_string()))?;
        if !req.body.is_empty() {
            io.write_all(&req.body).await.map_err(|e| Error::transport(self.name(), e.to_string()))?;
        }

        // Read the head byte-exact (binary bodies stay bytes), then the body.
        let mut head = Vec::new();
        loop {
            let mut byte = [0u8; 1];
            io.read_exact(&mut byte).await.map_err(|e| Error::transport(self.name(), format!("status line: {e}")))?;
            head.push(byte[0]);
            if head.ends_with(b"\r\n\r\n") {
                break;
            }
            if head.len() > 16 * 1024 {
                return Err(Error::transport(self.name(), "status line over 16 KiB"));
            }
        }
        let sep = find_sep(&head);
        let head_text = String::from_utf8_lossy(&head[..sep.0]).into_owned();
        let body_prefix = head[sep.1..].to_vec();
        let mut lines = head_text.lines();
        let status_line = lines.next().unwrap_or_default().to_string();
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Error::transport(self.name(), format!("bad status line {status_line:?}")))?;
        let headers: Vec<(String, String)> = lines
            .skip(1)
            .filter_map(|l| l.split_once(':').map(|(n, v)| (n.trim().to_string(), v.trim().to_string())))
            .collect();
        let header_of = |name: &str| headers.iter().find(|(h, _)| h.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());

        let mut body = body_prefix;
        if let Some(len) = header_of("content-length").and_then(|v| v.parse::<usize>().ok()) {
            let mut extra = vec![0u8; len.saturating_sub(body.len())];
            io.read_exact(&mut extra).await.map_err(|e| Error::transport(self.name(), format!("body: {e}")))?;
            body.extend_from_slice(&extra);
        } else if header_of("transfer-encoding").as_deref() == Some("chunked") {
            body = read_chunked(&mut io).await?;
        } else {
            // Until close.
            let mut more = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                let n = io.read(&mut buf).await.map_err(|e| Error::transport(self.name(), format!("body: {e}")))?;
                if n == 0 {
                    break;
                }
                more.extend_from_slice(&buf[..n]);
            }
            body.extend_from_slice(&more);
        }

        Ok(Response { status, headers, body, wall_ms: 0 })
    }
}

/// Object-safe plain-or-TLS socket.
pub(crate) trait BiIo: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}

impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> BiIo for T {}

/// Locates the `\r\n\r\n` boundary: `a` ends the head, `b` starts the body.
fn find_sep(head: &[u8]) -> (usize, usize) {
    for i in 0..head.len().saturating_sub(3) {
        if &head[i..i + 4] == b"\r\n\r\n" {
            return (i, i + 4);
        }
    }
    (head.len(), head.len())
}

/// Reads one `\n`-terminated line, byte-exact.
async fn read_line(io: &mut dyn BiIo) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    loop {
        let mut byte = [0u8; 1];
        io.read_exact(&mut byte).await.map_err(|e| Error::transport("raw_h1", format!("chunk line: {e}")))?;
        line.push(byte[0]);
        if line.ends_with(b"\n") {
            break;
        }
    }
    Ok(line)
}

/// Reads a chunked body to the terminating zero-size chunk.
async fn read_chunked(io: &mut dyn BiIo) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let size_line = read_line(io).await?;
        let text = String::from_utf8_lossy(&size_line).into_owned();
        let size = usize::from_str_radix(text.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|e| Error::transport("raw_h1", format!("chunk size {text:?}: {e}")))?;
        if size == 0 {
            // Trailing CRLF, then optional trailers to the blank line.
            let _ = read_line(io).await?;
            break;
        }
        let mut chunk = vec![0u8; size];
        io.read_exact(&mut chunk).await.map_err(|e| Error::transport("raw_h1", format!("chunk: {e}")))?;
        body.extend_from_slice(&chunk);
        let _ = read_line(io).await?; // CRLF after the chunk
    }
    Ok(body)
}

/// A TLS config with the profile's trust posture: certificates accepted on trust,
/// re-checked by the certificate-chain probe.
pub(crate) fn tls_config() -> Result<rustls::ClientConfig> {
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

    let config = rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAny))
        .with_no_client_auth();
    Ok(config)
}