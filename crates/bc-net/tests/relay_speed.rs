//! How fast bytes move through iroh's public relays with direct paths off. Needs the
//! internet. Measured 2026-12-06 from the Mac: ping 120 ms, 8 KB echo 260 ms, bulk about
//! 0.1 MB/s, the public relays' own rate limit, which no client setting changes.
//! Run by hand: `cargo test -p bc-net --test relay_speed -- --ignored --nocapture`.

use std::time::{Duration, Instant};

use bc_net::{bind, NetConfig, JOB_ALPN};
use iroh::SecretKey;

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn relay_speed() -> anyhow::Result<()> {
    let config = NetConfig { relays: None, relay_only: true, insecure_relay_tls: false };
    let a = bind(SecretKey::generate(), config.clone()).await?;
    let b = bind(SecretKey::generate(), config).await?;
    tokio::time::timeout(Duration::from_secs(15), async { tokio::join!(a.online(), b.online()) }).await?;
    let addr = a.addr();
    // Echo server: every message comes back; a 0-length header marks a one-way bulk run.
    tokio::spawn(async move {
        let conn = a.accept().await.unwrap().await.unwrap();
        let (mut send, mut recv) = conn.accept_bi().await.unwrap();
        loop {
            let mut len = [0u8; 4];
            if recv.read_exact(&mut len).await.is_err() {
                break;
            }
            let n = u32::from_le_bytes(len) as usize;
            let mut buf = vec![0u8; n];
            recv.read_exact(&mut buf).await.unwrap();
            if buf.first() == Some(&1) {
                send.write_all(&[1]).await.unwrap(); // bulk ack only
            } else {
                send.write_all(&len).await.unwrap();
                send.write_all(&buf).await.unwrap();
            }
        }
    });
    let conn = b.connect(addr, JOB_ALPN).await?;
    let (mut send, mut recv) = conn.open_bi().await?;
    let mut echo = async |size: usize| -> anyhow::Result<f64> {
        let mut msg = (size as u32).to_le_bytes().to_vec();
        msg.extend(vec![0u8; size]);
        let t = Instant::now();
        send.write_all(&msg).await?;
        let mut back = vec![0u8; 4 + size];
        recv.read_exact(&mut back).await?;
        Ok(t.elapsed().as_secs_f64() * 1000.0)
    };
    echo(16).await?;
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let mut small = vec![];
    for _ in 0..15 {
        small.push(echo(16).await?);
    }
    let mut token = vec![];
    for _ in 0..15 {
        token.push(echo(8 << 10).await?);
    }
    let prefill = echo(64 << 10).await?;
    let bulk = 1usize << 20;
    let mut msg = (bulk as u32).to_le_bytes().to_vec();
    msg.extend(vec![1u8; bulk]);
    let t = Instant::now();
    send.write_all(&msg).await?;
    let mut ack = [0u8; 1];
    recv.read_exact(&mut ack).await?;
    let secs = t.elapsed().as_secs_f64();
    println!(
        "relay={} | ping {:.0} ms | 8KB echo {:.0} ms | 64KB echo {:.0} ms | bulk {:.1} MB/s",
        bc_net::via_relay(&conn),
        median(small),
        median(token),
        prefill,
        bulk as f64 / secs / 1e6
    );
    Ok(())
}
