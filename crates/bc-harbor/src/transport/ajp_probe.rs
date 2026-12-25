//! AJP13 probes over TCP: hand-rolled packet framing (0x1234 magic, u16 length), a
//! minimal FORWARD_REQUEST, and SEND_HEADERS/SEND_BODY responses parsed back. The
//! request attributes (notably `SC_REQ_EXPECT` and the servlet-path pair) are the
//! surface the AJP probes attack; the response code is decoded leniently to the low
//! sixteen bits with the category byte surfaced for the oracle.

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::{Error, Result};
use crate::transport::{connect, Request, Response, Transport};

/// One AJP packet.
#[derive(Debug, Clone)]
pub struct Packet {
    /// The packet type (1 FORWARD_REQUEST, 2 FORWARD_REQUEST_BODY, 3 SEND_HEADERS,
    /// 4 SEND_BODY, 5 END_RESPONSE, 6 START, 7 SHUTDOWN).
    pub r#type: u8,
    /// The payload.
    pub payload: Vec<u8>,
}

/// Encodes one packet with the AJP magic and length.
fn encode(r#type: u8, payload: &[u8]) -> Vec<u8> {
    let len = payload.len() + 3;
    let mut out = vec![0x12, 0x34, (len >> 8) as u8, len as u8, r#type];
    out.extend_from_slice(payload);
    out
}

/// Reads one packet.
async fn read_packet<R: AsyncReadExt + Unpin>(io: &mut R) -> Result<Packet> {
    let mut head = [0u8; 5];
    io.read_exact(&mut head).await.map_err(|e| Error::transport("ajp_probe", format!("packet head: {e}")))?;
    if head[0] != 0x12 || head[1] != 0x34 {
        return Err(Error::transport("ajp_probe", format!("bad magic {:02x}{:02x}", head[0], head[1])));
    }
    let len = u16::from_be_bytes([head[2], head[3]]) as usize;
    if len < 3 || len > 65535 {
        return Err(Error::transport("ajp_probe", format!("length {len}")));
    }
    let mut payload = vec![0u8; len - 3];
    io.read_exact(&mut payload).await.map_err(|e| Error::transport("ajp_probe", format!("packet body: {e}")))?;
    Ok(Packet { r#type: head[4], payload })
}

/// Writes one AJP string: u16 length then UTF-8 bytes.
fn put_string(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// Reads one AJP string at the current offset.
fn read_string(buf: &[u8], at: usize) -> Result<(String, usize)> {
    let len = u16::from_be_bytes([
        *buf.get(at).ok_or_else(|| Error::transport("ajp_probe", "string truncated"))?,
        *buf.get(at + 1).ok_or_else(|| Error::transport("ajp_probe", "string truncated"))?,
    ]) as usize;
    let text = String::from_utf8_lossy(buf.get(at + 2..at + 2 + len).ok_or_else(|| Error::transport("ajp_probe", "string truncated"))?).into_owned();
    Ok((text, at + 2 + len))
}

/// Builds a FORWARD_REQUEST packet: prefix 2, method, URI, method path, addresses,
/// headers. No attributes: is_ssl false ends the variable section.
fn forward_request(req: &Request, host: &str, port: u16) -> Vec<u8> {
    let mut payload: Vec<u8> = Vec::new();
    payload.extend_from_slice(&0x0002u16.to_be_bytes()); // prefix
    payload.extend_from_slice(&method_code(&req.method).to_be_bytes());
    put_string(&mut payload, &req.path);
    put_string(&mut payload, &req.path); // method path mirrors the URI in the minimal form
    payload.extend_from_slice(&[0u8; 4]); // remote addr: unset
    put_string(&mut payload, host); // remote host
    payload.extend_from_slice(&[0u8; 4]); // server addr: unset
    payload.extend_from_slice(&port.to_be_bytes());
    payload.push(0x00); // is_ssl
    let mut headers: Vec<(String, String)> = req
        .headers
        .iter()
        .filter(|(h, _)| !h.eq_ignore_ascii_case("host"))
        .cloned()
        .collect();
    headers.push(("host".to_string(), req.host_header()));
    payload.extend_from_slice(&(headers.len() as u16).to_be_bytes());
    for (name, value) in &headers {
        // Known short header names use their single-byte code; others are strings.
        let code = header_code(name);
        if let Some(code) = code {
            payload.push(code);
        } else {
            put_string(&mut payload, name);
        }
        put_string(&mut payload, value);
    }
    encode(2, &payload)
}

/// The AJP method codes (subset).
fn method_code(method: &str) -> u16 {
    match method.to_uppercase().as_str() {
        "OPTIONS" => 1,
        "GET" => 2,
        "HEAD" => 3,
        "POST" => 4,
        "PUT" => 5,
        "DELETE" => 6,
        "TRACE" => 7,
        "PROPFIND" => 8,
        "DEBUG" => 9,
        "PATCH" => 10,
        "CONNECT" => 11,
        _ => 2,
    }
}

/// The single-byte codes for the known request header names (AJP13 header table:
/// 0x01..0x14 on the request side).
fn header_code(name: &str) -> Option<u8> {
    Some(match name.to_lowercase().as_str() {
        "accept" => 0x01,
        "accept-charset" => 0x02,
        "accept-encoding" => 0x03,
        "accept-language" => 0x04,
        "accept-ranges" => 0x05,
        "authorization" => 0x06,
        "cache-control" => 0x07,
        "connection" => 0x08,
        "content-length" => 0x09,
        "content-type" => 0x0A,
        "cookie" => 0x0B,
        "cookie2" => 0x0C,
        "date" => 0x0D,
        "expect" => 0x0E,
        "host" => 0x0F,
        "if-modified-since" => 0x10,
        "pragma" => 0x11,
        "referer" => 0x12,
        "transfer-encoding" => 0x13,
        "user-agent" => 0x14,
        _ => return None,
    })
}

/// Decodes a SEND_HEADERS payload: status, message, headers. The status is an AJP code
/// whose low sixteen bits are the HTTP status and whose category byte is surfaced.
fn decode_send_headers(payload: &[u8]) -> Result<(u16, u8, Vec<(String, String)>)> {
    let status_raw = u32::from_be_bytes([
        *payload.first().ok_or_else(|| Error::transport("ajp_probe", "status truncated"))?,
        *payload.get(1).ok_or_else(|| Error::transport("ajp_probe", "status truncated"))?,
        *payload.get(2).ok_or_else(|| Error::transport("ajp_probe", "status truncated"))?,
        *payload.get(3).ok_or_else(|| Error::transport("ajp_probe", "status truncated"))?,
    ]);
    let (_message, at) = read_string(payload, 4)?;
    let count = u16::from_be_bytes([
        *payload.get(at).ok_or_else(|| Error::transport("ajp_probe", "count truncated"))?,
        *payload.get(at + 1).ok_or_else(|| Error::transport("ajp_probe", "count truncated"))?,
    ]) as usize;
    let mut headers = Vec::new();
    let mut at = at + 2;
    for _ in 0..count {
        // Header name: a one-byte code from the 0xA0..0xBF block, or a string. The
        // length prefix of a string starts with 0x00, so the code block is the only
        // safe discriminator — any byte ≤ 0x1F could be the high byte of a length.
        let (name, next) = if at < payload.len() && (0xA0..=0xBF).contains(&payload[at]) {
            let code = payload[at];
            at += 1;
            (known_header_name(code).to_string(), at)
        } else {
            read_string(payload, at)?
        };
        let (value, next) = read_string(payload, next)?;
        at = next;
        headers.push((name, value));
    }
    let category = ((status_raw >> 24) & 0xFF) as u8;
    let status = (status_raw & 0xFFFF) as u16;
    Ok((status, category, headers))
}

/// Maps the response-side single-byte codes back to names (AJP13: 0x01..0x14 plus the
/// 0xA0xx status/location/cookie codes; unknown codes surface as `x-ajp-header`).
fn known_header_name(code: u8) -> &'static str {
    match code {
        0x01 => "accept",
        0x02 => "accept-charset",
        0x03 => "accept-encoding",
        0x04 => "accept-language",
        0x05 => "accept-ranges",
        0x06 => "authorization",
        0x07 => "cache-control",
        0x08 => "connection",
        0x09 => "content-length",
        0x0A => "content-type",
        0x0B => "cookie",
        0x0C => "cookie2",
        0x0D => "date",
        0x0E => "expect",
        0x0F => "host",
        0x10 => "if-modified-since",
        0x11 => "pragma",
        0x12 => "referer",
        0x13 => "transfer-encoding",
        0x14 => "user-agent",
        0xA0 => "x-ajp-0xa0",
        _ => "x-ajp-header",
    }
}

/// Runs one AJP exchange and returns the parsed response.
pub async fn exchange(host: &str, port: u16, req: &Request) -> Result<(u16, Vec<(String, String)>, Vec<u8>)> {
    let mut io = connect(host, port).await?;
    io.write_all(&forward_request(req, host, port)).await.map_err(|e| Error::transport("ajp_probe", e.to_string()))?;
    let mut status: Option<u16> = None;
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut body: Vec<u8> = Vec::new();
    loop {
        let packet = read_packet(&mut io).await?;
        match packet.r#type {
            3 => {
                let (s, _category, h) = decode_send_headers(&packet.payload)?;
                status = Some(s);
                headers = h;
            }
            4 => {
                // SEND_BODY: 2-byte length then the chunk.
                let len = u16::from_be_bytes([
                    *packet.payload.first().ok_or_else(|| Error::transport("ajp_probe", "body truncated"))?,
                    *packet.payload.get(1).ok_or_else(|| Error::transport("ajp_probe", "body truncated"))?,
                ]) as usize;
                body.extend_from_slice(packet.payload.get(2..2 + len).unwrap_or(&[]));
            }
            5 => break,
            6 => {} // START
            other => return Err(Error::transport("ajp_probe", format!("packet type {other}"))),
        }
    }
    Ok((status.unwrap_or(0), headers, body))
}

/// The transport shape: `path` is the URI, headers ride along, body is appended as a
/// FORWARD_REQUEST_BODY packet.
pub struct AjpProbe;

#[async_trait::async_trait]
impl Transport for AjpProbe {
    fn name(&self) -> String {
        "ajp_probe".to_string()
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        let start = std::time::Instant::now();
        let port = if req.port != 0 { req.port } else { 8009 };
        let (status, headers, body) = exchange(&req.host, port, req).await?;
        Ok(Response { status, headers, body, wall_ms: start.elapsed().as_millis() as u64 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_encoding_has_the_magic_and_length() {
        let p = encode(2, &[1, 2, 3]);
        assert_eq!(p[0], 0x12);
        assert_eq!(p[1], 0x34);
        assert_eq!(u16::from_be_bytes([p[2], p[3]]) as usize, 6);
        assert_eq!(p[4], 2);
    }
}