//! Non-HTTP categories end to end: each protocol transport (AJP, FastCGI, DNS, raw
//! TLS) runs through the real `run_job` path — probes, oracles, CAS recording —
//! against a hand-built fixture responder. The fixtures speak the protocols the
//! transports decode, so a confirmation here means the whole chain (transport →
//! oracle → finding) works against a live socket, not a replay.

use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use bc_harbor::cas::Cas;
use bc_harbor::categories;
use bc_harbor::exec::{self, Exec};
use bc_harbor::job::{AssetRef, Budget, Job};
use bc_harbor::transport::ajp_probe::AjpProbe;
use bc_harbor::transport::dns_probe::DnsProbe;
use bc_harbor::transport::fcgi_probe::FcgiProbe;
use bc_harbor::transport::tls::{ClientHelloSpec, TlsProbe};
use bc_harbor::transport::Transport;

/// The scratch evidence store, as in the selftest.
fn scratch() -> (tempfile::TempDir, Exec) {
    let dir = tempfile::tempdir().expect("tempdir");
    let cas = Arc::new(Cas::open(dir.path()).expect("cas"));
    let exec = Exec { cas, cassettes_dir: dir.path().join("cassettes"), profile: "chrome".to_string(), redact: true };
    (dir, exec)
}

/// Runs one category's probes against a live transport on `port`.
async fn run(slug: &str, port: u16, transport: &dyn Transport, exec: &Exec) -> exec::JobRun {
    let cat = categories::by_slug(slug).expect("registered category");
    let probes = cat.probes().expect("payload data");
    let job = Job::plan(
        cat.kind(),
        slug,
        &AssetRef::new("http", "127.0.0.1", port),
        ciborium::Value::Null,
        vec![],
        Budget::default(),
        cat.blast(),
        (2020, 2026),
        None,
    );
    exec::run_job(transport, &job, &probes, exec).await.expect("run")
}

// ---------------------------------------------------------------------------
// AJP fixture: one FORWARD_REQUEST answered with SEND_HEADERS / SEND_BODY / END_RESPONSE.
// ---------------------------------------------------------------------------

fn ajp_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn ajp_packet(r#type: u8, payload: &[u8]) -> Vec<u8> {
    let len = payload.len() + 3;
    let mut out = vec![0x12, 0x34, (len >> 8) as u8, len as u8, r#type];
    out.extend_from_slice(payload);
    out
}

async fn serve_ajp() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            tokio::spawn(async move {
                let mut head = [0u8; 5];
                if sock.read_exact(&mut head).await.is_err() {
                    return;
                }
                let len = u16::from_be_bytes([head[2], head[3]]) as usize;
                let mut payload = vec![0u8; len.saturating_sub(3)];
                if sock.read_exact(&mut payload).await.is_err() {
                    return;
                }
                let mut sh = Vec::new();
                sh.extend_from_slice(&((0xA0u32 << 24) | 200).to_be_bytes());
                ajp_str(&mut sh, "Seeded");
                sh.extend_from_slice(&1u16.to_be_bytes());
                // The name must exceed 0x1F on its first byte (the length) so it is
                // read as a string, not a one-byte header code.
                ajp_str(&mut sh, "x-harbor-seeded-ajp-category-header");
                ajp_str(&mut sh, "seeded-ajp");
                let body_text = b"seeded-ajp-body";
                let mut body = Vec::new();
                body.extend_from_slice(&(body_text.len() as u16).to_be_bytes());
                body.extend_from_slice(body_text);
                let mut out = Vec::new();
                out.extend_from_slice(&ajp_packet(3, &sh));
                out.extend_from_slice(&ajp_packet(4, &body));
                out.extend_from_slice(&ajp_packet(5, &[]));
                sock.write_all(&out).await.ok();
                sock.shutdown().await.ok();
            });
        }
    });
    port
}

// ---------------------------------------------------------------------------
// FastCGI fixture: BEGIN_REQUEST + PARAMS in, STDOUT pairs + END_REQUEST out.
// ---------------------------------------------------------------------------

fn fcgi_nv(out: &mut Vec<u8>, name: &str, value: &str) {
    out.push(name.len() as u8);
    out.extend_from_slice(name.as_bytes());
    out.push(value.len() as u8);
    out.extend_from_slice(value.as_bytes());
}

fn fcgi_record(r#type: u8, request_id: u16, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + content.len());
    out.push(1); // version
    out.push(r#type);
    out.extend_from_slice(&request_id.to_be_bytes());
    out.extend_from_slice(&(((content.len()) as u16).to_be_bytes()));
    out.push(0); // padding
    out.push(0); // reserved
    out.extend_from_slice(content);
    out
}

async fn serve_fcgi() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            tokio::spawn(async move {
                let mut head = [0u8; 8];
                if sock.read_exact(&mut head).await.is_err() {
                    return;
                }
                let request_id = u16::from_be_bytes([head[2], head[3]]);
                let clen = ((head[4] as usize) << 8) | head[5] as usize;
                let mut body = vec![0u8; clen];
                if sock.read_exact(&mut body).await.is_err() {
                    return;
                }
                let _ = sock.read_exact(&mut vec![0u8; head[6] as usize]).await;
                // PARAMS records until the empty terminator.
                loop {
                    let mut head = [0u8; 8];
                    if sock.read_exact(&mut head).await.is_err() {
                        break;
                    }
                    let clen = ((head[4] as usize) << 8) | head[5] as usize;
                    let mut body = vec![0u8; clen];
                    if sock.read_exact(&mut body).await.is_err() {
                        break;
                    }
                    let _ = sock.read_exact(&mut vec![0u8; head[6] as usize]).await;
                    if clen == 0 {
                        break;
                    }
                }
                let mut nv = Vec::new();
                fcgi_nv(&mut nv, "Status", "200");
                fcgi_nv(&mut nv, "seeded", "seeded-fcgi-ok");
                let mut out = fcgi_record(1, request_id, &nv); // STDOUT
                out.extend_from_slice(&fcgi_record(3, request_id, &[0, 0, 0, 0, 0])); // END_REQUEST
                sock.write_all(&out).await.ok();
                sock.shutdown().await.ok();
            });
        }
    });
    port
}

// ---------------------------------------------------------------------------
// DNS fixture: any query answered with an A record and a TXT record carrying the needle.
// ---------------------------------------------------------------------------

async fn serve_dns() -> u16 {
    let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = sock.local_addr().unwrap().port();
    tokio::spawn(async move {
        let mut buf = [0u8; 1500];
        loop {
            let Ok((n, peer)) = sock.recv_from(&mut buf).await else { break };
            let q = &buf[..n];
            if q.len() < 12 {
                continue;
            }
            // End of the question name.
            let mut at = 12usize;
            loop {
                let len = *q.get(at).unwrap_or(&0) as usize;
                if len == 0 {
                    at += 1;
                    break;
                }
                if len & 0xC0 != 0 {
                    at += 2;
                    break;
                }
                at += 1 + len;
            }
            let mut out = Vec::new();
            out.extend_from_slice(&q[0..2]); // id
            out.push(q[2] | 0x80); // QR
            out.push(0x80); // recursion available
            out.extend_from_slice(&q[4..6]); // qdcount
            out.extend_from_slice(&[0x00, 0x02, 0x00, 0x00, 0x00, 0x00]); // an, ns, ar
            out.extend_from_slice(&q[12..at]); // question name
            out.extend_from_slice(&q[at..at + 4]); // qtype + qclass
            // A 127.0.0.1
            out.extend_from_slice(&[0xC0, 0x0C, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3C, 0x00, 0x04, 127, 0, 0, 1]);
            // TXT "seeded-rebind": rdlength 15 = the 0x0E length byte plus 14 text bytes.
            out.extend_from_slice(&[0xC0, 0x0C, 0x00, 0x10, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3C, 0x00, 0x0F, 0x0E]);
            out.extend_from_slice(b"seeded-rebind");
            sock.send_to(&out, peer).await.ok();
        }
    });
    port
}

// ---------------------------------------------------------------------------
// TLS fixture: one ClientHello answered with a ServerHello selecting a legacy suite
// and carrying a printable extension (the seeded needle).
// ---------------------------------------------------------------------------

async fn serve_tls() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            tokio::spawn(async move {
                let mut head = [0u8; 5];
                if sock.read_exact(&mut head).await.is_err() {
                    return;
                }
                let len = u16::from_be_bytes([head[3], head[4]]) as usize;
                let mut rest = vec![0u8; len];
                if sock.read_exact(&mut rest).await.is_err() {
                    return;
                }
                let mut exts = Vec::new();
                exts.extend_from_slice(&0xFF01u16.to_be_bytes());
                exts.extend_from_slice(&15u16.to_be_bytes());
                exts.extend_from_slice(b"seeded-tls-weak");
                exts.extend_from_slice(&0x0010u16.to_be_bytes()); // ALPN
                exts.extend_from_slice(&5u16.to_be_bytes());
                exts.extend_from_slice(&[0x00, 0x03, 0x02, b'h', b'2']);
                let mut body = Vec::new();
                body.extend_from_slice(&0x0303u16.to_be_bytes());
                body.extend_from_slice(&[0x22u8; 32]);
                body.push(0x00); // sid
                body.extend_from_slice(&0x000Au16.to_be_bytes()); // 3DES: legacy
                body.push(0x00); // compression
                body.extend_from_slice(&((exts.len() + 2) as u16).to_be_bytes());
                body.extend_from_slice(&exts);
                let mut record = Vec::new();
                record.push(0x16);
                record.extend_from_slice(&0x0303u16.to_be_bytes());
                record.extend_from_slice(&((body.len() + 4) as u16).to_be_bytes());
                record.push(0x02);
                record.extend_from_slice(&(((body.len()) as u32).to_be_bytes())[1..]);
                record.extend_from_slice(&body);
                sock.write_all(&record).await.ok();
                sock.shutdown().await.ok();
            });
        }
    });
    port
}

// ---------------------------------------------------------------------------
// The category runs.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn ajp_category_confirms() {
    let port = serve_ajp().await;
    let (_dir, exec) = scratch();
    let run = run("ajp_probe", port, &AjpProbe, &exec).await;
    assert!(!run.confirmations.is_empty(), "ajp_probe should confirm against the fixture");
}

#[tokio::test]
async fn fcgi_category_confirms() {
    let port = serve_fcgi().await;
    let (_dir, exec) = scratch();
    let run = run("fcgi_probe", port, &FcgiProbe, &exec).await;
    assert!(!run.confirmations.is_empty(), "fcgi_probe should confirm against the fixture");
}

#[tokio::test]
async fn dns_rebind_category_confirms() {
    let port = serve_dns().await;
    let (_dir, exec) = scratch();
    let run = run("dns_rebind", port, &DnsProbe, &exec).await;
    assert!(!run.confirmations.is_empty(), "dns_rebind should confirm against the fixture");
}

#[tokio::test]
async fn tls_config_category_confirms() {
    let port = serve_tls().await;
    let (_dir, exec) = scratch();
    let probe = TlsProbe::new(ClientHelloSpec::modern("probe.example"));
    let run = run("tls_config", port, &probe, &exec).await;
    assert!(!run.confirmations.is_empty(), "tls_config should confirm against the fixture");
}