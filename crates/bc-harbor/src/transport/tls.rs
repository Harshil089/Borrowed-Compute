//! Raw TLS transport (PART 3.1): a hand-rolled ClientHello builder with full control
//! over the wire shape — version, cipher list, extension list and order, GREASE
//! injection, SNI, ALPN, session tickets, key-share groups and a post-quantum hybrid
//! knob (X25519MLKEM768) — plus a ServerHello parser and a [`TlsProbe`] transport.
//!
//! The probe never completes the handshake: it sends the ClientHello, reads one
//! ServerHello record and reports the negotiated shape. That is enough to answer
//! "what does the front-end pick when we offer exactly this", and it keeps the probe
//! dependency-free of any TLS stack's opinion.

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::{Error, Result};
use crate::transport::{connect, Request, Response, Transport};

// Key-share group identifiers.
const GROUP_X25519: u16 = 0x001D;
const GROUP_P256: u16 = 0x0017;
/// The hybrid post-quantum group: X25519 + ML-KEM-768 (RFC draft-kwiatkowski).
pub const GROUP_X25519_MLKEM768: u16 = 0x6399;

// Extension types used by the builder.
const EXT_SERVER_NAME: u16 = 0;
const EXT_SUPPORTED_GROUPS: u16 = 10;
const EXT_SIGNATURE_ALGORITHMS: u16 = 13;
const EXT_ALPN: u16 = 16;
const EXT_SESSION_TICKET: u16 = 35;
const EXT_SUPPORTED_VERSIONS: u16 = 43;
const EXT_KEY_SHARE: u16 = 51;
const EXT_COMPRESS_CERTIFICATE: u16 = 27;
/// A deliberately dubious GREASE extension type, for injection testing.
const EXT_GREASE: u16 = 0xA4A4;

/// Signature algorithm codes the builder advertises (a stable, small set).
const SIGNATURE_SCHEMES: [u16; 4] = [0x0804, 0x0403, 0x0503, 0x0401]; // rsa_pss, ed25519, ecdsa_secp256r1, rsa

/// Well-known cipher suites, for readable reports. Unknown suites print as hex.
fn cipher_name(id: u16) -> String {
    match id {
        0x1301 => "TLS_AES_128_GCM_SHA256".into(),
        0x1302 => "TLS_AES_256_GCM_SHA384".into(),
        0x1303 => "TLS_CHACHA20_POLY1305_SHA256".into(),
        0xC02F => "TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256".into(),
        0xC030 => "TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384".into(),
        0x002F => "TLS_RSA_WITH_AES_128_CBC_SHA".into(),
        0x000A => "TLS_RSA_WITH_3DES_EDE_CBC_SHA".into(),
        0x0005 => "TLS_RSA_WITH_RC4_128_SHA".into(),
        0x00FF => "TLS_EMPTY_RENEGOTIATION_INFO_SCSV".into(),
        _ => format!("0x{id:04X}"),
    }
}

/// A ClientHello shape specification. Every knob is explicit so a probe can be
/// fingerprint-identical to a profile or deliberately odd.
#[derive(Debug, Clone)]
pub struct ClientHelloSpec {
    /// The legacy_version recorded in the handshake body.
    pub version: u16,
    /// Offer TLS 1.3 via supported_versions (adds 0x0304 and the 1.3 suites).
    pub tls13: bool,
    /// Cipher suites, in preference order.
    pub ciphers: Vec<u16>,
    /// Server name indication.
    pub sni: Option<String>,
    /// ALPN protocols, in offer order.
    pub alpn: Vec<String>,
    /// Key-share groups, in offer order; each becomes a key_share entry.
    pub groups: Vec<u16>,
    /// Insert a GREASE extension first.
    pub grease: bool,
    /// Advertise the session_ticket extension.
    pub session_ticket: bool,
    /// Advertise the compress_certificate extension (brotli + zlib).
    pub cert_compression: bool,
    /// Extension emission order, by type. Types not listed keep build order at the end.
    pub extension_order: Option<Vec<u16>>,
}

impl ClientHelloSpec {
    /// A modern Chrome-like shape: TLS 1.3 suites, X25519 + hybrid ML-KEM-768, h2.
    pub fn modern(sni: &str) -> Self {
        ClientHelloSpec {
            version: 0x0303,
            tls13: true,
            ciphers: vec![0x1301, 0x1302, 0x1303, 0x00FF],
            sni: Some(sni.to_string()),
            alpn: vec!["h2".into(), "http/1.1".into()],
            groups: vec![GROUP_X25519, GROUP_X25519_MLKEM768, GROUP_P256],
            grease: true,
            session_ticket: true,
            cert_compression: true,
            extension_order: None,
        }
    }

    /// A narrow, deliberately failing shape: one legacy suite, no hybrid group.
    /// Servers that demand ML-KEM-768 will refuse or downgrade — the anomaly a
    /// desync pair or an ALPN fingerprint is measured against.
    pub fn narrow(sni: &str) -> Self {
        ClientHelloSpec {
            version: 0x0303,
            tls13: false,
            ciphers: vec![0x000A, 0x00FF],
            sni: Some(sni.to_string()),
            alpn: vec!["http/1.1".into()],
            groups: vec![GROUP_X25519],
            grease: false,
            session_ticket: false,
            cert_compression: false,
            extension_order: None,
        }
    }

    /// The TLS 1.3 suite list implied by `tls13`.
    fn cipher_list(&self) -> Vec<u16> {
        let mut out = if self.tls13 { vec![0x1301, 0x1302, 0x1303] } else { vec![] };
        out.extend(self.ciphers.iter().copied());
        out
    }

    /// Serializes the handshake body (everything after the 4-byte handshake header).
    fn build_body(&self) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&self.version.to_be_bytes());
        // A deterministic 32-byte random: the shape is what matters, not entropy.
        body.extend_from_slice(&[0x11u8; 32]);
        body.push(0x00); // empty legacy_session_id
        // cipher_suites<2..2^16-2>
        let ciphers = self.cipher_list();
        body.extend_from_slice(&((ciphers.len() * 2) as u16).to_be_bytes());
        for c in &ciphers {
            body.extend_from_slice(&c.to_be_bytes());
        }
        body.push(0x01); // one legacy compression method
        body.push(0x00);
        let exts = self.build_extensions();
        body.extend_from_slice(&((exts.len() + 2) as u16).to_be_bytes());
        body.extend_from_slice(&exts);
        body
    }

    fn build_extensions(&self) -> Vec<u8> {
        let mut named: Vec<(u16, Vec<u8>)> = Vec::new();
        if self.grease {
            named.push((EXT_GREASE, vec![0x1A, 0x1A]));
        }
        if let Some(sni) = &self.sni {
            let mut data = Vec::new();
            // server_name list: u16 list length, then {u8 type, u16 len, name}.
            data.extend_from_slice(&((sni.len() + 4) as u16).to_be_bytes());
            data.push(0x00); // host_name
            data.extend_from_slice(&((sni.len()) as u16).to_be_bytes());
            data.extend_from_slice(sni.as_bytes());
            named.push((EXT_SERVER_NAME, data));
        }
        if !self.groups.is_empty() {
            named.push((EXT_SUPPORTED_GROUPS, groups_bytes(&self.groups)));
            let mut data = Vec::new();
            for g in &self.groups {
                // Placeholder key material: 32 bytes per group. The probe reads the
                // ServerHello only, so the server's choice of group is the signal.
                data.extend_from_slice(&g.to_be_bytes());
                data.extend_from_slice(&16u16.to_be_bytes());
                data.extend_from_slice(&[0x00u8; 32]);
            }
            named.push((EXT_KEY_SHARE, data));
        }
        {
            let mut data = Vec::new();
            let list: Vec<u16> = SIGNATURE_SCHEMES.to_vec();
            data.extend_from_slice(&((list.len() * 2) as u16).to_be_bytes());
            for s in &list {
                data.extend_from_slice(&s.to_be_bytes());
            }
            named.push((EXT_SIGNATURE_ALGORITHMS, data));
        }
        if !self.alpn.is_empty() {
            let mut data = Vec::new();
            let mut list = Vec::new();
            for p in &self.alpn {
                list.push(p.len() as u8);
                list.extend_from_slice(p.as_bytes());
            }
            data.extend_from_slice(&((list.len()) as u16).to_be_bytes());
            data.extend_from_slice(&list);
            named.push((EXT_ALPN, data));
        }
        if self.session_ticket {
            named.push((EXT_SESSION_TICKET, vec![]));
        }
        if self.cert_compression {
            named.push((
                EXT_COMPRESS_CERTIFICATE,
                vec![0x01, 0x02, 0x00, 0x01, 0x00, 0x02], // brotli + zlib
            ));
        }
        if self.tls13 {
            named.push((EXT_SUPPORTED_VERSIONS, vec![0x02, 0x03, 0x04, 0x03, 0x03]));
        }
        // Order control: listed types first (in the listed order), unlisted after.
        if let Some(order) = &self.extension_order {
            named.sort_by_key(|(t, _)| match order.iter().position(|x| x == t) {
                Some(i) => i as u32,
                None => u32::MAX,
            });
        }
        let mut out = Vec::new();
        for (t, data) in &named {
            out.extend_from_slice(&t.to_be_bytes());
            out.extend_from_slice(&((data.len()) as u16).to_be_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    /// Serializes the full record: TLSPlaintext + Handshake header + body.
    pub fn build(&self) -> Vec<u8> {
        let body = self.build_body();
        let mut hs = Vec::with_capacity(4 + body.len());
        hs.push(0x01); // client_hello
        hs.extend_from_slice(&(((body.len()) as u32).to_be_bytes())[1..]);
        hs.extend_from_slice(&body);
        let mut out = Vec::with_capacity(5 + hs.len());
        out.push(0x16); // handshake
        out.extend_from_slice(&0x0301u16.to_be_bytes());
        out.extend_from_slice(&((hs.len()) as u16).to_be_bytes());
        out.extend_from_slice(&hs);
        out
    }
}

fn groups_bytes(groups: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&((groups.len() * 2) as u16).to_be_bytes());
    for g in groups {
        out.extend_from_slice(&g.to_be_bytes());
    }
    out
}

/// One extension in a parsed ServerHello.
#[derive(Debug, Clone)]
pub struct Ext {
    /// The extension type.
    pub ext_type: u16,
    /// The raw payload.
    pub payload: Vec<u8>,
}

impl Ext {
    /// The payload rendered for a report: printable ASCII as `text`, else hex.
    pub fn render(&self) -> String {
        let printable = self.payload.iter().all(|b| b.is_ascii_graphic() || b.is_ascii_whitespace());
        if printable && !self.payload.is_empty() {
            format!(
                "ext({})=\"{}\"",
                self.ext_type,
                String::from_utf8_lossy(&self.payload)
            )
        } else {
            format!("ext({})=0x{}", self.ext_type, hex(&self.payload))
        }
    }
}

/// A parsed ServerHello.
#[derive(Debug, Clone)]
pub struct ServerHello {
    /// The negotiated version.
    pub version: u16,
    /// The selected cipher suite.
    pub cipher: u16,
    /// The selected compression method.
    pub compression: u8,
    /// The extensions, in wire order.
    pub exts: Vec<Ext>,
}

impl ServerHello {
    /// The selected ALPN protocol, if the server answered one.
    pub fn alpn(&self) -> Option<String> {
        let ext = self.exts.iter().find(|e| e.ext_type == EXT_ALPN)?;
        // payload: u16 list length, then {u8 len, proto} entries.
        let data = &ext.payload;
        if data.len() < 2 {
            return None;
        }
        let list_len = u16::from_be_bytes([data[0], data[1]]) as usize;
        // The server selects one protocol: read the first entry.
        let at = 2;
        if at >= list_len.min(data.len()) || data.len() < at + 1 {
            return None;
        }
        let len = data[at] as usize;
        if at + 1 + len > data.len() {
            return None;
        }
        Some(String::from_utf8_lossy(&data[at + 1..at + 1 + len]).into_owned())
    }

    /// The selected key-share group, from the key_share extension (if present).
    pub fn group(&self) -> Option<u16> {
        let ext = self.exts.iter().find(|e| e.ext_type == EXT_KEY_SHARE)?;
        let d = &ext.payload;
        if d.len() < 2 {
            return None;
        }
        // TLS 1.3: client-shared u16 group, u16 ke len, key.
        Some(u16::from_be_bytes([d[0], d[1]]))
    }

    /// A one-line summary for the probe body.
    pub fn summary(&self) -> String {
        let alpn = self.alpn().unwrap_or_else(|| "-".into());
        let group = self.group().map(|g| format!("0x{g:04X}")).unwrap_or_else(|| "-".into());
        let exts: Vec<String> = self.exts.iter().map(Ext::render).collect();
        format!(
            "version=0x{:04X} cipher=0x{:04X}({}) compression={} alpn={} group={} {}",
            self.version,
            self.cipher,
            cipher_name(self.cipher),
            self.compression,
            alpn,
            group,
            exts.join(" ")
        )
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Parses one ServerHello from a byte buffer that starts at a TLSPlaintext record.
/// Returns the ServerHello and the number of bytes consumed.
pub fn parse_server_hello(buf: &[u8]) -> Result<(ServerHello, usize)> {
    if buf.len() < 5 || buf[0] != 0x16 {
        return Err(Error::transport("tls", format!("not a handshake record: 0x{:02X}", buf.first().copied().unwrap_or(0))));
    }
    let rec_len = u16::from_be_bytes([buf[3], buf[4]]) as usize;
    if buf.len() < 5 + rec_len {
        return Err(Error::transport("tls", "truncated record"));
    }
    let hs = &buf[5..5 + rec_len];
    if hs.len() < 4 || hs[0] != 0x02 {
        return Err(Error::transport("tls", format!("handshake type {} (want 2)", hs.first().copied().unwrap_or(0))));
    }
    let hs_len = ((hs[1] as usize) << 16) | ((hs[2] as usize) << 8) | hs[3] as usize;
    if hs.len() < 4 + hs_len {
        return Err(Error::transport("tls", "truncated ServerHello"));
    }
    let body = &hs[4..4 + hs_len];
    let mut at = 0;
    let take = |n: usize, at: &mut usize| -> Result<&[u8]> {
        if *at + n > body.len() {
            return Err(Error::transport("tls", "truncated ServerHello body"));
        }
        let s = &body[*at..*at + n];
        *at += n;
        Ok(s)
    };
    let v = take(2, &mut at)?;
    let version = u16::from_be_bytes([v[0], v[1]]);
    let _random = take(32, &mut at)?;
    let sid_len = take(1, &mut at)?[0] as usize;
    let _sid = take(sid_len, &mut at)?;
    let c = take(2, &mut at)?;
    let cipher = u16::from_be_bytes([c[0], c[1]]);
    let compression = take(1, &mut at)?[0];
    // The extension block carries a u16 total-length prefix (TLS 1.2 vector).
    let exts_end = if at + 2 > body.len() {
        body.len()
    } else {
        let block_len = u16::from_be_bytes([body[at], body[at + 1]]) as usize;
        at += 2;
        (at + block_len).min(body.len())
    };
    let mut exts = Vec::new();
    while at + 4 <= exts_end {
        let t = u16::from_be_bytes([body[at], body[at + 1]]);
        let len = u16::from_be_bytes([body[at + 2], body[at + 3]]) as usize;
        at += 4;
        if at + len > exts_end {
            break;
        }
        exts.push(Ext { ext_type: t, payload: body[at..at + len].to_vec() });
        at += len;
    }
    Ok((ServerHello { version, cipher, compression, exts }, 5 + rec_len))
}

/// A transport that speaks the raw TLS probe: offer exactly the ClientHello, read the
/// ServerHello, report the shape. The path is the port (or `host:port`); when the
/// asset port is set it wins over the path.
pub struct TlsProbe {
    spec: ClientHelloSpec,
}

impl TlsProbe {
    /// Builds a probe from a ClientHello shape.
    pub fn new(spec: ClientHelloSpec) -> Self {
        TlsProbe { spec }
    }

    /// Resolves the target port: the request port, else the path if numeric, else 443.
    fn target_port(&self, req: &Request) -> u16 {
        if req.port != 0 {
            return req.port;
        }
        let path = req.path.split('/').next().unwrap_or("");
        let path = path.split(':').next().unwrap_or(path);
        path.parse().unwrap_or(443)
    }

    /// Sends the ClientHello and parses the ServerHello reply.
    pub async fn exchange(&self, host: &str, port: u16) -> Result<ServerHello> {
        let mut io = connect(host, port).await?;
        let hello = self.spec.build();
        io.write_all(&hello).await?;
        // The ServerHello may arrive split across reads; gather until one full record.
        let mut buf = Vec::new();
        let mut head = [0u8; 5];
        io.read_exact(&mut head).await?;
        let len = u16::from_be_bytes([head[3], head[4]]) as usize;
        buf.extend_from_slice(&head);
        let mut rest = vec![0u8; len];
        io.read_exact(&mut rest).await?;
        buf.extend_from_slice(&rest);
        let (sh, _) = parse_server_hello(&buf)?;
        io.shutdown().await.ok();
        Ok(sh)
    }
}

#[async_trait::async_trait]
impl Transport for TlsProbe {
    fn name(&self) -> String {
        "tls_probe".to_string()
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        let port = self.target_port(req);
        let sh = self.exchange(&req.host, port).await?;
        Ok(Response {
            status: 200,
            headers: vec![("content-type".into(), "text/plain".into())],
            body: format!("{}\n", sh.summary()).into_bytes(),
            wall_ms: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn builder_shape_is_on_the_wire() {
        let spec = ClientHelloSpec::modern("probe.example");
        let hello = spec.build();
        assert_eq!(hello[0], 0x16);
        assert_eq!(hello[5], 0x01); // client_hello
        // legacy_version, then 32 random bytes.
        assert_eq!(&hello[9..11], &[0x03, 0x03]);
        // SNI is present: the name follows its 2-byte length inside the extension.
        let sni_at = hello
            .windows(b"probe.example".len())
            .position(|w| w == b"probe.example")
            .expect("SNI missing");
        assert_eq!(hello[sni_at - 2..sni_at], [0x00, 0x0d], "SNI length prefix");
        // The hybrid group is offered.
        assert!(hello.windows(2).any(|w| w == GROUP_X25519_MLKEM768.to_be_bytes()));
        // Narrow omits the hybrid group and the GREASE extension.
        let narrow = ClientHelloSpec::narrow("probe.example").build();
        assert!(!narrow.windows(2).any(|w| w == GROUP_X25519_MLKEM768.to_be_bytes()));
        assert!(!narrow.windows(2).any(|w| w == EXT_GREASE.to_be_bytes()));
    }

    #[test]
    fn extension_order_is_honored() {
        let mut spec = ClientHelloSpec::modern("x.example");
        spec.extension_order = Some(vec![EXT_ALPN, EXT_SERVER_NAME]);
        let hello = spec.build();
        // Distinctive payloads: the ALPN protocol bytes and the SNI hostname.
        let alpn_at = hello.windows(3).position(|w| w == b"\x02h2").expect("ALPN missing");
        let sni_at = hello.windows(9).position(|w| w == b"x.example").expect("SNI missing");
        assert!(alpn_at < sni_at, "ALPN should precede SNI per the order");
        // Without the order knob, SNI (built early) precedes ALPN.
        let plain = ClientHelloSpec::modern("x.example").build();
        let alpn_at = plain.windows(3).position(|w| w == b"\x02h2").expect("ALPN missing");
        let sni_at = plain.windows(9).position(|w| w == b"x.example").expect("SNI missing");
        assert!(sni_at < alpn_at, "default order puts SNI first");
    }

    /// A fixture that answers one ClientHello with a hand-built ServerHello carrying
    /// a custom extension whose payload is printable (the seeded needle).
    async fn serve_one(server_hello_body: Vec<u8>) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut head = [0u8; 5];
            sock.read_exact(&mut head).await.unwrap();
            let len = u16::from_be_bytes([head[3], head[4]]) as usize;
            let mut rest = vec![0u8; len];
            sock.read_exact(&mut rest).await.unwrap();
            let mut record = Vec::new();
            record.push(0x16);
            record.extend_from_slice(&0x0303u16.to_be_bytes());
            record.extend_from_slice(&((server_hello_body.len() + 4) as u16).to_be_bytes());
            record.push(0x02);
            record.extend_from_slice(&(((server_hello_body.len()) as u32).to_be_bytes())[1..]);
            record.extend_from_slice(&server_hello_body);
            sock.write_all(&record).await.unwrap();
            sock.shutdown().await.ok();
            port
        });
        port
    }

    fn seeded_server_hello() -> Vec<u8> {
        let mut exts = Vec::new();
        // A dubious extension carrying printable text (the seeded needle).
        let payload = b"seeded-tls-weak";
        exts.extend_from_slice(&0xFF01u16.to_be_bytes());
        exts.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        exts.extend_from_slice(payload);
        // ALPN: h2 (list length prefix, then {u8 len, proto}).
        exts.extend_from_slice(&EXT_ALPN.to_be_bytes());
        exts.extend_from_slice(&5u16.to_be_bytes());
        exts.extend_from_slice(&[0x00, 0x03, 0x02, b'h', b'2']);
        let mut body = Vec::new();
        body.extend_from_slice(&0x0303u16.to_be_bytes());
        body.extend_from_slice(&[0x22u8; 32]);
        body.push(0x00); // sid
        body.extend_from_slice(&0xC02Fu16.to_be_bytes());
        body.push(0x00); // compression
        body.extend_from_slice(&((exts.len() + 2) as u16).to_be_bytes());
        body.extend_from_slice(&exts);
        body
    }

    #[tokio::test]
    async fn probe_reports_the_server_hello() {
        let port = serve_one(seeded_server_hello()).await;
        let probe = TlsProbe::new(ClientHelloSpec::modern("probe.example"));
        let resp = probe
            .round_trip(&Request { method: "GET".into(), path: "443".into(), host: "127.0.0.1".into(), port, headers: vec![], body: vec![] })
            .await
            .unwrap();
        assert_eq!(resp.status, 200);
        let text = String::from_utf8_lossy(&resp.body);
        assert!(text.contains("seeded-tls-weak"), "body: {text}");
        assert!(text.contains("cipher=0xC02F(TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256)"), "body: {text}");
        assert!(text.contains("alpn=h2"), "body: {text}");
    }
}