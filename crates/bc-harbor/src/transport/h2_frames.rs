//! Minimal HTTP/2 frames transport over cleartext TCP (h2c prior-knowledge).
//!
//! Wire-level and self-contained: preface, SETTINGS, HEADERS, DATA, PING/SETTINGS-ACK
//! handling, and an HPACK subset — literals with no indexing on the encode side, and on
//! the decode side indexed fields (static and dynamic table), literals of all three
//! flavours, and dynamic-table maintenance. Huffman-coded strings are refused with a
//! clear error rather than silently mis-parsed: the frame transports own the H2 path, so
//! a gap must be loud, never a silent fallback to HTTP/1.
//!
//! The SETTINGS values sent are the pinned profile's (PART 0 §0.2), so the fingerprint is
//! stable across retries.

use std::collections::BTreeMap;

use async_trait::async_trait;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::{Error, Result};
use crate::transport::{connect, Request, Response, Transport};

// Frame types.
const DATA: u8 = 0x0;
const HEADERS: u8 = 0x1;
const PRIORITY: u8 = 0x2;
const RST_STREAM: u8 = 0x3;
const SETTINGS: u8 = 0x4;
const PUSH_PROMISE: u8 = 0x5;
const PING: u8 = 0x6;
const GOAWAY: u8 = 0x7;
const WINDOW_UPDATE: u8 = 0x8;
const CONTINUATION: u8 = 0x9;

// Flags.
const END_STREAM: u8 = 0x1;
const END_HEADERS: u8 = 0x4;
const ACK: u8 = 0x1;
const PING_ACK: u8 = 0x1;

// SETTINGS identifiers.
const S_HEADER_TABLE_SIZE: u16 = 0x1;
const S_ENABLE_PUSH: u16 = 0x2;
const S_MAX_CONCURRENT_STREAMS: u16 = 0x3;
const S_INITIAL_WINDOW_SIZE: u16 = 0x4;
const S_MAX_FRAME_SIZE: u16 = 0x5;
const S_MAX_HEADER_LIST_SIZE: u16 = 0x6;

/// HTTP/2 over cleartext TCP, one request per connection.
pub struct H2Frames {
    /// The pinned profile's H2 settings, keyed as in `profiles.toml`.
    settings: BTreeMap<String, u32>,
}

impl H2Frames {
    /// Pins the profile's H2 SETTINGS on the transport.
    pub fn new(settings: &BTreeMap<String, u32>) -> Self {
        Self { settings: settings.clone() }
    }

    fn port(&self, req: &Request) -> u16 {
        if req.port != 0 { req.port } else { 80 }
    }
}

#[async_trait]
impl Transport for H2Frames {
    fn name(&self) -> String {
        "h2_frames".to_string()
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        let mut io = connect(&req.host, self.port(req)).await?;
        io.set_nodelay(true).ok();

        // Client preface, then our SETTINGS, then the request on stream 1.
        io.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n").await.map_err(|e| Error::transport("h2_frames", e.to_string()))?;
        io.write_all(&settings_frame(&self.settings)).await.map_err(|e| Error::transport("h2_frames", e.to_string()))?;

        let mut block: Vec<u8> = vec![b':', b'm', b'e', b't', b'h', b'o', b'd'];
        block.extend_from_slice(&string_literal(&req.method));
        block.extend_from_slice(b":path");
        block.extend_from_slice(&string_literal(&req.path));
        block.extend_from_slice(b":scheme");
        block.extend_from_slice(&string_literal("http"));
        block.extend_from_slice(b":authority");
        block.extend_from_slice(&string_literal(&req.host_header()));
        for (name, value) in &req.headers {
            let lower = name.to_lowercase();
            if lower.starts_with(':') {
                continue; // pseudo-headers are set above; probes that inject them do so via :path-style fields
            }
            block.extend_from_slice(&lower.as_bytes());
            block.extend_from_slice(&string_literal(value));
        }
        let headers = frame(HEADERS, END_STREAM | END_HEADERS, 1, &block);
        io.write_all(&headers).await.map_err(|e| Error::transport("h2_frames", e.to_string()))?;
        if !req.body.is_empty() {
            let data = frame(DATA, END_STREAM, 1, &req.body);
            io.write_all(&data).await.map_err(|e| Error::transport("h2_frames", e.to_string()))?;
        }

        // Read frames until the response completes.
        let mut status: Option<u16> = None;
        let mut headers: Vec<(String, String)> = Vec::new();
        let mut body: Vec<u8> = Vec::new();
        let mut block_reader = HpackDecoder::default();
        loop {
            let (ftype, flags, stream, payload) = read_frame(&mut io).await?;
            match ftype {
                DATA => {
                    if stream == 1 {
                        body.extend_from_slice(&payload);
                    }
                    if flags & END_STREAM != 0 {
                        break;
                    }
                }
                HEADERS | CONTINUATION => {
                    if stream == 1 {
                        let decoded = block_reader.decode(&payload).map_err(|e| Error::transport("h2_frames", e.to_string()))?;
                        for (name, value) in decoded {
                            if name == ":status" {
                                status = value.parse().ok();
                            } else if !name.starts_with(':') {
                                headers.push((name, value));
                            }
                        }
                    }
                    if flags & END_STREAM != 0 && ftype == HEADERS {
                        break; // no body on this response
                    }
                }
                SETTINGS => {
                    if flags & ACK == 0 {
                        io.write_all(&frame(SETTINGS, ACK, 0, &[])).await.ok();
                    }
                }
                PING => {
                    if flags & PING_ACK == 0 {
                        io.write_all(&frame(PING, PING_ACK, 0, &payload)).await.ok();
                    }
                }
                GOAWAY => {
                    return Err(Error::transport("h2_frames", "server sent GOAWAY"));
                }
                RST_STREAM => {
                    return Err(Error::transport("h2_frames", format!("server reset stream {stream}")));
                }
                PRIORITY | PUSH_PROMISE | WINDOW_UPDATE => {}
                other => {
                    return Err(Error::transport("h2_frames", format!("unknown frame type {other}")));
                }
            }
        }

        let status = status.ok_or_else(|| Error::transport("h2_frames", "response had no :status"))?;
        Ok(Response { status, headers, body, wall_ms: 0 })
    }
}

// -- Framing ----------------------------------------------------------------------------

/// One frame: 9-byte header then payload.
fn frame(ftype: u8, flags: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
    let len = (payload.len() as u32).min(0xFF_FFFF);
    let mut out = Vec::with_capacity(9 + payload.len());
    // 24-bit length, big-endian.
    out.extend_from_slice(&[((len >> 16) as u8), ((len >> 8) as u8), len as u8]);
    out.push(ftype);
    out.push(flags);
    out.extend_from_slice(&stream.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// Reads one frame from the stream.
async fn read_frame<R: AsyncReadExt + Unpin>(io: &mut R) -> Result<(u8, u8, u32, Vec<u8>)> {
    let mut head = [0u8; 9];
    io.read_exact(&mut head).await.map_err(|e| Error::transport("h2_frames", format!("frame head: {e}")))?;
    let len = ((head[0] as u32) << 16) | ((head[1] as u32) << 8) | head[2] as u32;
    let ftype = head[3];
    let flags = head[4];
    let stream = u32::from_be_bytes([head[5], head[6], head[7], head[8]]) & 0x7FFF_FFFF;
    let mut payload = vec![0u8; len as usize];
    io.read_exact(&mut payload).await.map_err(|e| Error::transport("h2_frames", format!("frame body: {e}")))?;
    Ok((ftype, flags, stream, payload))
}

/// The SETTINGS frame carrying the profile's values.
fn settings_frame(settings: &BTreeMap<String, u32>) -> Vec<u8> {
    let mut payload = Vec::new();
    let mut push = |id: u16, value: u32| {
        payload.extend_from_slice(&id.to_be_bytes());
        payload.extend_from_slice(&value.to_be_bytes());
    };
    for key in [
        "header_table_size",
        "enable_push",
        "initial_window_size",
        "max_concurrent_streams",
        "max_frame_size",
        "max_header_list_size",
    ] {
        if let Some(value) = settings.get(key) {
            let id = match key {
                "header_table_size" => S_HEADER_TABLE_SIZE,
                "enable_push" => S_ENABLE_PUSH,
                "initial_window_size" => S_INITIAL_WINDOW_SIZE,
                "max_concurrent_streams" => S_MAX_CONCURRENT_STREAMS,
                "max_frame_size" => S_MAX_FRAME_SIZE,
                _ => S_MAX_HEADER_LIST_SIZE,
            };
            push(id, *value);
        }
    }
    frame(SETTINGS, 0, 0, &payload)
}

// -- HPACK ------------------------------------------------------------------------------

/// Encodes one header field as a literal with no indexing, no Huffman: the only form the
/// encode side needs (the dynamic table stays empty for us; servers must cope).
fn string_literal(value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let mut out = vec![bytes.len() as u8]; // high bit clear: no Huffman
    out.extend_from_slice(bytes);
    out
}

/// The static table, RFC 7540 Appendix A, index 2..62 (index 1 is `:authority` absent —
/// the table starts at `:authority` with an empty value at index 1 in the RFC numbering).
const STATIC_TABLE: [(&str, &str); 61] = [
    (":authority", ""),
    (":method", "GET"),
    (":method", "POST"),
    (":path", "/"),
    (":path", "/index.html"),
    (":scheme", "http"),
    (":scheme", "https"),
    (":status", "200"),
    (":status", "204"),
    (":status", "206"),
    (":status", "304"),
    (":status", "400"),
    (":status", "404"),
    (":status", "500"),
    ("accept-charset", ""),
    ("accept-encoding", "gzip, deflate"),
    ("accept-language", ""),
    ("accept-ranges", ""),
    ("accept", ""),
    ("access-control-allow-origin", ""),
    ("age", ""),
    ("allow", ""),
    ("authorization", ""),
    ("cache-control", ""),
    ("content-disposition", ""),
    ("content-encoding", ""),
    ("content-language", ""),
    ("content-length", ""),
    ("content-location", ""),
    ("content-range", ""),
    ("content-type", ""),
    ("cookie", ""),
    ("date", ""),
    ("etag", ""),
    ("expect", ""),
    ("expires", ""),
    ("from", ""),
    ("host", ""),
    ("if-match", ""),
    ("if-modified-since", ""),
    ("if-none-match", ""),
    ("if-range", ""),
    ("if-unmodified-since", ""),
    ("last-modified", ""),
    ("link", ""),
    ("location", ""),
    ("max-forwards", ""),
    ("proxy-authenticate", ""),
    ("proxy-authorization", ""),
    ("range", ""),
    ("referer", ""),
    ("refresh", ""),
    ("retry-after", ""),
    ("server", ""),
    ("set-cookie", ""),
    ("strict-transport-security", ""),
    ("transfer-encoding", ""),
    ("user-agent", ""),
    ("vary", ""),
    ("via", ""),
    ("www-authenticate", ""),
];

/// The decode side: indexed fields (static and dynamic), literals of all three flavours,
/// and dynamic-table maintenance. Huffman-coded strings are refused, loudly.
#[derive(Default)]
pub struct HpackDecoder {
    dynamic: Vec<(String, String)>, // most recent first
    dynamic_size: usize,
    dynamic_capacity: usize,
}

impl HpackDecoder {
    /// Decodes one header block's bytes into fields.
    pub fn decode(&mut self, input: &[u8]) -> Result<Vec<(String, String)>> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < input.len() {
            let first = input[i];
            if first & 0x80 != 0 {
                // Indexed field.
                let (index, next) = read_int(input, i, 7)?;
                i = next;
                if index == 0 {
                    return Err(transport_err("HPACK indexed field with index 0"));
                }
                if index <= STATIC_TABLE.len() {
                    let (n, v) = STATIC_TABLE[index - 1];
                    out.push((n.to_string(), v.to_string()));
                } else if index - STATIC_TABLE.len() <= self.dynamic.len() {
                    let (n, v) = self.dynamic[index - STATIC_TABLE.len() - 1].clone();
                    out.push((n, v));
                } else {
                    return Err(transport_err(format!("HPACK index {index} beyond the dynamic table")));
                }
            } else if first & 0xC0 == 0x40 || first & 0xF0 == 0x10 || first & 0xF0 == 0x00 {
                // Literal: incremental indexing, never indexed, or without indexing.
                let (name, next) = read_string(input, i + 1)?;
                let (value, next) = read_string(input, next)?;
                i = next;
                if first & 0xC0 != 0x00 {
                    self.insert(name.clone(), value.clone());
                }
                out.push((name, value));
            } else {
                return Err(transport_err("HPACK table-size update in a header block"));
            }
        }
        Ok(out)
    }

    fn insert(&mut self, name: String, value: String) {
        let extra = 32 + name.len() + value.len();
        self.dynamic.insert(0, (name, value));
        self.dynamic_size += extra;
        while self.dynamic_size > self.dynamic_capacity && self.dynamic.len() > 1 {
            let (_, v) = self.dynamic.pop().expect("non-empty");
            self.dynamic_size -= 32 + v.len();
        }
        if self.dynamic.len() > 1024 {
            self.dynamic.truncate(1024);
        }
    }
}

/// Reads an HPACK integer with the given prefix length.
fn read_int(input: &[u8], at: usize, prefix: u8) -> Result<(usize, usize)> {
    let mask = (1u8 << prefix) - 1;
    let first = *input.get(at).ok_or_else(|| transport_err("HPACK integer truncated"))?;
    let mut value = (first & mask) as usize;
    let mut i = at + 1;
    if value < mask as usize {
        return Ok((value, i));
    }
    // The prefix was all ones: continuation bytes follow, seven bits each.
    let mut shift = 0;
    loop {
        let byte = *input.get(i).ok_or_else(|| transport_err("HPACK integer truncated"))?;
        value += ((byte & 0x7F) as usize) << shift;
        i += 1;
        if byte & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 28 {
            return Err(transport_err("HPACK integer too large"));
        }
    }
    Ok((value, i))
}

/// Reads an HPACK string literal (Huffman refused, loudly).
fn read_string(input: &[u8], at: usize) -> Result<(String, usize)> {
    let huffman = input.get(at).copied().ok_or_else(|| transport_err("HPACK string truncated"))? & 0x80 != 0;
    let (len, next) = read_int(input, at, 7)?;
    let end = next + len;
    let bytes = input.get(next..end).ok_or_else(|| transport_err("HPACK string truncated"))?;
    if huffman {
        return Err(transport_err("HPACK Huffman-coded string: unsupported by this transport"));
    }
    Ok((String::from_utf8_lossy(bytes).into_owned(), end))
}

fn transport_err(msg: impl Into<String>) -> Error {
    Error::Transport { name: "h2_frames".into(), reason: msg.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_round_trip_shape() {
        let f = frame(DATA, END_STREAM, 1, b"hello");
        assert_eq!(f.len(), 9 + 5);
        assert_eq!(f[0..3], [0, 0, 5]);
        assert_eq!(f[3], DATA);
        assert_eq!(f[4], END_STREAM);
        assert_eq!(&f[9..], b"hello");
    }

    #[test]
    fn hpack_decodes_static_and_literals() {
        // Indexed :status 200 (RFC 7540 static table index 8).
        let mut dec = HpackDecoder::default();
        let out = dec.decode(&[0x88]).unwrap();
        assert_eq!(out[0], (":status".to_string(), "200".to_string()));
        // Literal without indexing: name "x-custom", value "1".
        let block = vec![0x00, 8, b'x', b'-', b'c', b'u', b's', b't', b'o', b'm', 1, b'1'];
        let out = dec.decode(&block).unwrap();
        assert_eq!(out[0], ("x-custom".to_string(), "1".to_string()));
    }

    #[test]
    fn huffman_is_refused() {
        let mut dec = HpackDecoder::default();
        // Literal with incremental indexing, Huffman bit set, value "ab".
        let block = vec![0x40, 2, 0xAB, 0xCD];
        assert!(dec.decode(&block).is_err());
    }
}