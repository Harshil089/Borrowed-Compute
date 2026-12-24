//! FastCGI probes over TCP: hand-rolled record framing (BEGIN_REQUEST, PARAMS with the
//! length encoding, END_REQUEST), and the stdout records parsed back into name/value
//! pairs. The CGI environment is what the probes attack: `REQUEST_URI`, `PATH_INFO`,
//! `DOCUMENT_ROOT`, `HTTP_X_*` — anything a front-end might mis-map.

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::{Error, Result};
use crate::transport::{connect, Request, Response};
use crate::transport::Transport;

// Record versions and types.
const VERSION: u8 = 1;
const BEGIN_REQUEST: u8 = 1;
const END_REQUEST: u8 = 3;
const PARAMS: u8 = 4;
const STDIN: u8 = 5;
const STDOUT: u8 = 1;
const STDERR: u8 = 2;

/// One FastCGI record: type, id, payload.
#[derive(Debug, Clone)]
pub struct Record {
    /// The record type byte.
    pub rtype: u8,
    /// The request id.
    pub request_id: u16,
    /// The payload.
    pub payload: Vec<u8>,
}

/// Encodes one record with the 8-byte header.
fn encode(rtype: u8, request_id: u16, content: &[u8], padding: u8) -> Vec<u8> {
    let clen = content.len().min(65535);
    let mut out = Vec::with_capacity(8 + clen + padding as usize);
    out.push(VERSION);
    out.push(rtype);
    out.extend_from_slice(&request_id.to_be_bytes());
    out.extend_from_slice(&[((clen >> 8) as u8), (clen & 0xFF) as u8]);
    out.push(padding);
    out.push(0x00); // reserved
    out.extend_from_slice(&content[..clen]);
    out.extend_from_slice(&vec![0u8; padding as usize]);
    out
}

/// Reads one record.
async fn read_record<R: AsyncReadExt + Unpin>(io: &mut R) -> Result<Record> {
    let mut head = [0u8; 8];
    io.read_exact(&mut head).await.map_err(|e| Error::transport("fcgi_probe", format!("record head: {e}")))?;
    let request_id = u16::from_be_bytes([head[2], head[3]]);
    let clen = (((head[4] as usize) << 8) | head[5] as usize) & 0xFFFF;
    let padding = head[6];
    let mut payload = vec![0u8; clen];
    io.read_exact(&mut payload).await.map_err(|e| Error::transport("fcgi_probe", format!("record body: {e}")))?;
    let _ = io.read_exact(&mut vec![0u8; padding as usize]).await;
    Ok(Record { rtype: head[1], request_id, payload })
}

/// Encodes one FastCGI name/value pair: the length encoding with the top bit as the
/// overflow marker.
fn nv(name: &str, value: &str) -> Vec<u8> {
    let mut out = Vec::new();
    push_len(&mut out, name.len());
    out.extend_from_slice(name.as_bytes());
    push_len(&mut out, value.len());
    out.extend_from_slice(value.as_bytes());
    out
}

fn push_len(out: &mut Vec<u8>, n: usize) {
    if n < 128 {
        out.push(n as u8);
    } else {
        // Overflow: the top bit marks the form, the low 24 bits carry the length, big-endian.
        out.push((((n >> 24) as u8) & 0x7F) | 0x80);
        out.extend_from_slice(&[((n >> 16) as u8), ((n >> 8) as u8), n as u8]);
    }
}

/// Parses one FastCGI name/value stream into pairs.
pub fn parse_params(payload: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < payload.len() {
        let (name, next) = read_string(payload, at);
        let (value, next) = read_string(payload, next);
        at = next;
        out.push((name, value));
    }
    out
}

fn read_string(buf: &[u8], mut at: usize) -> (String, usize) {
    let first = buf.get(at).copied().unwrap_or(0);
    at += 1;
    let len = if first & 0x80 != 0 {
        let b = buf.get(at..at + 3).unwrap_or(&[0, 0, 0]);
        at += 3;
        u32::from_be_bytes([0, b[0], b[1], b[2]]) as usize
    } else {
        first as usize
    };
    let text = String::from_utf8_lossy(buf.get(at..at + len).unwrap_or(&[])).into_owned();
    (text, at + len)
}

/// Encodes the BEGIN_REQUEST record for a responder role.
fn begin_request(request_id: u16) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&0u16.to_be_bytes()); // role: responder
    body.push(BEGIN_REQUEST);
    body.push(0x00); // flags: keep connection
    body.extend_from_slice(&[0u8; 5]);
    encode(BEGIN_REQUEST, request_id, &body, 0)
}

/// Encodes PARAMS records, split to the 65535-byte record limit.
fn params_records(request_id: u16, params: &[(String, String)]) -> Vec<Vec<u8>> {
    let mut blob: Vec<u8> = Vec::new();
    for (n, v) in params {
        blob.extend(nv(n, v));
    }
    let mut out = Vec::new();
    for chunk in blob.chunks(65535 - 8) {
        out.push(encode(PARAMS, request_id, chunk, 0));
    }
    out.push(encode(PARAMS, request_id, &[], 0)); // empty PARAMS marks the end
    out
}

/// Encodes END_REQUEST with a normal app-status.
fn end_request(request_id: u16) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&0u32.to_be_bytes()); // app status: FCGI_RESPONDER
    body.extend_from_slice(&0u8.to_be_bytes()[..]); // request status: FCGI_REQUEST_COMPLETE
    body.push(0);
    encode(END_REQUEST, request_id, &body, 0)
}

/// Runs one FastCGI exchange: sends the environment derived from the request, reads the
/// stdout records, and folds them into a response whose body is the value of `Status`
/// when the server sets one, and the raw parameters otherwise.
pub async fn exchange(host: &str, port: u16, request_id: u16, params: &[(String, String)]) -> Result<Vec<(String, String)>> {
    let mut io = connect(host, port).await?;
    let mut out = begin_request(request_id);
    for record in params_records(request_id, params) {
        out.extend_from_slice(&record);
    }
    // BEGIN_REQUEST + PARAMS in one write, END_REQUEST after the stdout is read.
    io.write_all(&out).await.map_err(|e| Error::transport("fcgi_probe", e.to_string()))?;

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    loop {
        let record = read_record(&mut io).await?;
        match record.rtype {
            STDOUT => stdout.extend_from_slice(&record.payload),
            STDERR => stderr.extend_from_slice(&record.payload),
            END_REQUEST => {
                // Encode END_REQUEST so the server sees the completion, then finish.
                io.write_all(&end_request(request_id)).await.ok();
                break;
            }
            STDIN => {}
            other => return Err(Error::transport("fcgi_probe", format!("record type {other}"))),
        }
    }
    if stderr.iter().any(|b| *b != 0) {
        tracing::warn!(host, "fcgi stderr: {}", String::from_utf8_lossy(&stderr));
    }
    Ok(parse_params(&stdout))
}

/// The transport shape: `path` is the script, the environment is derived from the
/// request, and the response body is the flattened `name=value` stream.
pub struct FcgiProbe;

#[async_trait::async_trait]
impl Transport for FcgiProbe {
    fn name(&self) -> String {
        "fcgi_probe".to_string()
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        let start = std::time::Instant::now();
        let port = if req.port != 0 { req.port } else { 9000 };
        let mut params: Vec<(String, String)> = vec![
            ("GATEWAY_INTERFACE".into(), "FastCGI/1.0".into()),
            ("REQUEST_METHOD".into(), req.method.clone()),
            ("REQUEST_URI".into(), req.path.clone()),
            ("SCRIPT_NAME".into(), req.path.clone()),
            ("SERVER_PORT".into(), port.to_string()),
            ("SERVER_SOFTWARE".into(), "bc-harbor".into()),
            ("REMOTE_ADDR".into(), req.host.clone()),
            ("REMOTE_HOST".into(), req.host.clone()),
        ];
        for (name, value) in &req.headers {
            let upper = name.to_uppercase().replace('-', "_");
            params.push((format!("HTTP_{upper}"), value.clone()));
        }
        let records = exchange(&req.host, port, 1, &params).await?;
        let body = records.iter().map(|(n, v)| format!("{n}={v}\n")).collect::<String>();
        let status = records.iter().find(|(n, _)| n.eq_ignore_ascii_case("Status")).map(|(_, v)| v.parse().unwrap_or(200)).unwrap_or(200);
        Ok(Response { status, headers: vec![], body: body.into_bytes(), wall_ms: start.elapsed().as_millis() as u64 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_round_trip() {
        let params = vec![("REQUEST_URI".to_string(), "/a b".to_string()), ("x".to_string(), "y".to_string())];
        let mut blob: Vec<u8> = Vec::new();
        for (n, v) in &params {
            blob.extend(nv(n, v));
        }
        let parsed = parse_params(&blob);
        assert_eq!(parsed, params);
    }

    #[test]
    fn long_lengths_use_the_overflow_encoding() {
        let long = "z".repeat(200);
        let blob = nv("k", &long);
        let parsed = parse_params(&blob);
        assert_eq!(parsed[0], ("k".to_string(), long));
    }
}