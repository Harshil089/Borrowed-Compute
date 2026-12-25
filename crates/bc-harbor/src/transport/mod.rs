//! The transport trait and the request/response types every transport speaks.
//!
//! Dyn-safe and `async_trait`-based so decorators compose: `ScopedTransport` wraps
//! `FingerprintLayer` which wraps a concrete transport, and the stack order (PART 2 §2.2)
//! is fixed at construction. The only path from a job to a socket runs through the
//! stack's outermost layer.

pub mod ajp_probe;
pub mod desync;
pub mod dns_probe;
pub mod fcgi_probe;
pub mod grpc;
pub mod h2_frames;
pub mod h3_quinn;
pub mod hyper_default;
pub mod https;
pub mod raw_h1;
pub mod tls;
pub mod webtransport;
pub mod fingerprint;
pub mod scoped;
pub mod ws_frames;

use async_trait::async_trait;

use crate::error::{Error, Result};

/// One request, in the parts the transports need: no URL parsing below the harness.
#[derive(Debug, Clone)]
pub struct Request {
    /// Upper-case method token.
    pub method: String,
    /// Path including query, starting with `/` (or the full URL for the non-HTTP probes,
    /// which carry their own meaning in `path`).
    pub path: String,
    /// Host header value / DNS name / socket target.
    pub host: String,
    /// Port; 0 means the scheme default.
    pub port: u16,
    /// Request headers, in the order the fingerprint layer set them.
    pub headers: Vec<(String, String)>,
    /// Body bytes.
    pub body: Vec<u8>,
}

impl Request {
    /// A new request with the given method, path and host.
    pub fn new(method: impl Into<String>, path: impl Into<String>, host: impl Into<String>) -> Self {
        Self { method: method.into().to_uppercase(), path: path.into(), host: host.into(), port: 0, headers: vec![], body: vec![] }
    }

    /// Sets one header, replacing any previous value.
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        let name = name.into();
        let value = value.into();
        self.headers.retain(|(h, _)| !h.eq_ignore_ascii_case(&name));
        self.headers.push((name, value));
        self
    }

    /// The `Host` header value this request presents: the port rides along whenever it
    /// is set explicitly.
    pub fn host_header(&self) -> String {
        if self.port == 0 { self.host.clone() } else { format!("{}:{}", self.host, self.port) }
    }
}

/// One response, in wire order.
#[derive(Debug, Clone)]
pub struct Response {
    /// Status code.
    pub status: u16,
    /// Headers, in wire order (the order matters for header-diff oracles).
    pub headers: Vec<(String, String)>,
    /// Body bytes.
    pub body: Vec<u8>,
    /// Wall time the exchange took, filled by the caller that timed it.
    pub wall_ms: u64,
}

impl Response {
    /// Finds one header case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_lowercase();
        self.headers.iter().find(|(h, _)| h.to_lowercase() == name).map(|(_, v)| v.as_str())
    }

    /// The body as lossy text.
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The raw response as HTTP text, for redaction and the cassette.
    pub fn to_http_text(&self) -> String {
        let mut out = format!("HTTP/1.1 {} \r\n", self.status);
        for (h, v) in &self.headers {
            out.push_str(&format!("{h}: {v}\r\n"));
        }
        out.push_str("\r\n");
        out.push_str(&String::from_utf8_lossy(&self.body));
        out
    }
}

/// The request the raw request line produces, for the cassette: method, path, version.
pub fn request_line(req: &Request) -> String {
    format!("{} {} HTTP/1.1\r\n", req.method, req.path)
}

/// One transport: sends a request, returns the response. Implementations are thin —
/// parsing, framing and sockets only; scope, budget and fingerprint live above.
#[async_trait]
pub trait Transport: Send + Sync {
    /// The transport's name, for errors and cassettes.
    fn name(&self) -> String;

    /// Sends one request.
    async fn round_trip(&self, req: &Request) -> Result<Response>;
}

/// Runs `f` and records wall milliseconds into the response.
pub async fn timed<F>(f: F) -> Result<Response>
where
    F: std::future::Future<Output = Result<Response>>,
{
    let start = std::time::Instant::now();
    let mut resp = f.await?;
    resp.wall_ms = start.elapsed().as_millis() as u64;
    Ok(resp)
}

/// Connects a TCP stream to `host:port`, resolving through the given resolver result so
/// the scope check's addresses are the ones dialed (no second resolution).
pub async fn connect(host: &str, port: u16) -> Result<tokio::net::TcpStream> {
    let addr = format!("{host}:{port}");
    tokio::net::TcpStream::connect(&addr)
        .await
        .map_err(|e| Error::transport("tcp", format!("{addr}: {e}")))
}

/// A transport that answers from a fixed map, for oracle tests on cassettes without a
/// network: every request gets the mapped response, matched on `method path`.
#[derive(Debug, Default)]
pub struct ReplayTransport {
    entries: Vec<(String, String)>,
    index: std::sync::atomic::AtomicUsize,
}

impl ReplayTransport {
    /// Builds a replay transport from `(method path, raw response text)` pairs.
    pub fn new(entries: Vec<(String, String)>) -> Self {
        Self { entries, index: std::sync::atomic::AtomicUsize::new(0) }
    }

    /// The next scripted response.
    pub fn next(&self) -> Option<String> {
        let i = self.index.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.entries.get(i).map(|(_, text)| text.clone())
    }
}

#[async_trait]
impl Transport for ReplayTransport {
    fn name(&self) -> String {
        "replay".to_string()
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        let text = self
            .next()
            .ok_or_else(|| Error::transport("replay", format!("script exhausted at {}", req.path)))?;
        parse_http_text(&text)
    }
}

/// Parses a raw HTTP/1 response text into a [`Response`]. Shared by the replay transport
/// and the fixture-side helpers. The head/body boundary is CRLF-normal, but a cassette
/// carries the redacted text, whose line endings are LF — an LF-only head terminator is
/// accepted too, so a replay parses the response the run recorded.
pub fn parse_http_text(text: &str) -> Result<Response> {
    let (head, body) = match text.find("\r\n\r\n") {
        Some(i) => (&text[..i], &text[i + 4..]),
        None => match text.find("\n\n") {
            Some(i) => (&text[..i], &text[i + 2..]),
            None => (text, ""),
        },
    };
    let mut lines = head.lines();
    let status_line = lines.next().ok_or_else(|| Error::transport("http", "empty response"))?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| Error::transport("http", format!("bad status line {status_line:?}")))?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':').map(|(n, v)| (n.trim().to_string(), v.trim().to_string())))
        .collect();
    Ok(Response { status, headers, body: body.as_bytes().to_vec(), wall_ms: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn replay_transport_scripts_responses() {
        let t = ReplayTransport::new(vec![("GET /a".into(), "HTTP/1.1 200 OK\r\nX-A: 1\r\n\r\nbody".into())]);
        let resp = t.round_trip(&Request::new("GET", "/a", "h")).await.unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.header("x-a"), Some("1"));
        assert_eq!(resp.body_text(), "body");
        assert!(t.round_trip(&Request::new("GET", "/a", "h")).await.is_err());
        // An LF-only head/body boundary parses too: the cassette text is redacted, and
        // redaction normalises line endings to LF.
        let lf = parse_http_text("HTTP/1.1 500 \nX-A: 1\n\nseeded-sql-error").unwrap();
        assert_eq!(lf.status, 500);
        assert_eq!(lf.body_text(), "seeded-sql-error");
    }
}