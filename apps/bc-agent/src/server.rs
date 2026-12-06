//! Handles one connection from a client: handshake, upload, run, stream back.

use anyhow::{bail, Context, Result};
use bc_net::{recv_msg, recv_msg_max, send_msg};
use bc_proto::wire::{AgentMsg, ClientMsg, MAX_ARCHIVE_BYTES, PROTOCOL_VERSION};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iroh::EndpointId;
use tokio::io::AsyncWriteExt;
use tokio::sync::{broadcast, mpsc};

use crate::events::{AgentEvent, EventSender, JobEnd};
use crate::paired::PairedDevices;
use crate::runner::{run_job, RunnerConfig};
use crate::services::{Attached, Services, StopError};

/// Runs (not services) one device may have going at once.
pub const MAX_JOBS_PER_DEVICE: usize = 4;
/// Services one device may keep running at once; each also keeps the Mac awake.
pub const MAX_SERVICES_PER_DEVICE: usize = 8;
/// Upload bytes on disk at once across all devices, before they are unpacked.
pub const MAX_UPLOAD_BYTES: u64 = 2 * MAX_ARCHIVE_BYTES;

/// What paired devices are using now, so one device cannot exhaust the Mac.
#[derive(Debug, Clone, Default)]
pub struct Limits(Arc<Mutex<LimitsInner>>);

#[derive(Debug, Default)]
struct LimitsInner {
    jobs: HashMap<EndpointId, usize>,
    upload_bytes: u64,
}

/// A job's share of [`Limits`], given back when dropped.
pub struct Slot {
    limits: Limits,
    peer: EndpointId,
    counts_as_job: bool,
    upload_bytes: u64,
}

impl Limits {
    fn claim(&self, peer: EndpointId, upload_bytes: u64, service: bool, services: &Services) -> Result<Slot, String> {
        if service && services.list(Some(peer)).len() >= MAX_SERVICES_PER_DEVICE {
            return Err(format!(
                "this device already keeps {MAX_SERVICES_PER_DEVICE} services running on the Mac; stop one first"
            ));
        }
        let mut inner = self.0.lock().unwrap();
        let jobs = inner.jobs.get(&peer).copied().unwrap_or(0);
        if !service && jobs >= MAX_JOBS_PER_DEVICE {
            return Err(format!("this device already has {MAX_JOBS_PER_DEVICE} runs going on the Mac; wait for one to finish"));
        }
        if inner.upload_bytes + upload_bytes > MAX_UPLOAD_BYTES {
            return Err("the Mac is receiving too many large projects at once; try again in a moment".into());
        }
        inner.upload_bytes += upload_bytes;
        if !service {
            *inner.jobs.entry(peer).or_default() += 1;
        }
        Ok(Slot { limits: self.clone(), peer, counts_as_job: !service, upload_bytes })
    }
}

impl Slot {
    /// The upload is unpacked or handed on, so its bytes no longer count.
    fn uploaded(&mut self) {
        let mut inner = self.limits.0.lock().unwrap();
        inner.upload_bytes -= std::mem::take(&mut self.upload_bytes);
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.uploaded();
        if self.counts_as_job {
            let mut inner = self.limits.0.lock().unwrap();
            if let Some(n) = inner.jobs.get_mut(&self.peer) {
                *n -= 1;
                if *n == 0 {
                    inner.jobs.remove(&self.peer);
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub runner: RunnerConfig,
    pub paired: PairedDevices,
    /// Job activity for a UI. `None` when nobody is watching.
    pub events: Option<EventSender>,
    pub services: Services,
    /// The built-in cloud's port on localhost, shared over [`bc_net::CLOUD_ALPN`] with any
    /// device (sign-in and pairing come before a device is paired). `None` shares nothing.
    pub cloud_port: Option<u16>,
    pub limits: Limits,
    /// Cloud connections served at once; any device may open them.
    pub cloud_slots: std::sync::Arc<tokio::sync::Semaphore>,
    /// Job and guest connections still before the paired or invite check.
    pub handshake_slots: std::sync::Arc<tokio::sync::Semaphore>,
    pub rejections: Rejections,
    /// Devices on other accounts the owner approved, allowed while sharing is on.
    pub guests: crate::guests::Guests,
}

/// How often one unpaired device's attempts are reported. Anyone who knows this Mac's
/// code can connect, so reporting every attempt would let them flood the job list and
/// the log files.
const REJECTION_QUIET: Duration = Duration::from_secs(10 * 60);
/// Devices remembered at once; past this, new unpaired devices are refused unreported.
const MAX_REJECTED_DEVICES: usize = 1000;

/// When each unpaired device was last reported.
#[derive(Debug, Clone, Default)]
pub struct Rejections(Arc<Mutex<HashMap<EndpointId, Instant>>>);

impl Rejections {
    /// True for a device's first attempt, and again once it has been quiet for a while.
    fn should_report(&self, peer: EndpointId) -> bool {
        let mut seen = self.0.lock().unwrap();
        let now = Instant::now();
        if seen.get(&peer).is_some_and(|t| now.duration_since(*t) < REJECTION_QUIET) {
            return false;
        }
        if seen.len() >= MAX_REJECTED_DEVICES {
            seen.retain(|_, t| now.duration_since(*t) < REJECTION_QUIET);
            if seen.len() >= MAX_REJECTED_DEVICES {
                return false;
            }
        }
        seen.insert(peer, now);
        true
    }
}

/// Cloud connections served at once, and requests in flight on each.
pub const MAX_CLOUD_CONNECTIONS: usize = 32;
pub const MAX_CLOUD_STREAMS: u32 = 16;
/// Connections from devices not yet checked, handled at once. Anyone who knows this
/// Mac's code can open them, so they are few, small and short.
pub const MAX_HANDSHAKES: usize = 64;
pub const HANDSHAKE_FRAME: usize = 1 << 20;
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

impl AgentConfig {
    pub fn new(runner: RunnerConfig, paired: PairedDevices) -> Self {
        AgentConfig {
            runner,
            paired,
            events: None,
            services: Services::default(),
            cloud_port: None,
            limits: Limits::default(),
            cloud_slots: std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CLOUD_CONNECTIONS)),
            handshake_slots: std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_HANDSHAKES)),
            rejections: Rejections::default(),
            guests: crate::guests::Guests::default(),
        }
    }

    fn emit(&self, event: AgentEvent) {
        if let Some(tx) = &self.events {
            let _ = tx.send(event);
        }
    }
}

/// Takes a handshake slot, or turns the connection away when all are in use.
fn handshake_slot(config: &AgentConfig, conn: &Connection) -> Option<tokio::sync::OwnedSemaphorePermit> {
    let slot = config.handshake_slots.clone().try_acquire_owned().ok();
    if slot.is_none() {
        conn.close(1u32.into(), b"busy");
    }
    slot
}

pub async fn serve_connection(config: &AgentConfig, conn: Connection) -> Result<()> {
    let result = serve_job(config, conn.clone()).await;
    // Dropping the connection would leave the device with a bare "closed by peer: 0".
    if let Err(e) = &result {
        conn.close(3u32.into(), format!("{e:#}").as_bytes());
    }
    result
}

async fn serve_job(config: &AgentConfig, conn: Connection) -> Result<()> {
    let peer = conn.remote_id();
    let Some(slot) = handshake_slot(config, &conn) else {
        return Ok(());
    };
    let handshake = async {
        let (mut send, mut recv) = conn.accept_bi().await?;
        match recv_msg_max::<ClientMsg>(&mut recv, HANDSHAKE_FRAME).await? {
            ClientMsg::Hello { protocol } if protocol == PROTOCOL_VERSION => {}
            ClientMsg::Hello { protocol } => {
                let reason = format!("protocol {protocol} not supported, agent speaks {PROTOCOL_VERSION}");
                send_msg(&mut send, &AgentMsg::Rejected { reason: reason.clone() }).await?;
                bail!(reason);
            }
            other => bail!("expected Hello, got {other:?}"),
        }
        send_msg(&mut send, &AgentMsg::Hello { protocol: PROTOCOL_VERSION, zstd: true }).await?;
        let first = recv_msg_max::<ClientMsg>(&mut recv, HANDSHAKE_FRAME).await?;
        Ok((send, recv, first))
    };
    let (mut send, mut recv, first) = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake)
        .await
        .context("handshake timed out")??;
    // Checked after the handshake so an unpaired device gets a clear message.
    if !config.paired.contains(&peer) && !config.guests.allows(&peer) {
        let reason = format!("device {peer} is not paired with this Mac");
        // The device always gets the answer; the Mac's job list and logs hear of it once
        // in a while. Not an error, so the agent log stays quiet too.
        if config.rejections.should_report(peer) {
            config.emit(AgentEvent::JobRejected { client: peer.to_string(), reason: reason.clone() });
        }
        send_msg(&mut send, &AgentMsg::Rejected { reason }).await?;
        send.finish()?;
        // Give the answer time to arrive, but never hold a handshake slot for long.
        let _ = tokio::time::timeout(Duration::from_secs(10), conn.closed()).await;
        return Ok(());
    }
    drop(slot);
    let req = match first {
        ClientMsg::Submit(req) => req,
        ClientMsg::Attach { job_id } => {
            return match config.services.attach(&job_id, peer) {
                Ok(attached) => {
                    send_msg(&mut send, &AgentMsg::Accepted { job_id: job_id.clone() }).await?;
                    stream_service(config, &conn, send, recv, &job_id, attached).await
                }
                Err(e) => reply_and_close(&conn, send, AgentMsg::Rejected { reason: service_error(&job_id, e) }).await,
            };
        }
        ClientMsg::Stop { job_id } => {
            let reply = match config.services.stop(&job_id, Some(peer)) {
                Ok(()) => AgentMsg::Accepted { job_id },
                Err(e) => AgentMsg::Rejected { reason: service_error(&job_id, e) },
            };
            return reply_and_close(&conn, send, reply).await;
        }
        ClientMsg::ListServices => {
            let list = config.services.list_with_ports(Some(peer)).await;
            return reply_and_close(&conn, send, AgentMsg::Services(list)).await;
        }
        ClientMsg::Forward { job_id } => {
            return match config.services.attach(&job_id, peer) {
                Ok(attached) => {
                    send_msg(&mut send, &AgentMsg::Accepted { job_id: job_id.clone() }).await?;
                    forward(config, &conn, attached, &job_id).await;
                    Ok(())
                }
                Err(e) => reply_and_close(&conn, send, AgentMsg::Rejected { reason: service_error(&job_id, e) }).await,
            };
        }
        other => bail!("expected Submit, Attach, Stop or ListServices, got {other:?}"),
    };
    if req.archive_bytes > MAX_ARCHIVE_BYTES {
        let reason = format!(
            "the project is {:.1} GB and the limit is {} GB",
            req.archive_bytes as f64 / (1u64 << 30) as f64,
            MAX_ARCHIVE_BYTES >> 30
        );
        config.emit(AgentEvent::JobRejected { client: peer.to_string(), reason: reason.clone() });
        return reply_and_close(&conn, send, AgentMsg::Rejected { reason }).await;
    }
    let mut slot = match config.limits.claim(peer, req.archive_bytes, req.service, &config.services) {
        Ok(slot) => slot,
        Err(reason) => return reply_and_close(&conn, send, AgentMsg::Rejected { reason }).await,
    };
    send_msg(&mut send, &AgentMsg::Accepted { job_id: req.job_id.clone() }).await?;

    // An unnamed temporary file: the system deletes it once the job is unpacked or ends.
    tokio::fs::create_dir_all(&config.runner.work_root).await?;
    let file = tempfile::tempfile_in(&config.runner.work_root).context("storing the upload")?;
    let mut file = tokio::io::BufWriter::new(tokio::fs::File::from_std(file));
    let mut received = 0u64;
    loop {
        match recv_msg::<ClientMsg>(&mut recv).await? {
            ClientMsg::Upload { data } => {
                received += data.len() as u64;
                if received > req.archive_bytes {
                    bail!("upload is larger than the declared {} bytes", req.archive_bytes);
                }
                file.write_all(&data).await.context("storing the upload")?;
            }
            ClientMsg::UploadDone => break,
            ClientMsg::Cancel => return Ok(()),
            other => bail!("expected Upload, got {other:?}"),
        }
    }
    if received != req.archive_bytes {
        bail!("upload is {received} bytes, declared {}", req.archive_bytes);
    }
    file.flush().await.context("storing the upload")?;
    let mut file = file.into_inner().into_std().await;
    std::io::Seek::rewind(&mut file)?;
    let archive: crate::runner::Archive = Box::new(std::io::BufReader::new(file));

    let mut runner = config.runner.clone();
    runner.guest = !config.paired.contains(&peer);
    let job_id = req.job_id.clone();
    config.emit(AgentEvent::JobStarted {
        job_id: job_id.clone(),
        client: peer.to_string(),
        argv: req.argv.clone(),
    });
    if req.service {
        // The service, not this connection, owns the job from here, and reports its end.
        let attached = config.services.start(runner, req, archive, peer, config.events.clone());
        drop(slot);
        return stream_service(config, &conn, send, recv, &job_id, attached).await;
    }
    // Reports how the job ended on every return path, including a lost connection.
    let mut end = JobEndGuard { config, job_id, end: JobEnd::Disconnected };

    let (tx, mut rx) = mpsc::channel(256);
    // Any early return (Cancel, lost connection) aborts the job; kill_on_drop stops it.
    let job = AbortOnDrop(tokio::spawn(async move {
        run_job(&runner, &req, archive, tx).await
    }));
    // Read from the client in its own task so a partly read frame is never dropped.
    let mut cancel = AbortOnDrop(tokio::spawn(async move {
        recv_msg::<ClientMsg>(&mut recv).await
    }));
    let mut client_done = false;
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Some(msg) => {
                    // The runner reports in only after unpacking, which frees the upload.
                    slot.uploaded();
                    match &msg {
                        AgentMsg::Exited { code, timed_out, usage } => {
                            end.end = JobEnd::Exited { code: *code, timed_out: *timed_out, usage: *usage };
                        }
                        AgentMsg::Failed { reason } => end.end = JobEnd::Failed { reason: reason.clone() },
                        AgentMsg::Output { data, .. } => {
                            config.emit(AgentEvent::JobOutput { job_id: end.job_id.clone(), data: data.clone() })
                        }
                        _ => {}
                    }
                    send_msg(&mut send, &msg).await.context("streaming to client")?
                }
                None => break,
            },
            msg = &mut cancel.0, if !client_done => {
                if matches!(msg, Ok(Ok(ClientMsg::Cancel)) | Ok(Err(_))) {
                    end.end = JobEnd::Cancelled;
                    return Ok(());
                }
                client_done = true;
            }
        }
    }
    drop(job);
    send.finish()?;
    conn.closed().await;
    Ok(())
}

/// Streams a service to an attached client until it ends or the client leaves. Leaving
/// (closing the connection) detaches; `Cancel` stops the service.
async fn stream_service(
    config: &AgentConfig,
    conn: &Connection,
    mut send: SendStream,
    mut recv: RecvStream,
    job_id: &str,
    attached: Attached,
) -> Result<()> {
    let Attached { backlog, mut live } = attached;
    for msg in backlog {
        send_msg(&mut send, &msg).await.context("streaming to client")?;
    }
    let mut client = AbortOnDrop(tokio::spawn(async move { recv_msg::<ClientMsg>(&mut recv).await }));
    loop {
        tokio::select! {
            msg = live.recv() => match msg {
                Ok(msg) => {
                    let end = matches!(msg, AgentMsg::Exited { .. } | AgentMsg::Failed { .. });
                    send_msg(&mut send, &msg).await.context("streaming to client")?;
                    if end {
                        break;
                    }
                }
                // A slow client misses some output rather than holding the service back.
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            msg = &mut client.0 => {
                if matches!(msg, Ok(Ok(ClientMsg::Cancel))) {
                    let _ = config.services.stop(job_id, None);
                    // Keep streaming: the service's end follows.
                    client = AbortOnDrop(tokio::spawn(std::future::pending()));
                    continue;
                }
                // Gone or detached; the service keeps running.
                return Ok(());
            }
        }
    }
    send.finish()?;
    conn.closed().await;
    Ok(())
}

/// Carries the client's forwarded TCP connections to the service's ports on this Mac's
/// localhost, one stream each, until the service ends or the client closes the connection.
async fn forward(config: &AgentConfig, conn: &Connection, attached: Attached, job_id: &str) {
    let mut live = attached.live;
    let service_ended = async move {
        loop {
            if let Err(broadcast::error::RecvError::Closed) = live.recv().await {
                return;
            }
        }
    };
    tokio::pin!(service_ended);
    loop {
        tokio::select! {
            stream = conn.accept_bi() => match stream {
                Ok((send, recv)) => {
                    let services = config.services.clone();
                    let job_id = job_id.to_string();
                    tokio::spawn(async move {
                        if let Err(e) = forward_stream(&services, &job_id, send, recv).await {
                            eprintln!("forwarding for {job_id} ended: {e:#}");
                        }
                    });
                }
                Err(_) => return,
            },
            _ = &mut service_ended => {
                conn.close(0u32.into(), b"service ended");
                return;
            }
        }
    }
}

async fn forward_stream(services: &Services, job_id: &str, mut send: SendStream, mut recv: RecvStream) -> Result<()> {
    let port = match recv_msg::<ClientMsg>(&mut recv).await? {
        ClientMsg::Connect { port } => port,
        other => bail!("expected Connect, got {other:?}"),
    };
    // Only the service's own ports: anything else on localhost is not the client's.
    if !services.ports(job_id).await.contains(&port) {
        let reason = format!("service {job_id} is not listening on port {port}");
        send_msg(&mut send, &AgentMsg::Rejected { reason: reason.clone() }).await?;
        send.finish()?;
        bail!(reason);
    }
    #[cfg(windows)]
    {
        // The agent cannot reach into the job's AppContainer over loopback, so a relay
        // inside it does (`sandbox_windows::JobHandle::relay`).
        let job = services.job(job_id).context("the service has ended")?;
        let relayed = tokio::task::spawn_blocking(move || job.job.relay(port)).await??;
        send_msg(&mut send, &AgentMsg::Accepted { job_id: job_id.to_string() }).await?;
        let (mut input, mut output) = (tokio::fs::File::from_std(relayed.input), tokio::fs::File::from_std(relayed.output));
        let upstream = async {
            tokio::io::copy(&mut recv, &mut input).await?;
            // Closing the pipe tells the relay the client is done sending.
            tokio::io::AsyncWriteExt::flush(&mut input).await?;
            drop(input);
            Ok::<_, std::io::Error>(())
        };
        let downstream = async {
            tokio::io::copy(&mut output, &mut send).await?;
            send.finish().map_err(std::io::Error::other)
        };
        let (up, down) = tokio::join!(upstream, downstream);
        drop(relayed.process);
        up.and(down)?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let tcp = match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
            Ok(tcp) => tcp,
            // Some servers listen on IPv6 localhost only.
            Err(_) => tokio::net::TcpStream::connect(("::1", port)).await?,
        };
        let _ = tcp.set_nodelay(true);
        send_msg(&mut send, &AgentMsg::Accepted { job_id: job_id.to_string() }).await?;
        let (mut tcp_read, mut tcp_write) = tcp.into_split();
        let upstream = async {
            tokio::io::copy(&mut recv, &mut tcp_write).await?;
            tokio::io::AsyncWriteExt::shutdown(&mut tcp_write).await
        };
        let downstream = async {
            tokio::io::copy(&mut tcp_read, &mut send).await?;
            send.finish().map_err(std::io::Error::other)
        };
        let (up, down) = tokio::join!(upstream, downstream);
        up.and(down)?;
        Ok(())
    }
}

/// One invite request over [`bc_net::GUEST_ALPN`]: checks the invite, shows the guest a
/// code and waits on the same stream until the owner approves, declines or the request
/// expires. The guest leaving cancels the request.
pub async fn serve_guest(config: &AgentConfig, conn: Connection) -> Result<()> {
    use bc_proto::guest::{GuestMsg, GuestReply};
    let peer = conn.remote_id();
    let Some(slot) = handshake_slot(config, &conn) else {
        return Ok(());
    };
    let request = async {
        let (send, mut recv) = conn.accept_bi().await?;
        anyhow::Ok((send, recv_msg_max::<GuestMsg>(&mut recv, HANDSHAKE_FRAME).await?))
    };
    let (mut send, GuestMsg::Request { token, device_name }) = tokio::time::timeout(HANDSHAKE_TIMEOUT, request)
        .await
        .context("guest request timed out")??;
    let reply = if config.guests.is_guest(&peer) {
        // Already approved, as when an invite is pasted twice: nothing to use up.
        GuestReply::Approved { mac_name: bc_auth::default_device_name() }
    } else {
        match config.guests.request(&token, peer, &device_name) {
            Err(reason) => GuestReply::Rejected { reason },
            Ok(pending) => {
                // A valid invite: waiting for the owner no longer counts as a stranger's slot.
                drop(slot);
                config.emit(AgentEvent::GuestsChanged);
                send_msg(&mut send, &GuestReply::Pending { code: pending.code.clone() }).await?;
                let answer = tokio::select! {
                    answer = pending.answer => answer.unwrap_or_else(|_| Err("the request was cancelled".into())),
                    _ = conn.closed() => {
                        config.guests.cancel(pending.id);
                        config.emit(AgentEvent::GuestsChanged);
                        return Ok(());
                    }
                    _ = tokio::time::sleep(crate::guests::REQUEST_LIFETIME) => {
                        config.guests.cancel(pending.id);
                        Err("nobody approved the request in time; ask for a new invite".into())
                    }
                };
                config.emit(AgentEvent::GuestsChanged);
                match answer {
                    Ok(()) => GuestReply::Approved { mac_name: bc_auth::default_device_name() },
                    Err(reason) => GuestReply::Rejected { reason },
                }
            }
        }
    };
    send_msg(&mut send, &reply).await?;
    send.finish()?;
    // Give the reply time to arrive, but never wait on the guest for long.
    let _ = tokio::time::timeout(Duration::from_secs(10), conn.closed()).await;
    Ok(())
}

async fn reply_and_close(conn: &Connection, mut send: SendStream, msg: AgentMsg) -> Result<()> {
    send_msg(&mut send, &msg).await?;
    send.finish()?;
    conn.closed().await;
    Ok(())
}

fn service_error(job_id: &str, e: StopError) -> String {
    match e {
        StopError::NotFound => format!("no service {job_id} is running on this Mac"),
        StopError::NotOwner => format!("service {job_id} was started by another device"),
    }
}

struct JobEndGuard<'a> {
    config: &'a AgentConfig,
    job_id: String,
    end: JobEnd,
}

impl Drop for JobEndGuard<'_> {
    fn drop(&mut self) {
        self.config.emit(AgentEvent::JobFinished {
            job_id: std::mem::take(&mut self.job_id),
            end: self.end.clone(),
        });
    }
}

struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_runs_per_device_and_upload_bytes() {
        let limits = Limits::default();
        let services = Services::default();
        let a = iroh::SecretKey::from_bytes(&[1; 32]).public();
        let b = iroh::SecretKey::from_bytes(&[2; 32]).public();
        let slots: Vec<Slot> = (0..MAX_JOBS_PER_DEVICE).map(|_| limits.claim(a, 10, false, &services).unwrap()).collect();
        assert!(limits.claim(a, 10, false, &services).err().unwrap().contains("runs going"));
        assert!(limits.claim(b, 10, false, &services).is_ok(), "another device is not affected");
        drop(slots);
        let mut big = limits.claim(a, MAX_UPLOAD_BYTES, false, &services).unwrap();
        assert!(limits.claim(b, 1, false, &services).err().unwrap().contains("too many large projects"));
        big.uploaded();
        assert!(limits.claim(b, 1, false, &services).is_ok(), "unpacked bytes no longer count");
        drop(big);
        assert!(limits.0.lock().unwrap().jobs.is_empty());
    }

    #[test]
    fn reports_an_unpaired_device_once_in_a_while() {
        let rejections = Rejections::default();
        let a = iroh::SecretKey::from_bytes(&[1; 32]).public();
        let b = iroh::SecretKey::from_bytes(&[2; 32]).public();
        assert!(rejections.should_report(a));
        assert!(!rejections.should_report(a), "a second attempt right away stays quiet");
        assert!(rejections.should_report(b), "another device is reported");
        // A fresh Windows runner can be up for less than the quiet spell, and an Instant
        // before boot does not exist there; forgetting the attempt is the same as aging it.
        match Instant::now().checked_sub(REJECTION_QUIET) {
            Some(then) => rejections.0.lock().unwrap().insert(a, then),
            None => rejections.0.lock().unwrap().remove(&a),
        };
        assert!(rejections.should_report(a), "reported again after a quiet spell");
    }
}
