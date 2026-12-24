//! The default-stack reference transport: hyper's HTTP/1.1 client over a legacy
//! connection, used as the *control* — the baseline "what a normal client sees" stack
//! that the raw and frame transports are diffed against. Its request is what the
//! fingerprint layer would send without hand-serialisation, so a divergence between this
//! transport and the raw one is itself evidence (header order, smuggling, response
//! splitting).

use async_trait::async_trait;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;

use crate::error::{Error, Result};
use crate::transport::{Request, Response, Transport};

/// HTTP/1.1 via hyper-util's legacy client.
#[derive(Debug, Default)]
pub struct HyperTransport;

impl HyperTransport {
    fn port(&self, req: &Request) -> u16 {
        if req.port != 0 { req.port } else { 80 }
    }
}

#[async_trait]
impl Transport for HyperTransport {
    fn name(&self) -> String {
        "hyper_default".to_string()
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        let start = std::time::Instant::now();
        let port = self.port(req);

        // Scope resolution and the budget check happened above this layer; the connector
        // below dials the same address the scope layer resolved (no second scope check,
        // same host:port).
        let connector = hyper_util::client::legacy::connect::HttpConnector::new();
        let client: Client<_, http_body_util::Full<bytes::Bytes>> =
            Client::builder(TokioExecutor::new()).build(connector);

        let mut builder = http::Request::builder().method(req.method.as_str()).uri(format!("http://{}:{}{}", req.host, port, req.path));
        for (name, value) in &req.headers {
            let (n, v) = (
                http::HeaderName::from_bytes(name.as_bytes()).map_err(|e| Error::transport("hyper_default", format!("header name: {e}")))?,
                http::HeaderValue::from_str(value).map_err(|e| Error::transport("hyper_default", format!("header value: {e}")))?,
            );
            builder = builder.header(n, v);
        }
        let request = builder
            .body(http_body_util::Full::new(bytes::Bytes::from(req.body.clone())))
            .map_err(|e| Error::transport("hyper_default", format!("request: {e}")))?;

        let response = client
            .request(request)
            .await
            .map_err(|e| Error::transport("hyper_default", format!("request: {e}")))?;
        let (parts, body) = response.into_parts();
        let body = http_body_util::BodyExt::collect(body)
            .await
            .map_err(|e| Error::transport("hyper_default", format!("body: {e}")))?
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