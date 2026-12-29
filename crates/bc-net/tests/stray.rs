//! Packets that never were a connection are told from connections that fail.

use std::net::UdpSocket;
use std::time::Duration;

use bc_net::{bind, is_stray, NetConfig, JOB_ALPN};
use iroh::endpoint::Incoming;
use iroh::{Endpoint, EndpointAddr, SecretKey};

async fn next_incoming(endpoint: &Endpoint) -> Incoming {
    tokio::time::timeout(Duration::from_secs(10), endpoint.accept()).await.expect("something arrives").unwrap()
}

fn local_port(endpoint: &Endpoint) -> u16 {
    endpoint.bound_sockets().iter().find(|a| a.is_ipv4()).expect("an IPv4 socket").port()
}

#[tokio::test]
async fn a_late_answer_is_a_stray() {
    let endpoint = bind(SecretKey::generate(), NetConfig::default()).await.unwrap();
    // The shape of a QUIC v1 Initial, as a relay's late answer has, with contents no key
    // opens. A quarter pass the header checks before that, so a few are sent.
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    for i in 0..64u8 {
        let mut packet = vec![0xc3, 0, 0, 0, 1, 8];
        packet.extend([i, 1, 2, 3, 4, 5, 6, 7]); // the connection it claims to be for
        packet.extend([0, 0, 0x44, 0x9e]); // no source, no token, 1182 bytes follow
        packet.resize(1200, i.wrapping_mul(37));
        socket.send_to(&packet, ("127.0.0.1", local_port(&endpoint))).unwrap();
    }
    let e = next_incoming(&endpoint).await.accept().expect_err("it is no connection");
    assert!(is_stray(&e), "{e:?}");
}

#[tokio::test]
async fn a_device_that_fails_to_connect_is_not() {
    let endpoint = bind(SecretKey::generate(), NetConfig::default()).await.unwrap();
    let client = bind(SecretKey::generate(), NetConfig::default()).await.unwrap();
    let addr = EndpointAddr::new(endpoint.id()).with_ip_addr(([127, 0, 0, 1], local_port(&endpoint)).into());
    // A protocol this version does not speak.
    let other = [JOB_ALPN, b"0"].concat();
    let refused = async {
        match next_incoming(&endpoint).await.accept() {
            Err(e) => assert!(!is_stray(&e), "{e:?}"),
            Ok(accepting) => assert!(accepting.await.is_err()),
        }
    };
    let ((), connected) = tokio::join!(refused, client.connect(addr, &other));
    assert!(connected.is_err());
}
