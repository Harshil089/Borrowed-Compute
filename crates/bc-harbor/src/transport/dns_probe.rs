//! DNS probes, hand-rolled over UDP: A, AAAA, CNAME, TXT, NS and SOA queries with a
//! minimal wire-format encoder and parser (compression pointers included). No resolver
//! library below: the wire bytes the probe sends are exactly the bytes recorded.

use tokio::net::UdpSocket;

use crate::error::{Error, Result};

/// One answer record.
#[derive(Debug, Clone)]
pub struct Record {
    /// The record name.
    pub name: String,
    /// The record type.
    pub rtype: u16,
    /// The record data: the raw rdata bytes, decoded per type by [`Record::data`].
    pub rdata: Vec<u8>,
    /// Time to live.
    pub ttl: u32,
}

/// The query types the probes use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QType {
    /// A record.
    A,
    /// AAAA record.
    Aaaa,
    /// CNAME record.
    Cname,
    /// TXT record.
    Txt,
    /// NS record.
    Ns,
    /// SOA record.
    Soa,
}

impl QType {
    /// The wire type code.
    pub fn code(&self) -> u16 {
        match self {
            Self::A => 1,
            Self::Aaaa => 28,
            Self::Cname => 5,
            Self::Txt => 16,
            Self::Ns => 2,
            Self::Soa => 6,
        }
    }
}

/// Builds one query packet: random-ish id from the clock, one question.
fn build_query(name: &str, qtype: QType, id: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&[0x01, 0x00]); // RD=1
    out.extend_from_slice(&[0x00, 0x01]); // qdcount=1
    out.extend_from_slice(&[0x00, 0x00]); // ancount
    out.extend_from_slice(&[0x00, 0x00]); // nscount
    out.extend_from_slice(&[0x00, 0x00]); // arcount
    for label in name.split('.') {
        if label.is_empty() {
            continue;
        }
        out.push(label.len().min(63) as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0x00);
    out.extend_from_slice(&qtype.code().to_be_bytes());
    out.extend_from_slice(&0x0001u16.to_be_bytes()); // QCLASS IN
    out
}

/// Parses one name from the wire, following compression pointers. Returns the name and
/// the offset after it.
fn parse_name(buf: &[u8], mut at: usize) -> Result<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut jumped = false;
    let mut end = at;
    let mut hops = 0;
    loop {
        if hops > 32 {
            return Err(Error::transport("dns_probe", "name compression loop"));
        }
        let byte = *buf.get(at).ok_or_else(|| Error::transport("dns_probe", "name truncated"))?;
        if byte & 0xC0 == 0xC0 {
            // Pointer.
            let idx = (u16::from_be_bytes([byte, *buf.get(at + 1).ok_or_else(|| Error::transport("dns_probe", "pointer truncated"))?]) & 0x3FFF) as usize;
            if !jumped {
                end = at + 2;
                jumped = true;
            }
            at = idx;
            hops += 1;
            continue;
        }
        if byte == 0 {
            if !jumped {
                end = at + 1;
            }
            break;
        }
        let len = byte as usize;
        let start = at + 1;
        let stop = start + len;
        labels.push(String::from_utf8_lossy(buf.get(start..stop).ok_or_else(|| Error::transport("dns_probe", "label truncated"))?).into_owned());
        at = stop;
        if !jumped {
            end = at;
        }
        hops += 1;
    }
    Ok((labels.join("."), end))
}

/// Sends one query over UDP and parses every answer record.
pub async fn query(host: &str, port: u16, name: &str, qtype: QType) -> Result<Vec<Record>> {
    let socket = UdpSocket::bind("0.0.0.0:0").await.map_err(|e| Error::transport("dns_probe", format!("bind: {e}")))?;
    let addr = format!("{host}:{port}");
    socket.connect(&addr).await.map_err(|e| Error::transport("dns_probe", format!("connect {addr}: {e}")))?;
    let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u16).unwrap_or(0x1234);
    let packet = build_query(name, qtype, id);
    socket.send(&packet).await.map_err(|e| Error::transport("dns_probe", format!("send: {e}")))?;

    let mut buf = [0u8; 4096];
    let n = socket.recv(&mut buf).await.map_err(|e| Error::transport("dns_probe", format!("recv: {e}")))?;
    if n < 12 {
        return Err(Error::transport("dns_probe", "short response"));
    }
    let header = &buf[..12];
    let qdcount = u16::from_be_bytes([header[4], header[5]]) as usize;
    let ancount = u16::from_be_bytes([header[6], header[7]]) as usize;
    let nscount = u16::from_be_bytes([header[8], header[9]]) as usize;

    let mut at = 12;
    for _ in 0..qdcount {
        // The question name starts at offset 12 — past the header — so parse it
        // from the full buffer, not the header slice.
        let (_, next) = parse_name(&buf[..n], at)?;
        at = next;
        at += 4; // qtype + qclass
        if at > n {
            return Err(Error::transport("dns_probe", "question truncated"));
        }
    }

    let mut records = Vec::new();
    for _ in 0..(ancount + nscount) {
        let (name_out, next) = parse_name(&buf[..n], at)?;
        at = next;
        if at + 10 > n {
            break;
        }
        let rtype = u16::from_be_bytes([buf[at], buf[at + 1]]);
        let ttl = u32::from_be_bytes([buf[at + 4], buf[at + 5], buf[at + 6], buf[at + 7]]);
        let rdlength = u16::from_be_bytes([buf[at + 8], buf[at + 9]]) as usize;
        at += 10;
        let rdata = buf.get(at..at + rdlength).ok_or_else(|| Error::transport("dns_probe", "rdata truncated"))?.to_vec();
        at += rdlength;
        records.push(Record { name: name_out, rtype, rdata, ttl });
    }
    Ok(records)
}

impl Record {
    /// The decoded data: dotted quad for A, hex pairs for AAAA, quoted strings for TXT,
    /// otherwise the raw bytes.
    pub fn data(&self) -> String {
        match self.rtype {
            1 => {
                if self.rdata.len() == 4 {
                    format!("{}.{}.{}.{}", self.rdata[0], self.rdata[1], self.rdata[2], self.rdata[3])
                } else {
                    format!("{}", hex::encode(&self.rdata))
                }
            }
            28 => {
                if self.rdata.len() == 16 {
                    self.rdata.chunks(2).map(|c| format!("{:02x}", c[0])).collect::<Vec<_>>().join(":")
                } else {
                    hex::encode(&self.rdata)
                }
            }
            16 => {
                // TXT: one or more length-prefixed strings.
                let mut out = Vec::new();
                let mut i = 0;
                while i < self.rdata.len() {
                    let len = self.rdata[i] as usize;
                    i += 1;
                    if let Some(text) = self.rdata.get(i..i + len) {
                        out.push(String::from_utf8_lossy(text).into_owned());
                    }
                    i += len;
                }
                out.join(" ")
            }
            _ => String::from_utf8_lossy(&self.rdata).into_owned(),
        }
    }
}

/// A transport that answers DNS probes: `path` carries the query name, `port` the
/// server port (53 by convention), and the record data is returned as the body.
#[derive(Debug, Default)]
pub struct DnsProbe;

#[async_trait::async_trait]
impl crate::transport::Transport for DnsProbe {
    fn name(&self) -> String {
        "dns_probe".to_string()
    }

    async fn round_trip(&self, req: &crate::transport::Request) -> Result<crate::transport::Response> {
        let start = std::time::Instant::now();
        let (name, type_tail) = match req.path.rsplit_once('/') {
            Some((n, t)) => (n, t),
            None => (req.path.as_str(), "a"),
        };
        let qtype = match type_tail {
            "aaaa" => QType::Aaaa,
            "cname" => QType::Cname,
            "txt" => QType::Txt,
            "ns" => QType::Ns,
            "soa" => QType::Soa,
            _ => QType::A,
        };
        let port = if req.port != 0 { req.port } else { 53 };
        let records = query(&req.host, port, name, qtype).await?;
        let body = records.iter().map(|r| format!("{} {} {}\n", r.name, r.rtype, r.data())).collect::<Vec<_>>().join("");
        Ok(crate::transport::Response { status: if records.is_empty() { 404 } else { 200 }, headers: vec![], body: body.into_bytes(), wall_ms: start.elapsed().as_millis() as u64 })
    }
}