//! harbor-oob: per-run out-of-band sinks for the scoped web-security harness.
//!
//! One `Oob` instance starts three sinks on ephemeral loopback ports — an HTTP sink,
//! a DNS sink and a TLS (SNI) sink — and correlates every hit by nonce. Categories
//! that need an out-of-band channel (SSRF, XXE, blind injection, rebinding) build a
//! URL or hostname with [`Oob::subdomain`], fire at the target, then [`Oob::wait`] for
//! the hit. Everything is hand-rolled: no TLS stack, no resolver dependency.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};

/// The kind of sink a hit came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitKind {
    /// An HTTP request reached the sink.
    Http,
    /// A DNS query reached the sink.
    Dns,
    /// A TLS ClientHello with the SNI reached the sink.
    Tls,
}

/// One correlated hit.
#[derive(Debug, Clone)]
pub struct Hit {
    /// Which sink recorded it.
    pub kind: HitKind,
    /// The nonce the hit carries.
    pub nonce: String,
    /// Sink-specific detail: the request path, the queried name, the SNI.
    pub detail: String,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io: {0}")]
    Io(#[source] std::io::Error),
    #[error("bind: {0}")]
    Bind(#[source] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// The hit table: nonce -> hits. A plain mutex keeps `record`/`get` callable from
/// both sync and async contexts; [`Correlator::wait`] polls it.
#[derive(Debug, Default)]
pub struct Correlator {
    hits: std::sync::Mutex<HashMap<String, Vec<Hit>>>,
}

impl Correlator {
    /// An empty table.
    pub fn new() -> Self {
        Correlator::default()
    }

    /// Records one hit under its nonce.
    pub fn record(&self, hit: Hit) {
        self.hits.lock().unwrap().entry(hit.nonce.clone()).or_default().push(hit);
    }

    /// The hits recorded so far for a nonce, in arrival order.
    pub fn get(&self, nonce: &str) -> Vec<Hit> {
        self.hits.lock().unwrap().get(nonce).cloned().unwrap_or_default()
    }

    /// Polls until the nonce has at least one hit or the timeout expires.
    pub async fn wait(&self, nonce: &str, timeout: Duration) -> Vec<Hit> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let hits = self.get(nonce);
            if !hits.is_empty() || tokio::time::Instant::now() >= deadline {
                return hits;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

/// A running set of sinks. Spawn with [`Oob::start`]; shut down with [`Oob::shutdown`].
pub struct Oob {
    zone: String,
    run: String,
    http_port: u16,
    dns_port: u16,
    tls_port: u16,
    correlator: std::sync::Arc<Correlator>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Oob {
    /// Binds the three sinks on ephemeral loopback ports and spawns their accept loops.
    pub async fn start() -> Result<Oob> {
        let zone = "harbor-oob.local".to_string();
        let run = format!(
            "r{}",
            SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() % 1_000_000).unwrap_or(0)
        );
        let correlator = std::sync::Arc::new(Correlator::new());

        let http = TcpListener::bind("127.0.0.1:0").await.map_err(Error::Bind)?;
        let http_port = http.local_addr().map(|a| a.port()).map_err(Error::Io)?;
        let tls = TcpListener::bind("127.0.0.1:0").await.map_err(Error::Bind)?;
        let tls_port = tls.local_addr().map(|a| a.port()).map_err(Error::Io)?;
        let dns = UdpSocket::bind("127.0.0.1:0").await.map_err(Error::Bind)?;
        let dns_port = dns.local_addr().map(|a| a.port()).map_err(Error::Io)?;

        let mut tasks = Vec::new();
        for (listener, kind) in [(http, HitKind::Http), (tls, HitKind::Tls)] {
            let c = correlator.clone();
            tasks.push(tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else { break };
                    let c = c.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 4096];
                        let n = match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        let buf = &buf[..n];
                        let (nonce, detail) = match kind {
                            HitKind::Http => http_hit(buf),
                            HitKind::Tls => tls_hit(buf),
                            _ => return,
                        };
                        if let Some(nonce) = nonce {
                            c.record(Hit { kind, nonce, detail });
                        }
                        if kind == HitKind::Http {
                            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await;
                        }
                        let _ = sock.shutdown().await;
                    });
                }
            }));
        }

        {
            let c = correlator.clone();
            tasks.push(tokio::spawn(async move {
                let mut buf = [0u8; 1500];
                loop {
                    let Ok((n, peer)) = dns.recv_from(&mut buf).await else { break };
                    let Some(name) = dns_query_name(&buf[..n]) else { continue };
                    let nonce = first_label(&name);
                    c.record(Hit { kind: HitKind::Dns, nonce: nonce.to_string(), detail: name.clone() });
                    if let Some(reply) = dns_reply(&buf[..n]) {
                        let _ = dns.send_to(&reply, peer).await;
                    }
                }
            }));
        }

        Ok(Oob { zone, run, http_port, dns_port, tls_port, correlator, tasks })
    }

    /// The zone every subdomain hangs under.
    pub fn zone(&self) -> &str {
        &self.zone
    }

    /// The run id: unique per instance, so a stale hit from a previous run never
    /// correlates.
    pub fn run(&self) -> &str {
        &self.run
    }

    /// The subdomain a nonce maps to: `nonce.run.zone`.
    pub fn subdomain(&self, nonce: &str) -> String {
        format!("{nonce}.{run}.{zone}", run = self.run, zone = self.zone)
    }

    /// The HTTP URL a probe should fetch: the subdomain carries the nonce in its
    /// first label, and the query parameter carries it too for hosts that normalize.
    pub fn http_url(&self, nonce: &str) -> String {
        format!("http://{}:{}/?n={nonce}", self.subdomain(nonce), self.http_port)
    }

    /// The DNS server address: point a resolver (or a rebinding answer) here.
    pub fn dns_addr(&self) -> String {
        format!("127.0.0.1:{}", self.dns_port)
    }

    /// The TLS sink's port: SNI-bearing ClientHellos land here.
    pub fn tls_port(&self) -> u16 {
        self.tls_port
    }

    /// The hits recorded for a nonce so far.
    pub fn hits(&self, nonce: &str) -> Vec<Hit> {
        self.correlator.get(nonce)
    }

    /// Polls until the nonce has at least one hit or the timeout expires.
    pub async fn wait(&self, nonce: &str, timeout: Duration) -> Vec<Hit> {
        self.correlator.wait(nonce, timeout).await
    }

    /// Aborts the sink tasks. In-flight connections finish on their own.
    pub fn shutdown(self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

fn first_label(name: &str) -> String {
    name.split('.').next().unwrap_or("").to_string()
}

/// Extracts the nonce from an HTTP request: the `n` query parameter if present, else
/// the first label of the Host header.
fn http_hit(buf: &[u8]) -> (Option<String>, String) {
    let text = String::from_utf8_lossy(buf);
    let mut lines = text.lines();
    let request_line = lines.next().unwrap_or("");
    let path = request_line.split_whitespace().nth(1).unwrap_or("/");
    let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
    let param = query.split('&').find_map(|kv| kv.split_once('=')).filter(|(k, _)| *k == "n").map(|(_, v)| v);
    if let Some(v) = param {
        if !v.is_empty() {
            return (Some(v.to_string()), path.to_string());
        }
    }
    let host = lines.filter_map(|l| l.split_once(':').map(|(n, v)| (n.trim(), v.trim()))).find(|(n, _)| n.eq_ignore_ascii_case("Host")).map(|(_, v)| v.to_string());
    match host {
        Some(h) => (Some(first_label(&h)), path.to_string()),
        None => (None, path.to_string()),
    }
}

/// Extracts the nonce from a TLS ClientHello: the first label of the SNI.
fn tls_hit(buf: &[u8]) -> (Option<String>, String) {
    match sni_of(buf) {
        Some(sni) => (Some(first_label(&sni)), sni),
        None => (None, String::new()),
    }
}

/// Parses the SNI out of a ClientHello record. Returns None when the shape does not
/// match (non-handshake record, no server_name extension).
fn sni_of(buf: &[u8]) -> Option<String> {
    if buf.len() < 5 || buf[0] != 0x16 {
        return None;
    }
    let rec_len = u16::from_be_bytes([buf[3], buf[4]]) as usize;
    if buf.len() < 5 + rec_len {
        return None;
    }
    let hs = &buf[5..5 + rec_len];
    if hs.len() < 4 || hs[0] != 0x01 {
        return None;
    }
    let hs_len = ((hs[1] as usize) << 16) | ((hs[2] as usize) << 8) | hs[3] as usize;
    if hs.len() < 4 + hs_len {
        return None;
    }
    let body = &hs[4..4 + hs_len];
    let mut at = 0;
    at += 2; // legacy version
    at += 32; // random
    let sid_len = *body.get(at)? as usize;
    at += 1 + sid_len;
    let cipher_len = u16::from_be_bytes([*body.get(at)?, *body.get(at + 1)?]) as usize;
    at += 2 + cipher_len;
    let comp_len = *body.get(at)? as usize;
    at += 1 + comp_len;
    if at + 2 > body.len() {
        return None;
    }
    let exts_len = u16::from_be_bytes([body[at], body[at + 1]]) as usize;
    at += 2;
    let end = (at + exts_len).min(body.len());
    while at + 4 <= end {
        let t = u16::from_be_bytes([body[at], body[at + 1]]);
        let len = u16::from_be_bytes([body[at + 2], body[at + 3]]) as usize;
        at += 4;
        if at + len > end {
            break;
        }
        if t == 0 && len >= 5 {
            // server_name: u16 list length, u8 type, u16 name length, name.
            let data = &body[at..at + len];
            let name_len = u16::from_be_bytes([*data.get(3)?, *data.get(4)?]) as usize;
            if data[2] == 0x00 && data.len() >= 5 + name_len {
                return Some(String::from_utf8_lossy(&data[5..5 + name_len]).into_owned());
            }
        }
        at += len;
    }
    None
}

/// Parses the query name out of a DNS question (compression pointers end the name).
fn dns_query_name(buf: &[u8]) -> Option<String> {
    if buf.len() < 13 {
        return None;
    }
    let mut at = 12;
    let mut name = String::new();
    loop {
        let len = *buf.get(at)? as usize;
        if len == 0 {
            break;
        }
        if len & 0xC0 != 0 {
            break; // pointer: the question ends here
        }
        at += 1;
        let label = String::from_utf8_lossy(buf.get(at..at + len)?).into_owned();
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(&label);
        at += len;
    }
    if name.is_empty() {
        return None;
    }
    Some(name)
}

/// Builds a minimal A-record reply: header with QR and one answer, the question
/// copied verbatim, then a pointer-compressed answer for 127.0.0.1.
fn dns_reply(query: &[u8]) -> Option<Vec<u8>> {
    if query.len() < 13 {
        return None;
    }
    // Find the end of the question name.
    let mut at = 12;
    loop {
        let len = *query.get(at)? as usize;
        if len == 0 {
            at += 1;
            break;
        }
        at += 1 + len;
    }
    let mut out = vec![query[0]]; // id
    out.push(query[1] | 0x80); // QR
    out.push(0x80); // RD, no error
    out.push(0x00); // Z
    out.push(query[4]); // QDCOUNT
    out.push(0x01); // ANCOUNT
    out.push(0x00);
    out.push(0x00);
    out.extend_from_slice(&query[12..at]);
    out.extend_from_slice(&[0xC0, 0x0C, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3C]);
    out.extend_from_slice(&[0x00, 0x04, 127, 0, 0, 1]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    /// Builds a minimal ClientHello record carrying the SNI.
    fn client_hello(sni: &str) -> Vec<u8> {
        let mut sni_data = Vec::new();
        sni_data.extend_from_slice(&((sni.len() + 4) as u16).to_be_bytes());
        sni_data.push(0x00);
        sni_data.extend_from_slice(&(sni.len() as u16).to_be_bytes());
        sni_data.extend_from_slice(sni.as_bytes());
        let mut ext = Vec::new();
        ext.extend_from_slice(&0x0000u16.to_be_bytes());
        ext.extend_from_slice(&(sni_data.len() as u16).to_be_bytes());
        ext.extend_from_slice(&sni_data);
        let mut body = Vec::new();
        body.extend_from_slice(&0x0303u16.to_be_bytes());
        body.extend_from_slice(&[0x11u8; 32]);
        body.push(0x00); // sid
        body.extend_from_slice(&0x0004u16.to_be_bytes()); // cipher list: 2 suites
        body.extend_from_slice(&[0x00, 0x2F, 0x00, 0xFF]);
        body.push(0x01);
        body.push(0x00);
        body.extend_from_slice(&((ext.len() + 2) as u16).to_be_bytes());
        body.extend_from_slice(&ext);
        let mut hs = Vec::new();
        hs.push(0x01);
        hs.extend_from_slice(&(((body.len()) as u32).to_be_bytes())[1..]);
        hs.extend_from_slice(&body);
        let mut out = Vec::new();
        out.push(0x16);
        out.extend_from_slice(&0x0301u16.to_be_bytes());
        out.extend_from_slice(&((hs.len()) as u16).to_be_bytes());
        out.extend_from_slice(&hs);
        out
    }

    #[tokio::test]
    async fn http_sink_records_query_and_subdomain_nonces() {
        let oob = Oob::start().await.unwrap();
        // Query parameter nonce.
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", oob.http_port)).await.unwrap();
        c.write_all(b"GET /probe?n=abc123 HTTP/1.1\r\nHost: whatever\r\n\r\n").await.unwrap();
        c.shutdown().await.unwrap();
        let hits = oob.wait("abc123", Duration::from_millis(500)).await;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, HitKind::Http);
        assert_eq!(hits[0].detail, "/probe?n=abc123");
        // Subdomain nonce: first label of Host.
        let host = oob.subdomain("zzz789");
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", oob.http_port)).await.unwrap();
        c.write_all(format!("GET /x HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes()).await.unwrap();
        c.shutdown().await.unwrap();
        let hits = oob.wait("zzz789", Duration::from_millis(500)).await;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].detail, "/x");
        oob.shutdown();
    }

    #[tokio::test]
    async fn dns_sink_answers_and_records() {
        let oob = Oob::start().await.unwrap();
        let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        // Build a query: id, flags, counts, question "abc123.harbor-oob.local".
        let name = "abc123.harbor-oob.local";
        let mut q = vec![0xAB, 0x01, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
        for label in name.split('.') {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.push(0x00);
        q.extend_from_slice(&[0x00, 0x01, 0x00, 0x01]);
        sock.send_to(&q, oob.dns_addr()).await.unwrap();
        let mut buf = [0u8; 512];
        let n = tokio::time::timeout(Duration::from_millis(500), sock.recv(&mut buf)).await.unwrap().unwrap();
        assert!(n >= 12);
        assert_eq!(buf[0], 0xAB, "id echoed");
        assert_eq!(buf[2] & 0x80, 0x80, "QR set");
        assert_eq!(&buf[4..6], &[0x00, 0x01], "one answer");
        let hits = oob.wait("abc123", Duration::from_millis(200)).await;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, HitKind::Dns);
        assert_eq!(hits[0].detail, name);
        oob.shutdown();
    }

    #[tokio::test]
    async fn tls_sink_records_sni() {
        let oob = Oob::start().await.unwrap();
        let hello = client_hello("tls987.harbor-oob.local");
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", oob.tls_port())).await.unwrap();
        c.write_all(&hello).await.unwrap();
        c.shutdown().await.unwrap();
        let hits = oob.wait("tls987", Duration::from_millis(500)).await;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, HitKind::Tls);
        assert_eq!(hits[0].detail, "tls987.harbor-oob.local");
        oob.shutdown();
    }

    #[tokio::test]
    async fn wait_times_out_cleanly() {
        let oob = Oob::start().await.unwrap();
        let hits = oob.wait("never-seen", Duration::from_millis(120)).await;
        assert!(hits.is_empty());
        oob.shutdown();
    }
}