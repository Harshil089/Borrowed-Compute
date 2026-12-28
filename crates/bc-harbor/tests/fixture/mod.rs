//! The harbor fixture: an axum router seeded with one bug per category, a clean control
//! router, and a raw HTTP/1.1 transport that talks to either over loopback TCP.
//!
//! The seeded router answers the exact probe paths of the category payload data: the
//! `seeded-*` needles land where the oracles expect them, status codes included. The
//! control router answers every path with the same clean body and full security headers,
//! so a category that fires against it is a false positive.
//!
//! The four non-HTTP categories (AJP, FastCGI, DNS rebinding, TLS) need socket-level
//! fixtures and stay out of both passes; [`http_categories`] filters on probe paths.

use std::time::Duration;

use async_trait::async_trait;
use axum::extract::RawQuery;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;

use bc_harbor::error::{Error, Result};
use bc_harbor::transport::{self, Request};

/// The categories whose probes are all HTTP paths starting with `/`.
pub fn http_categories() -> Vec<String> {
    bc_harbor::categories::all()
        .iter()
        .filter(|c| {
            c.probes()
                .map(|p| p.iter().all(|pr| pr.path.starts_with('/')))
                .unwrap_or(false)
        })
        .map(|c| c.slug().to_string())
        .collect()
}

/// Binds `app` on an ephemeral loopback port and serves it until the process exits.
pub async fn serve(app: Router) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind the fixture port");
    let port = listener.local_addr().expect("fixture local addr").port();
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve the fixture");
    });
    port
}

/// Percent-decodes a query fragment, with `+` as space (the form encoding the payloads use).
fn pct_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(if b == b'+' { b' ' } else { b });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The query value after `name=`, percent-decoded.
fn query_value(raw: Option<String>, name: &str) -> String {
    raw.unwrap_or_default()
        .strip_prefix(&format!("{name}="))
        .map(pct_decode)
        .unwrap_or_default()
}

// -- handlers -----------------------------------------------------------------------------

/// Reflects the `t` parameter, with the seeded bugs: command echo, template evaluation,
/// CRLF header split. Anything else is echoed verbatim (the reflected-markup bug).
async fn reflect(RawQuery(q): RawQuery) -> Response {
    let t = query_value(q, "t");
    if t.contains('\r') || t.contains('\n') {
        return (StatusCode::OK, [("x-injected", "seeded")], "seeded-crlf").into_response();
    }
    if t == ";id" || t == "||id" {
        return "seeded-cmd-echo".into_response();
    }
    if t == "{{7*7}}" || t == "{{7*'7'}}" {
        return "seeded-ssti-evaluated".into_response();
    }
    format!("echo: {t}").into_response()
}

/// The search endpoint: operator syntax in the query is interpreted (NoSQL echo), anything
/// else hits the seeded SQL error path.
async fn search(RawQuery(q): RawQuery) -> Response {
    let d = pct_decode(&q.unwrap_or_default());
    if d.contains("$ne") || d.contains("$regex") {
        (StatusCode::OK, "seeded-nosql-echo").into_response()
    } else {
        (StatusCode::INTERNAL_SERVER_ERROR, "seeded-sql-error: syntax error at OR 1=1").into_response()
    }
}

/// The download endpoint: traversal escapes the web root and the target file comes back.
async fn download(RawQuery(q): RawQuery) -> Response {
    let f = query_value(q, "f");
    if f.contains("etc/passwd") {
        (StatusCode::OK, "seeded-traversal-root root:x:0:0:root").into_response()
    } else {
        (StatusCode::OK, "ok").into_response()
    }
}

async fn cdn() -> Response {
    (StatusCode::OK, [("x-cache", "seeded-hit")], "seeded-cache-poisoned").into_response()
}

async fn login() -> Response {
    (StatusCode::OK, [("set-cookie", "session=abc123; Path=/")], "seeded-cookie-set").into_response()
}

async fn session() -> Response {
    (StatusCode::OK, [("set-cookie", "session=fixated; Path=/")], "seeded-session-fixed").into_response()
}

async fn tampered() -> Response {
    "seeded-method-tampered".into_response()
}

async fn csp() -> Response {
    (StatusCode::OK, [("content-security-policy", "default-src 'self'; script-src 'unsafe-inline' 'self'")], "ok").into_response()
}

async fn cors() -> Response {
    (StatusCode::OK, [("access-control-allow-origin", "*")], "seeded-cors").into_response()
}

async fn redirect(RawQuery(q): RawQuery) -> Response {
    let to = query_value(q, "to");
    (StatusCode::FOUND, [(axum::http::header::LOCATION, to)], "").into_response()
}

async fn fetch() -> Response {
    "seeded-ssrf-echo via seeded-internal".into_response()
}

async fn error() -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, "seeded-stacktrace: panicked at src/handler.rs:42").into_response()
}

async fn h3() -> Response {
    (StatusCode::OK, [("alt-svc", "h3=\":443\"; ma=86400")], "ok").into_response()
}

/// The API endpoint: any bearer token is accepted, and which bug fires depends on the
/// token's name (alg=none vs algorithm confusion).
async fn api_me(headers: HeaderMap) -> Response {
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default();
    if auth.contains("none") {
        (StatusCode::OK, "seeded-jwt-accepted").into_response()
    } else if auth.contains("confusion") {
        (StatusCode::OK, "seeded-alg-accepted").into_response()
    } else {
        (StatusCode::UNAUTHORIZED, "ok").into_response()
    }
}

async fn ws(headers: HeaderMap) -> Response {
    if headers.contains_key("origin") {
        (StatusCode::OK, "seeded-ws-origin").into_response()
    } else {
        (StatusCode::OK, "ok").into_response()
    }
}

async fn xml(body: String) -> Response {
    if body.contains("<!DOCTYPE") {
        (StatusCode::OK, "seeded-xxe-echo").into_response()
    } else {
        (StatusCode::OK, "ok").into_response()
    }
}

async fn comment(body: String) -> Response {
    if body.is_empty() {
        (StatusCode::OK, "ok").into_response()
    } else {
        (StatusCode::OK, "seeded-stored-xss").into_response()
    }
}

async fn upload() -> Response {
    (StatusCode::OK, "seeded-upload-accepted").into_response()
}

async fn graphql() -> Response {
    (StatusCode::OK, "seeded-graphql").into_response()
}

// -- routers ------------------------------------------------------------------------------

/// The seeded router: one bug per category, keyed on the probe paths in the payload data.
pub fn seeded_router() -> Router {
    Router::new()
        .route("/reflect", get(reflect))
        .route("/search", get(search))
        .route("/download", get(download))
        .route("/admin", get(|| async { "seeded-admin-open" }))
        .route("/debug", get(|| async { "seeded-debug-true" }))
        .route("/cdn", get(cdn))
        .route("/frame", get(|| async { "seeded-frameable" }))
        .route("/login", get(login))
        .route("/session", get(session))
        .route("/profile/1", get(|| async { "ok" }).put(tampered).delete(tampered))
        .route("/profile/2", get(|| async { "seeded-idor-owner owner=2" }))
        .route("/env", get(|| async { "seeded-env-exposed" }))
        .route("/.git/config", get(|| async { "seeded-git-config" }))
        .route("/assets/", get(|| async { "seeded-dir-listing" }))
        .route("/headers", get(|| async { "seeded-headers-thin" }))
        .route("/csp", get(csp))
        .route("/cors", get(cors))
        .route("/redirect", get(redirect))
        .route("/fetch", get(fetch))
        .route("/error", get(error))
        .route("/desync", get(|| async { "seeded-desync" }))
        .route("/desync2", get(|| async { "seeded-h2-desync" }))
        .route("/h3", get(h3))
        .route("/race", get(|| async { "seeded-race-window" }))
        .route("/burst", get(|| async { "seeded-rate-unlimited" }))
        .route("/api/me", get(api_me))
        .route("/ws", get(ws))
        .route("/xml", post(xml))
        .route("/comment", post(comment))
        .route("/upload", post(upload))
        .route("/graphql", post(graphql))
        .route("/grpc", get(|| async { "seeded-grpc-reflection" }))
        .fallback(|| async { "ok" })
}

/// The control router: the same surface with every bug removed — one clean body everywhere,
/// with the security headers a hardened app would ship.
pub fn control_router() -> Router {
    Router::new().fallback(|| async {
        (
            StatusCode::OK,
            [
                ("x-content-type-options", "nosniff"),
                ("strict-transport-security", "max-age=31536000; includeSubDomains"),
                ("x-frame-options", "DENY"),
                ("content-security-policy", "default-src 'self'"),
            ],
            "ok",
        )
    })
}

// -- transport ----------------------------------------------------------------------------

/// A raw HTTP/1.1 transport over loopback TCP: writes the request with
/// `Connection: close`, reads to EOF, parses. No redirect following, no framing
/// surprises — the fixture sees exactly what the probe carries.
pub struct FixtureTransport {
    /// The ephemeral port the fixture listens on.
    pub port: u16,
}

#[async_trait]
impl transport::Transport for FixtureTransport {
    fn name(&self) -> String {
        "fixture".to_string()
    }

    async fn round_trip(&self, req: &Request) -> Result<transport::Response> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut text = format!("{} {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n", req.method, req.path, self.port);
        for (name, value) in &req.headers {
            text.push_str(&format!("{name}: {value}\r\n"));
        }
        if !req.body.is_empty() {
            text.push_str(&format!("Content-Length: {}\r\n", req.body.len()));
        }
        text.push_str("Connection: close\r\n\r\n");
        if !req.body.is_empty() {
            text.push_str(&String::from_utf8_lossy(&req.body));
        }

        let mut stream = tokio::time::timeout(Duration::from_secs(10), tokio::net::TcpStream::connect(("127.0.0.1", self.port)))
            .await
            .map_err(|_| Error::transport("fixture", "connect timed out"))?
            .map_err(|e| Error::transport("fixture", format!("connect: {e}")))?;
        stream
            .write_all(text.as_bytes())
            .await
            .map_err(|e| Error::transport("fixture", format!("write: {e}")))?;

        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk))
                .await
                .map_err(|_| Error::transport("fixture", "read timed out"))?
                .map_err(|e| Error::transport("fixture", format!("read: {e}")))?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let mut resp = transport::parse_http_text(&String::from_utf8_lossy(&buf))?;
        // axum/hyper inserts a wall-clock `date` header the fixture cannot suppress; the
        // determinism gate compares evidence hashes byte-exact, so the volatile header is
        // dropped here. No oracle reads `date` (checked against the category data).
        resp.headers.retain(|(h, _)| !h.eq_ignore_ascii_case("date"));
        Ok(resp)
    }
}