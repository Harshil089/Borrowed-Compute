//! WebSocket frames over TCP, RFC 6455: handshake by hand, client frames masked,
//! server frames parsed with the full length encoding (7/16/64-bit) and the control
//! opcodes handled (ping → pong, close → done).
//!
//! The probe sends one masked text frame carrying the request path plus headers as a
//! compact JSON envelope and collects server frames until close or one text frame, which
//! is the shape the ws injection probes need.

use async_trait::async_trait;
use base64::Engine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::{Error, Result};
use crate::transport::{connect, Request, Response, Transport};

/// RFC 6455 client.
#[derive(Debug, Default)]
pub struct WsFrames;

impl WsFrames {
    fn port(&self, req: &Request) -> u16 {
        if req.port != 0 { req.port } else { 80 }
    }
}

#[async_trait]
impl Transport for WsFrames {
    fn name(&self) -> String {
        "ws_frames".to_string()
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        let mut io = connect(&req.host, self.port(req)).await?;

        // Handshake by hand: the key is 16 random bytes, base64; the accept check uses
        // the RFC 6455 GUID concatenation (sha1, then base64).
        use rand::Rng;
        let mut key_bytes = [0u8; 16];
        rand::thread_rng().fill(&mut key_bytes[..]);
        let key = base64::engine::general_purpose::STANDARD.encode(key_bytes);
        let mut out = crate::transport::request_line(req);
        let mut host_seen = false;
        for (name, value) in &req.headers {
            out.push_str(&format!("{name}: {value}\r\n"));
            host_seen |= name.eq_ignore_ascii_case("host");
        }
        if !host_seen {
            out.push_str(&format!("host: {}\r\n", req.host_header()));
        }
        out.push_str(&format!("upgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-key: {key}\r\nsec-websocket-version: 13\r\n\r\n"));
        io.write_all(out.as_bytes()).await.map_err(|e| Error::transport("ws_frames", e.to_string()))?;

        // Read the handshake response head.
        let mut head = Vec::new();
        loop {
            let mut byte = [0u8; 1];
            io.read_exact(&mut byte).await.map_err(|e| Error::transport("ws_frames", format!("handshake: {e}")))?;
            head.push(byte[0]);
            if head.ends_with(b"\r\n\r\n") {
                break;
            }
            if head.len() > 16 * 1024 {
                return Err(Error::transport("ws_frames", "handshake head over 16 KiB"));
            }
        }
        let head_text = String::from_utf8_lossy(&head).into_owned();
        let mut lines = head_text.lines();
        let status_line = lines.next().unwrap_or_default().to_string();
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Error::transport("ws_frames", format!("bad status line {status_line:?}")))?;
        let headers: Vec<(String, String)> = lines
            .skip(1)
            .filter_map(|l| l.split_once(':').map(|(n, v)| (n.trim().to_string(), v.trim().to_string())))
            .collect();
        if status != 101 {
            return Err(Error::transport("ws_frames", format!("handshake refused with status {status}")));
        }
        // The accept key must be sha1(key + GUID), base64.
        let expected = {
            use sha1::Digest;
            let mut hasher = sha1::Sha1::new();
            hasher.update(key.as_bytes());
            hasher.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
            base64::engine::general_purpose::STANDARD.encode(hasher.finalize())
        };
        let presented = headers.iter().find(|(h, _)| h.eq_ignore_ascii_case("sec-websocket-accept")).map(|(_, v)| v.clone());
        if presented.as_deref() != Some(expected.as_str()) {
            return Err(Error::transport("ws_frames", "sec-websocket-accept mismatch"));
        }

        // One masked text frame carrying the envelope.
        let envelope = serde_json::json!({
            "method": req.method,
            "path": req.path,
            "headers": req.headers,
            "body": String::from_utf8_lossy(&req.body),
        })
        .to_string();
        let masked = mask_frame(true, 0x1, envelope.as_bytes(), &key_bytes);
        io.write_all(&masked).await.map_err(|e| Error::transport("ws_frames", e.to_string()))?;

        // Collect one text frame (or run to close), answering pings along the way.
        let mut body = Vec::new();
        loop {
            let (opcode, payload) = read_frame(&mut io).await?;
            match opcode {
                0x1 | 0x2 => {
                    body = payload;
                    break;
                }
                0x8 => break,
                0x9 => {
                    // Ping → pong, then keep reading.
                    let pong = mask_frame(true, 0xA, &payload, &key_bytes);
                    io.write_all(&pong).await.ok();
                }
                0xA => {}
                other => return Err(Error::transport("ws_frames", format!("opcode {other}"))),
            }
        }

        Ok(Response { status, headers, body, wall_ms: 0 })
    }
}

/// Builds one masked client frame.
fn mask_frame(fin: bool, opcode: u8, payload: &[u8], _key: &[u8; 16]) -> Vec<u8> {
    let mut mask = [0u8; 4];
    use rand::Rng;
    rand::thread_rng().fill(&mut mask[..]);
    let len = payload.len();
    let mut out = Vec::with_capacity(len + 14);
    out.push((if fin { 0x80 } else { 0 }) | opcode);
    if len < 126 {
        out.push(0x80 | len as u8);
    } else if len < 65536 {
        out.push(0x80 | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(&mask);
    for (i, byte) in payload.iter().enumerate() {
        out.push(byte ^ mask[i % 4]);
    }
    out
}

/// Reads one server frame (unmasked).
async fn read_frame<R: AsyncReadExt + Unpin>(io: &mut R) -> Result<(u8, Vec<u8>)> {
    let mut two = [0u8; 2];
    io.read_exact(&mut two).await.map_err(|e| Error::transport("ws_frames", format!("frame head: {e}")))?;
    let opcode = two[0] & 0x0F;
    let masked = two[1] & 0x80 != 0;
    let mut len = (two[1] & 0x7F) as u64;
    if len == 126 {
        let mut b = [0u8; 2];
        io.read_exact(&mut b).await.map_err(|e| Error::transport("ws_frames", e.to_string()))?;
        len = u16::from_be_bytes(b) as u64;
    } else if len == 127 {
        let mut b = [0u8; 8];
        io.read_exact(&mut b).await.map_err(|e| Error::transport("ws_frames", e.to_string()))?;
        len = u64::from_be_bytes(b);
    }
    if len > 16 * 1024 * 1024 {
        return Err(Error::transport("ws_frames", format!("frame of {len} bytes")));
    }
    let mut payload = vec![0u8; len as usize];
    io.read_exact(&mut payload).await.map_err(|e| Error::transport("ws_frames", e.to_string()))?;
    if masked {
        let mut m = [0u8; 4];
        io.read_exact(&mut m).await.map_err(|e| Error::transport("ws_frames", e.to_string()))?;
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= m[i % 4];
        }
    }
    Ok((opcode, payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masking_is_reversible() {
        let payload = b"hello frames";
        let masked = mask_frame(true, 0x1, payload, &[7u8; 16]);
        // The mask starts at byte 2+2 (or 2+14 for long frames); for short payloads the
        // mask bytes are at 2..6 and the payload after.
        let mask = [masked[2], masked[3], masked[4], masked[5]];
        let unmasked: Vec<u8> = masked[6..].iter().enumerate().map(|(i, b)| b ^ mask[i % 4]).collect();
        assert_eq!(unmasked, payload.to_vec());
    }
}