//! Encrypted device-to-device connections.
//!
//! Each device is an iroh endpoint whose public key is its identity. Connections try a
//! direct path and fall back to a relay, which forwards traffic it cannot read.
//! Messages are `bc-proto` frames sent over QUIC streams.

use anyhow::{Context, Result};
use bc_proto::wire;
use iroh::endpoint::{presets, Connection, ConnectionError, QuicTransportConfig, RecvStream, SendStream, TransportErrorCode};
use iroh::{Endpoint, RelayMode, SecretKey};
use serde::{de::DeserializeOwned, Serialize};

pub use iroh::{EndpointAddr, EndpointId, RelayMap};

pub mod cloud;
pub mod lan;
pub use cloud::{cloud_proxy, serve_cloud, CLOUD_ALPN};

/// A relay map with one relay, such as one deployed next to a hosted cloud. Devices that
/// use it keep their connection metadata off iroh's public relays.
pub fn relay_map(url: &str) -> Result<RelayMap> {
    let url: iroh::RelayUrl = url.parse().with_context(|| format!("relay address {url:?}"))?;
    Ok(RelayMap::from(url))
}

/// ALPN for invite requests from devices on other accounts ([`bc_proto::guest`]). Kept
/// apart from the job protocol so adding it changed nothing for existing devices.
pub const GUEST_ALPN: &[u8] = b"borrowed-compute/guest/1";

/// ALPN for several devices working as one (`bc-mesh`): link probes and pipeline stages.
/// Kept apart from the job protocol so it versions on its own.
pub const MESH_ALPN: &[u8] = b"borrowed-compute/mesh/3";

/// ALPN for the job protocol. The version suffix tracks [`wire::PROTOCOL_VERSION`].
pub const JOB_ALPN: &[u8] = b"borrowed-compute/job/2";

#[derive(Debug, Clone, Default)]
pub struct NetConfig {
    /// Our own relays. `None` uses iroh's public relays, which is for development only.
    pub relays: Option<RelayMap>,
    /// Disables direct paths so every byte goes through the relay. Used to test the
    /// worst case, as in a strict corporate network.
    pub relay_only: bool,
    /// Accepts self-signed relay certificates. Only exists with the `test-utils` feature,
    /// so release builds always verify relay certificates.
    #[cfg(feature = "test-utils")]
    pub insecure_relay_tls: bool,
}

/// Binds an endpoint with this device's key, ready to dial and accept job connections,
/// connections to the Mac's cloud, invite requests and mesh connections.
///
/// A process has one endpoint per key: two with one key push each other off the relay,
/// and then nothing that needs the relay reaches this device or leaves it. So a second
/// call with a key returns the first call's endpoint (also one still being bound, and the
/// agent's, see [`share_endpoint`]) and ignores `config`, so `relay_only` does not apply.
pub async fn bind(secret: SecretKey, config: NetConfig) -> Result<Endpoint> {
    // Held while binding: whoever asks for the same key meanwhile waits for this endpoint.
    let mut held = HELD.lock().await;
    held.retain(|(e, _)| !e.is_closed());
    if let Some((endpoint, users)) = held.iter_mut().find(|(e, _)| e.id() == secret.public()) {
        *users += 1;
        return Ok(endpoint.clone());
    }
    let endpoint = bind_with(secret, config, vec![JOB_ALPN.to_vec(), CLOUD_ALPN.to_vec(), GUEST_ALPN.to_vec(), MESH_ALPN.to_vec()]).await?;
    held.push((endpoint.clone(), 1));
    Ok(endpoint)
}

/// Every open endpoint [`bind`] made, with how many callers hold it.
static HELD: tokio::sync::Mutex<Vec<(Endpoint, usize)>> = tokio::sync::Mutex::const_new(Vec::new());

/// The endpoint the agent in this process listens on, which is never closed by
/// [`release`]: the agent owns it.
static SHARED: std::sync::Mutex<Option<Endpoint>> = std::sync::Mutex::new(None);

/// Marks the agent's endpoint, so [`release`] leaves it open.
pub fn share_endpoint(endpoint: &Endpoint) {
    *SHARED.lock().unwrap() = Some(endpoint.clone());
}

/// Gives back an endpoint from [`bind`]. It closes once its last holder has released it,
/// except the agent's, which stays open.
pub async fn release(endpoint: Endpoint) {
    if SHARED.lock().unwrap().as_ref().is_some_and(|s| s.id() == endpoint.id()) {
        return;
    }
    // Held while closing, so a new endpoint for this key never overlaps the old one.
    let mut held = HELD.lock().await;
    if let Some(i) = held.iter().position(|(e, _)| e.id() == endpoint.id()) {
        held[i].1 -= 1;
        if held[i].1 > 0 {
            return;
        }
        held.remove(i);
    }
    endpoint.close().await;
}

/// Binds an endpoint that accepts only the given protocols.
pub(crate) async fn bind_with(secret: SecretKey, config: NetConfig, alpns: Vec<Vec<u8>>) -> Result<Endpoint> {
    // QUIC normally probes for bigger packets once a path works. Through stacked tunnels
    // (two VPNs, say) a probe can succeed and later packets of that size
    // vanish, which stalls an upload until the connection times out. Staying at QUIC's
    // 1200-byte minimum fits every tunnel and costs little throughput.
    let transport = QuicTransportConfig::builder()
        .initial_mtu(1200)
        .mtu_discovery_config(None)
        .build();
    let mut builder = Endpoint::builder(presets::N0)
        .secret_key(secret)
        .alpns(alpns)
        .transport_config(transport);
    if let Some(relays) = config.relays {
        builder = builder.relay_mode(RelayMode::Custom(relays));
    }
    if config.relay_only {
        builder = builder.clear_ip_transports();
    }
    #[cfg(feature = "test-utils")]
    if config.insecure_relay_tls {
        builder = builder.ca_tls_config(iroh_relay::tls::CaTlsConfig::insecure_skip_verify());
    }
    builder.bind().await.context("binding endpoint")
}

pub use bc_secrets::use_keychain;

/// Loads this device's secret key, or creates one on first run. With the keychain on
/// (see [`use_keychain`]) the key lives there; `path` names its entry and is where an
/// older key file is migrated from.
pub fn load_or_create_key(path: &std::path::Path) -> Result<SecretKey> {
    if let Some(bytes) = bc_secrets::read(path)? {
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("{} is not a 32-byte key", path.display()))?;
        return Ok(SecretKey::from_bytes(&bytes));
    }
    let key = SecretKey::generate();
    bc_secrets::write(path, &key.to_bytes())?;
    Ok(key)
}

/// Directory for this device's key and settings: `BC_HOME`, or the OS config directory.
pub fn home_dir() -> Result<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("BC_HOME") {
        return Ok(dir.into());
    }
    dirs::config_dir()
        .map(|d| d.join("BorrowedCompute"))
        .context("no config directory; set BC_HOME")
}

/// `addr` with its IP addresses removed, so a connection starts on the relay. Unlike
/// [`NetConfig::relay_only`], the endpoint keeps its direct paths, so iroh still moves the
/// connection to a direct path once one is confirmed to work.
pub fn relay_addr(addr: &EndpointAddr) -> EndpointAddr {
    EndpointAddr { id: addr.id, addrs: addr.addrs.iter().filter(|a| a.is_relay()).cloned().collect() }
}

/// True for an error from accepting a packet that never was a connection: one whose
/// contents do not decrypt with the key its own header gives. They arrive all the time.
/// iroh times its relays every half minute and drops the slower tests once it knows
/// enough; a late answer to one then looks like a stranger's first packet.
pub fn is_stray(e: &ConnectionError) -> bool {
    matches!(e, ConnectionError::TransportError(t) if t.code == TransportErrorCode::PROTOCOL_VIOLATION && t.reason == "authentication failed")
}

/// True if the connection currently uses a relay rather than a direct path.
pub fn via_relay(conn: &Connection) -> bool {
    let paths = conn.paths();
    let mut any = false;
    for path in paths.iter() {
        if path.is_ip() {
            return false;
        }
        any |= path.is_relay();
    }
    any
}

pub async fn send_msg<T: Serialize>(send: &mut SendStream, msg: &T) -> Result<()> {
    let frame = wire::encode(msg)?;
    send.write_all(&frame).await.context("writing frame")?;
    Ok(())
}

pub async fn recv_msg<T: DeserializeOwned>(recv: &mut RecvStream) -> Result<T> {
    recv_msg_max(recv, wire::MAX_FRAME).await
}

/// Like [`recv_msg`], but refuses frames over `max` bytes before allocating for them.
/// Used before a device is known, so a stranger cannot make the Mac allocate
/// [`wire::MAX_FRAME`] per connection.
pub async fn recv_msg_max<T: DeserializeOwned>(recv: &mut RecvStream, max: usize) -> Result<T> {
    let mut prefix = [0u8; 4];
    recv.read_exact(&mut prefix)
        .await
        .context("reading frame length")?;
    let len = wire::frame_len(prefix)?;
    if len > max {
        anyhow::bail!("frame of {len} bytes is over the {max} byte limit");
    }
    let mut body = vec![0u8; len];
    recv.read_exact(&mut body)
        .await
        .context("reading frame body")?;
    Ok(wire::decode_body(&body)?)
}
