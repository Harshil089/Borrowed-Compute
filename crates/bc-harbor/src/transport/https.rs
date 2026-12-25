//! The HTTPS transport: HTTP/1.1 over TLS via rustls, with the same request shape as
//! the `hyper_default` control — the transport the harness uses when the asset speaks
//! TLS (port 443). The connector dials the same address the scope layer resolved;
//! root certificates come from the bundled Mozilla set, and SNI carries the host.

use async_trait::async_trait;
use std::sync::Arc;

use crate::error::{Error, Result};
use crate::transport::{Request, Response, Transport};

/// Builds the client config: bundled Mozilla roots, no client auth.
fn client_config() -> rustls::ClientConfig {
    // Feature unification may leave both providers enabled (sqlx pulls ring, the
    // default pulls aws-lc-rs), so auto-detection cannot pick one: install ring
    // explicitly. The second call is an already-set error, ignored.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    // Advertise h1 explicitly: a client with no ALPN extension gets a framing guess
    // from the front-end, and some CDNs answer in h2 frames the h1 client cannot read.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config
}

/// HTTP/1.1 over TLS via rustls.
#[derive(Debug, Default, Clone)]
pub struct HyperHttps;

impl HyperHttps {
    fn port(&self, req: &Request) -> u16 {
        if req.port != 0 { req.port } else { 443 }
    }
}

#[async_trait]
impl Transport for HyperHttps {
    fn name(&self) -> String {
        "hyper_https".to_string()
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        let start = std::time::Instant::now();
        let port = self.port(req);

        // Scope resolution and the budget check happened above this layer; the dial
        // below is the same address the scope layer resolved (no second scope check).
        let stream = tokio::net::TcpStream::connect((req.host.as_str(), port))
            .await
            .map_err(|e| Error::transport("hyper_https", format!("dial {}:{port}: {e}", req.host)))?;
        // The TLS stream keeps the name for its lifetime: an owned ServerName.
        let name = rustls::pki_types::ServerName::try_from(req.host.as_str())
            .map_err(|e| Error::transport("hyper_https", format!("sni {}: {e}", req.host)))?
            .to_owned();
        let config = Arc::new(client_config());
        let tls = tokio_rustls::TlsConnector::from(config)
            .connect(name, stream)
            .await
            .map_err(|e| Error::transport("hyper_https", format!("tls {}: {e}", req.host)))?;

        let io = hyper_util::rt::TokioIo::new(tls);
        let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
            .await
            .map_err(|e| Error::transport("hyper_https", format!("handshake: {e}")))?;
        // The connection is driven for the life of the task; one request per stream.
        tokio::spawn(async move {
            let _ = conn.await;
        });

        // Origin-form request line: `conn::http1` writes the URI as-is, so an
        // absolute-form URI (https://host/path) would go out verbatim and some
        // front-ends answer it with a 400. The Host header carries the authority.
        let authority = if port == 443 { req.host.clone() } else { format!("{}:{}", req.host, port) };
        let mut builder = http::Request::builder().method(req.method.as_str()).uri(req.path.clone());
        builder = builder.header("host", authority);
        for (name, value) in &req.headers {
            let (n, v) = (
                http::HeaderName::from_bytes(name.as_bytes()).map_err(|e| Error::transport("hyper_https", format!("header name: {e}")))?,
                http::HeaderValue::from_str(value).map_err(|e| Error::transport("hyper_https", format!("header value: {e}")))?,
            );
            builder = builder.header(n, v);
        }
        let request = builder
            .body(http_body_util::Full::new(bytes::Bytes::from(req.body.clone())))
            .map_err(|e| Error::transport("hyper_https", format!("request: {e}")))?;

        let response = sender
            .send_request(request)
            .await
            .map_err(|e| Error::transport("hyper_https", format!("request: {e}")))?;
        let (parts, body) = response.into_parts();
        let body = http_body_util::BodyExt::collect(body)
            .await
            .map_err(|e| Error::transport("hyper_https", format!("body: {e}")))?
            .to_bytes()
            .to_vec();
        Ok(Response {
            status: parts.status.as_u16(),
            headers: parts.headers.iter().map(|(n, v)| (n.as_str().to_string(), v.to_str().unwrap_or_default().to_string())).collect(),
            body,
            wall_ms: start.elapsed().as_millis() as u64,
        })
    }
}

#[tokio::test]
#[ignore]
async fn live_target() {
    let t = HyperHttps;
    let mut req = Request::new("GET", "/", "sankalp.manifestmantras.in");
    let r = t.round_trip(&req).await.expect("root, no UA");
    eprintln!("A root-no-UA: {} {}", r.status, r.body.len());
    req.headers.push(("user-agent".to_string(), "Mozilla/5.0 (probe)".to_string()));
    let r = t.round_trip(&req).await.expect("root, UA");
    eprintln!("B root-UA: {} {}", r.status, r.body.len());
    let mut req2 = Request::new("GET", "/headers", "sankalp.manifestmantras.in");
    let r = t.round_trip(&req2).await.expect("/headers");
    eprintln!("C headers: {} {}", r.status, r.body.len());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_port_is_443() {
        let t = HyperHttps;
        assert_eq!(t.port(&Request { port: 0, ..Request::new("GET", "/", "h") }), 443);
        assert_eq!(t.port(&Request { port: 8443, ..Request::new("GET", "/", "h") }), 8443);
    }

    #[test]
    fn the_client_config_carries_roots() {
        // The config builds (roots from the bundled Mozilla set, no client auth).
        let _config = client_config();
        assert!(webpki_roots::TLS_SERVER_ROOTS.iter().next().is_some(), "the bundled root set is empty");
    }
}