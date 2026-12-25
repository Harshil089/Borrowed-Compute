//! Raw reproduction forms (PART 6 §6.3): the wire-level commands a reviewer pastes to
//! reproduce a finding without the harness — openssl s_client, curl with prior knowledge,
//! an h2c frame dump, an ncat script, and a browser page with its headless runner line.
//!
//! Every form is a pure renderer over the request: no sockets, no spawning. The forms
//! carry the same redacted text the cassette holds.

use crate::transport::Request;

/// The `openssl s_client` line that replays a TLS exchange (PART 6 §6.3): SNI and ALPN
/// ride along, and `-connect` keeps the port explicit.
pub fn openssl_s_client(host: &str, port: u16, sni: &str, alpn: Option<&str>) -> String {
    let mut cmd = format!("openssl s_client -connect {host}:{port} -servername {sni}");
    if let Some(alpn) = alpn {
        cmd.push_str(&format!(" -alpn {alpn}"));
    }
    cmd
}

/// The curl line that replays an HTTP/2 request with prior knowledge (PART 6 §6.3):
/// `--http2-prior-knowledge`, headers as `-H`, and a file body as `--data-binary @file`.
pub fn curl_http2(req: &Request, body_file: Option<&str>) -> String {
    let port = if req.port == 0 { String::new() } else { format!(":{}", req.port) };
    let scheme = if req.port == 443 || req.port == 0 { "https" } else { "http" };
    let mut cmd = format!("curl --http2-prior-knowledge -X {}", req.method);
    for (name, value) in &req.headers {
        cmd.push_str(&format!(" -H '{name}: {value}'"));
    }
    if let Some(file) = body_file {
        cmd.push_str(&format!(" --data-binary @{file}"));
    }
    cmd.push_str(&format!(" '{scheme}://{}{port}{}'", req.host, req.path));
    cmd
}

/// One HTTP/2 frame for the dump: type, flags, stream id and payload.
#[derive(Debug, Clone)]
pub struct Frame {
    /// The frame type, as its wire name (`HEADERS`, `DATA`, …).
    pub kind: String,
    /// The frame flags, hex.
    pub flags: u8,
    /// The stream id.
    pub stream_id: u32,
    /// The payload bytes.
    pub payload: Vec<u8>,
}

/// The h2c frame dump (PART 6 §6.3): one line per frame — type, flags, stream, length —
/// then the payload as lossy text. Reviewers diff this against their own capture.
pub fn h2c_frame_dump(frames: &[Frame]) -> String {
    let mut out = String::new();
    for frame in frames {
        out.push_str(&format!("{} flags={:02x} stream={} len={}\n", frame.kind, frame.flags, frame.stream_id, frame.payload.len()));
        if !frame.payload.is_empty() {
            out.push_str(&format!("  {}\n", String::from_utf8_lossy(&frame.payload).lines().collect::<Vec<_>>().join("\n  ")));
        }
    }
    out
}

/// The ncat script that replays a raw request (PART 6 §6.3): the request text is fed
/// through `printf`, then the reply is streamed to the terminal.
pub fn ncat_script(req: &Request, host: &str, port: u16) -> String {
    let mut text = format!("{} {} HTTP/1.1\r\n", req.method, req.path);
    text.push_str(&format!("Host: {}\r\n", req.host_header()));
    for (name, value) in &req.headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    text.push_str("Connection: close\r\n\r\n");
    if !req.body.is_empty() {
        text.push_str(&String::from_utf8_lossy(&req.body));
    }
    let escaped = text.replace('\\', "\\\\").replace('\'', "'\\''");
    format!("(printf '{}'; cat) | ncat {host} {port}", escaped)
}

/// The browser form (PART 6 §6.3): a minimal HTML page that replays the request's path
/// against the host, plus the headless runner line that renders it.
pub fn browser_html(req: &Request, host: &str, port: u16) -> (String, String) {
    let port = if req.port == 0 { String::new() } else { format!(":{port}") };
    let url = format!("http://{host}{port}{}", req.path);
    let html = format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>harbor repro</title></head>\n<body>\n<h1>harbor reproduction</h1>\n<p>Open <a href=\"{url}\">{url}</a>, or run the headless line below.</p>\n</body></html>\n"
    );
    let runner = format!("chrome --headless --disable-gpu --dump-dom '{url}'");
    (html, runner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Request {
        let mut req = Request::new("POST".to_string(), "/comment".to_string(), "app.example.com".to_string());
        req.port = 443;
        req = req.with_header("Content-Type".to_string(), "text/plain".to_string());
        req.body = b"<script>alert(1)</script>".to_vec();
        req
    }

    #[test]
    fn openssl_line_carries_sni_and_alpn() {
        assert_eq!(openssl_s_client("app.example.com", 443, "app.example.com", Some("h2,http/1.1")), "openssl s_client -connect app.example.com:443 -servername app.example.com -alpn h2,http/1.1");
        assert_eq!(openssl_s_client("app.example.com", 443, "app.example.com", None), "openssl s_client -connect app.example.com:443 -servername app.example.com");
    }

    #[test]
    fn curl_line_carries_headers_and_file_body() {
        let line = curl_http2(&request(), Some("payload.txt"));
        assert!(line.starts_with("curl --http2-prior-knowledge -X POST"));
        assert!(line.contains("-H 'Content-Type: text/plain'"));
        assert!(line.contains("--data-binary @payload.txt"));
        assert!(line.contains("'https://app.example.com:443/comment'"));
    }

    #[test]
    fn frame_dump_is_reviewable() {
        let frames = vec![
            Frame { kind: "HEADERS".into(), flags: 0x04, stream_id: 1, payload: b"\x88\x25".to_vec() },
            Frame { kind: "DATA".into(), flags: 0x00, stream_id: 1, payload: b"hello".to_vec() },
        ];
        let dump = h2c_frame_dump(&frames);
        assert!(dump.contains("HEADERS flags=04 stream=1 len=2"));
        assert!(dump.contains("DATA flags=00 stream=1 len=5"));
        assert!(dump.contains("hello"));
    }

    #[test]
    fn ncat_and_browser_forms() {
        let script = ncat_script(&request(), "app.example.com", 443);
        assert!(script.contains("'; cat) | ncat app.example.com 443"));
        assert!(script.contains("(printf '"));
        assert!(script.contains("POST /comment HTTP/1.1"));
        let (html, runner) = browser_html(&request(), "app.example.com", 443);
        assert!(html.contains("http://app.example.com:443/comment"));
        assert!(runner.starts_with("chrome --headless"));
    }
}