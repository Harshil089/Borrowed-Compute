//! Scratch: bisect which ClientHello extension triggers the server's alert.
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use bc_harbor::transport::tls::ClientHelloSpec;

fn probe(host: &str, spec: &ClientHelloSpec) -> String {
    let hello = spec.build();
    let addr = (host, 443).to_socket_addrs().unwrap().next().unwrap();
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    s.write_all(&hello).unwrap();
    let mut out = String::new();
    let mut buf = [0u8; 64];
    for _ in 0..3 {
        match s.read(&mut buf) {
            Ok(n) if n > 0 => {
                let rec = format!(
                    "{:02x} {:02x}{:02x} len={} lvl={} desc=0x{:02x}",
                    buf[0], buf[1], buf[2],
                    u16::from_be_bytes([buf[3], buf[4]]),
                    buf.get(5).copied().unwrap_or(0),
                    buf.get(6).copied().unwrap_or(0)
                );
                out.push_str(&format!(" [{}]", rec));
                if buf[0] != 0x15 {
                    break;
                }
            }
            _ => break,
        }
    }
    if out.is_empty() { "eof".to_string() } else { out }
}

#[test]
fn bisect_extensions() {
    let host = "example.com";

    // 1. Absolute minimum: one group, one cipher, no extras.
    let mut s = ClientHelloSpec::modern(host);
    s.grease = false;
    s.cert_compression = false;
    s.session_ticket = false;
    s.groups = vec![0x001D];
    s.ciphers = vec![0x1301];
    s.alpn = vec![];
    println!("minimum:            {}", probe(host, &s));

    // 2. + GREASE
    let mut s = ClientHelloSpec::modern(host);
    s.grease = true;
    s.cert_compression = false;
    s.session_ticket = false;
    s.groups = vec![0x001D];
    s.ciphers = vec![0x1301];
    s.alpn = vec![];
    println!("minimum + grease:   {}", probe(host, &s));

    // 3. + session_ticket
    let mut s = ClientHelloSpec::modern(host);
    s.grease = false;
    s.cert_compression = false;
    s.session_ticket = true;
    s.groups = vec![0x001D];
    s.ciphers = vec![0x1301];
    s.alpn = vec![];
    println!("minimum + ticket:   {}", probe(host, &s));

    // 4. + cert compression
    let mut s = ClientHelloSpec::modern(host);
    s.grease = false;
    s.cert_compression = true;
    s.session_ticket = false;
    s.groups = vec![0x001D];
    s.ciphers = vec![0x1301];
    s.alpn = vec![];
    println!("minimum + certcmp:  {}", probe(host, &s));

    // 5. + ML-KEM768 group
    let mut s = ClientHelloSpec::modern(host);
    s.grease = false;
    s.cert_compression = false;
    s.session_ticket = false;
    s.groups = vec![0x6399];
    s.ciphers = vec![0x1301];
    s.alpn = vec![];
    println!("minimum + mlkem768: {}", probe(host, &s));

    // 6. + ALPN
    let mut s = ClientHelloSpec::modern(host);
    s.grease = false;
    s.cert_compression = false;
    s.session_ticket = false;
    s.groups = vec![0x001D];
    s.ciphers = vec![0x1301];
    s.alpn = vec!["h2".to_string()];
    println!("minimum + alpn:     {}", probe(host, &s));

    // 7. full modern()
    println!("full modern():      {}", probe(host, &ClientHelloSpec::modern(host)));

    // 8. dump the minimal hello as hex
    let mut s = ClientHelloSpec::modern(host);
    s.grease = false;
    s.cert_compression = false;
    s.session_ticket = false;
    s.groups = vec![0x001D];
    s.ciphers = vec![0x1301];
    s.alpn = vec![];
    let hello = s.build();
    println!("minimal hex: {}", hello.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "));

    // 9. replay openssl's exact ClientHello bytes (fresh connection, valid random)
    let openssl_hs: Vec<u8> = vec![
        0x01, 0x00, 0x01, 0x30, 0x03, 0x03, 0x55, 0xfa, 0xae, 0x57, 0x17, 0x0a, 0xbe, 0xbd, 0x3d,
        0x59, 0x2e, 0x1e, 0xea, 0xac, 0x70, 0xd2, 0xc6, 0x7d, 0xa6, 0xa3, 0x1b, 0xd9, 0x59, 0x03,
        0x35, 0xf0, 0x8d, 0x90, 0x5a, 0x2f, 0x55, 0xb6, 0x20, 0x60, 0x0a, 0x4f, 0x3f, 0x51, 0xba,
        0x6a, 0x36, 0xb3, 0x34, 0x93, 0xfc, 0x1f, 0x90, 0x40, 0xcc, 0xf8, 0x16, 0x49, 0x7d, 0xe2,
        0x33, 0xe6, 0x1b, 0x26, 0x6d, 0x8a, 0x20, 0x02, 0xfc, 0x9a, 0xe5, 0x00, 0x3e, 0x13, 0x02,
        0x13, 0x03, 0x13, 0x01, 0xc0, 0x2c, 0xc0, 0x30, 0x00, 0x9f, 0xcc, 0xa9, 0xcc, 0xa8, 0xcc,
        0xaa, 0xc0, 0x2b, 0xc0, 0x2f, 0x00, 0x9e, 0xc0, 0x24, 0xc0, 0x28, 0x00, 0x6b, 0xc0, 0x23,
        0xc0, 0x27, 0x00, 0x67, 0xc0, 0x0a, 0xc0, 0x14, 0x00, 0x39, 0xc0, 0x09, 0xc0, 0x13, 0x00,
        0x33, 0x00, 0x9d, 0x00, 0x9c, 0x00, 0x3d, 0x00, 0x3c, 0x00, 0x35, 0x00, 0x2f, 0x00, 0xff,
        0x01, 0x00, 0x00, 0xa9, 0x00, 0x00, 0x00, 0x10, 0x00, 0x0e, 0x00, 0x00, 0x0b, 0x65, 0x78,
        0x61, 0x6d, 0x70, 0x6c, 0x65, 0x2e, 0x63, 0x6f, 0x6d, 0x00, 0x0b, 0x00, 0x04, 0x03, 0x00,
        0x01, 0x02, 0x00, 0x0a, 0x00, 0x16, 0x00, 0x14, 0x00, 0x1d, 0x00, 0x17, 0x00, 0x1e, 0x00,
        0x19, 0x00, 0x18, 0x01, 0x00, 0x01, 0x01, 0x01, 0x02, 0x01, 0x03, 0x01, 0x04, 0x00, 0x23,
        0x00, 0x00, 0x00, 0x16, 0x00, 0x00, 0x00, 0x17, 0x00, 0x00, 0x00, 0x0d, 0x00, 0x2a, 0x00,
        0x28, 0x04, 0x03, 0x05, 0x03, 0x06, 0x03, 0x08, 0x07, 0x08, 0x08, 0x08, 0x09, 0x08, 0x0a,
        0x08, 0x0b, 0x08, 0x04, 0x08, 0x05, 0x08, 0x06, 0x04, 0x01, 0x05, 0x01, 0x06, 0x01, 0x03,
        0x03, 0x03, 0x01, 0x03, 0x02, 0x04, 0x02, 0x05, 0x02, 0x06, 0x02, 0x00, 0x2b, 0x00, 0x05,
        0x04, 0x03, 0x04, 0x03, 0x03, 0x00, 0x2d, 0x00, 0x02, 0x01, 0x01, 0x00, 0x33, 0x00, 0x26,
        0x00, 0x24, 0x00, 0x1d, 0x00, 0x20, 0xd2, 0xfe, 0xba, 0x74, 0x9d, 0x3e, 0xf2, 0x0b, 0x52,
        0x5b, 0x6a, 0x8f, 0x72, 0xf5, 0x71, 0x2c, 0xf9, 0xee, 0xf9, 0xd4, 0x13, 0x55, 0x11, 0x4d,
        0xcf, 0x2c, 0x6b, 0xea, 0x81, 0x6d, 0x99, 0x5f,
    ];
    println!("openssl hs len: {}", openssl_hs.len());

    // 9a. openssl's hello, random replaced with 0x11 x32 (like ours).
    let mut a = openssl_hs.clone();
    for b in a[5..37].iter_mut() {
        *b = 0x11;
    }
    println!("openssl hs, random->0x11: {}", replay_raw(host, &a));

    // 9b. openssl's hello, key_share key zeros (last 32 bytes).
    let mut b = openssl_hs.clone();
    let nb = b.len();
    for x in &mut b[nb - 32..nb] {
        *x = 0x00;
    }
    println!("openssl hs, key->zeros:   {}", replay_raw(host, &b));

    // 10. hybrid entry length sweep via raw bytes: which total length does
    //     the server accept for group 0x6399?
    for len in [1152usize, 1184, 1216, 1158] {
        let hs = build_hybrid_raw(host, 0x6399, len);
        println!("hybrid raw total={} +32: {}", len, replay_raw(host, &hs));
    }
    // 10b. control: x25519 raw entry (known-good shape).
    {
        let hs = build_hybrid_raw(host, 0x001D, 32);
        println!("control x25519 raw:     {}", replay_raw(host, &hs));
        println!("control raw hex:  {}", hs.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "));
        let mut s = ClientHelloSpec::modern(host);
        s.grease = false;
        s.cert_compression = false;
        s.session_ticket = false;
        s.groups = vec![0x001D];
        s.ciphers = vec![0x1301];
        s.alpn = vec![];
        let spec_hello = s.build();
        println!("spec min hex:     {}", spec_hello.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "));
    }
}

/// Hand-builds a minimal TLS 1.3 ClientHello with one key_share group whose
/// entry payload is `len` bytes of 0x11 (plus a 32-byte x25519-style tail is
/// NOT added here; `len` is the full entry key length).
fn build_hybrid_raw(host: &str, group: u16, len: usize) -> Vec<u8> {
    let mut exts = Vec::new();
    // SNI
    let hn = host.as_bytes();
    let mut sni = Vec::new();
    // OpenSSL-compatible layout: list_len = 1 + 2 + name_len, single 0x00
    // type byte, then u16 hostname length + name.
    let list_len = 1 + 2 + hn.len();
    sni.extend_from_slice(&(list_len as u16).to_be_bytes());
    sni.push(0x00);
    sni.extend_from_slice(&(hn.len() as u16).to_be_bytes());
    sni.extend_from_slice(hn);
    exts.push((0x0000u16, sni));
    // supported_groups
    let mut sg = Vec::new();
    sg.extend_from_slice(&2u16.to_be_bytes());
    sg.extend_from_slice(&group.to_be_bytes());
    exts.push((0x000Au16, sg));
    // key_share
    let mut ks = Vec::new();
    ks.extend_from_slice(&group.to_be_bytes());
    ks.extend_from_slice(&(len as u16).to_be_bytes());
    ks.extend_from_slice(&vec![0x11u8; len]);
    let mut ksv = Vec::new();
    ksv.extend_from_slice(&(ks.len() as u16).to_be_bytes());
    ksv.extend_from_slice(&ks);
    exts.push((0x0033u16, ksv));
    // signature_algorithms
    let sa: Vec<u8> = vec![0x04, 0x03, 0x05, 0x03, 0x06, 0x03];
    let mut sav = Vec::new();
    // SignatureSchemeList: u16 byte-length of the entries themselves.
    sav.extend_from_slice(&(sa.len() as u16).to_be_bytes());
    sav.extend_from_slice(&sa);
    exts.push((0x000Du16, sav));
    // supported_versions
    let sv: Vec<u8> = vec![0x03, 0x04, 0x03, 0x03];
    let mut svv = Vec::new();
    svv.push(4u8);
    svv.extend_from_slice(&sv);
    exts.push((0x002Bu16, svv));

    let mut body = Vec::new();
    body.push(0x03u8);
    body.push(0x03);
    body.extend_from_slice(&vec![0x11u8; 32]); // random
    body.push(0x00); // session id
    body.extend_from_slice(&[0x00, 0x06, 0x13, 0x01, 0x13, 0x02, 0x13, 0x03]);
    body.extend_from_slice(&[0x01, 0x00]); // compression
    let ext_len: usize = exts.iter().map(|(_t, p)| 4 + p.len()).sum();
    body.extend_from_slice(&(ext_len as u16).to_be_bytes());
    for (t, p) in &exts {
        body.extend_from_slice(&t.to_be_bytes());
        body.extend_from_slice(&(p.len() as u16).to_be_bytes());
        body.extend_from_slice(p);
    }
    let mut hs = Vec::new();
    hs.push(0x01);
    hs.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    hs.extend_from_slice(&body);
    hs
}

/// Wraps a raw handshake in a record and replays it; returns the first record's head.
fn replay_raw(host: &str, hs: &[u8]) -> String {
    let mut rec = vec![0x16, 0x03, 0x01];
    let l = hs.len() as u16;
    rec.extend_from_slice(&l.to_be_bytes());
    rec.extend_from_slice(hs);
    replay_raw_bytes(host, &rec)
}

fn replay_raw_bytes(host: &str, rec: &[u8]) -> String {
    let addr = (host, 443).to_socket_addrs().unwrap().next().unwrap();
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    s.write_all(rec).unwrap();
    let mut buf = [0u8; 64];
    match s.read(&mut buf) {
        Ok(n) if n > 0 => {
            if buf[0] == 0x16 {
                "ServerHello!".to_string()
            } else {
                format!("lvl={} desc=0x{:02x}", buf[5], buf[6])
            }
        }
        _ => "eof".to_string(),
    }
}