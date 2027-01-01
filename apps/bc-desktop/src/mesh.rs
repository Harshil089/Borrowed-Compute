//! The Mesh page: run a model across this account's paired devices and serve it on this
//! computer. The steps live in `bc_cli::mesh` and `bc_cli::serve`, shared with `sidle mesh`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bc_cli::agent::mesh::MeshBrain;
use bc_cli::mesh::{check_all, mesh_targets, plan_with, probe_pairs, this_computer, MeshDevice, Session};
use bc_cli::serve::Targets;
use bc_mesh::plan::{Goal, Link, Model};
use iroh::EndpointId;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Mutex;

use crate::{err_chain, AppState, CmdResult};

#[derive(Default)]
pub struct MeshState {
    running: Mutex<Option<Running>>,
    /// Stops a start still in progress; Stop must not wait for it to finish.
    starting: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    /// Ends the wait for a Hugging Face sign-in in the browser.
    connecting: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    seen: Mutex<Seen>,
}

/// How long a measured upload rate, or a link between two devices, is trusted. In between
/// the page's own checks cost a few small frames each.
const MEASURE_EVERY: Duration = Duration::from_secs(300);
/// A device whose path changed (relay to direct) is measured again, but not more often
/// than this: a path can flap.
const MEASURE_MIN: Duration = Duration::from_secs(60);

/// What the page has measured so far, which plans are made from without measuring again.
#[derive(Default)]
struct Seen {
    devices: Vec<MeshDevice>,
    /// When each device's upload rate was last measured.
    measured: HashMap<EndpointId, Instant>,
    /// Links between two devices; `None` when they could not measure it.
    pairs: HashMap<(EndpointId, EndpointId), (Option<Link>, Instant)>,
    /// The model last planned, by the link it came from.
    model: Option<(String, Model)>,
}

impl MeshState {
    /// The running model, for the Agent page.
    pub async fn session(&self) -> Option<Arc<Session>> {
        self.running.lock().await.as_ref().map(|r| r.session.clone())
    }

    /// The running model for the Agent page, which restarts it if its devices fail.
    pub async fn brain(&self) -> Option<MeshBrain> {
        self.running.lock().await.as_ref().map(|r| MeshBrain { session: r.session.clone(), targets: r.targets.clone(), stopped: r.stopped.clone() })
    }
}

struct Running {
    session: Arc<Session>,
    port: u16,
    stop: tokio::sync::oneshot::Sender<()>,
    /// How the devices are found again after a failure; fails once `stopped` is set.
    targets: Targets,
    stopped: Arc<AtomicBool>,
}

#[derive(Serialize)]
pub struct DeviceRow {
    id: String,
    name: String,
    maker: String,
    model: String,
    desktop: bool,
    error: Option<String>,
    relay: bool,
    rtt_ms: f64,
    up_mbps: f64,
    free_gb: f64,
    total_gb: f64,
    mem_gbs: f64,
    os: String,
    engine: bool,
    gpu: Option<String>,
    local: bool,
    /// Shared with this device by someone else: its owner's computer sees the conversation.
    shared: bool,
}

#[derive(Serialize)]
pub struct StageRow {
    device: String,
    start: u32,
    end: u32,
    ms: f32,
}

#[derive(Serialize)]
pub struct PipelineRow {
    stages: Vec<StageRow>,
    token_ms: f64,
    network_ms: f64,
    tokens_per_s: f64,
}

#[derive(Serialize)]
pub struct Planned {
    /// The model's file the link led to, and its size.
    model: String,
    gb: f64,
    /// Empty when the model does not fit.
    pipelines: Vec<PipelineRow>,
    /// Devices the plan is faster without.
    unused: Vec<String>,
    /// With devices the owner insists on: milliseconds a token if the planner chose alone.
    free_ms: Option<f64>,
}

fn rows(devices: &[MeshDevice], home: &std::path::Path) -> Vec<DeviceRow> {
    let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
    let shared: Vec<String> = bc_cli::shared::list(home).into_iter().map(|s| s.id).collect();
    let is_shared = |d: &MeshDevice| shared.contains(&d.addr.id.to_string());
    devices
        .iter()
        .map(|d| match &d.report {
            Ok(r) => DeviceRow {
                id: d.addr.id.to_string(),
                name: d.name.clone(),
                maker: r.device.maker.clone(),
                model: r.device.model.clone(),
                desktop: r.device.desktop,
                error: None,
                relay: r.via_relay,
                rtt_ms: r.rtt_ms,
                up_mbps: r.up_bytes_s * 8.0 / 1e6,
                free_gb: gb(r.device.mem_available),
                total_gb: gb(r.device.mem_total),
                mem_gbs: r.device.mem_bw / 1e9,
                os: r.device.os.clone(),
                engine: r.device.engine,
                gpu: r.device.gpu.as_ref().map(|g| format!("{} · {:.0} GB/s", g.name, g.bw / 1e9)),
                local: d.local,
                shared: is_shared(d),
            },
            Err(e) => {
                // A shared computer whose owner has not let guests use it in Mesh refuses as unpaired.
                let error = if is_shared(d) && e.contains("not paired") {
                    "Shared with you, but its owner has not turned on \"Let guests use this device in their Mesh\" (in Settings, under Sharing, on that computer).".to_string()
                } else {
                    e.clone()
                };
                DeviceRow { id: d.addr.id.to_string(), name: d.name.clone(), maker: String::new(), model: String::new(), desktop: false, error: Some(error), relay: false, rtt_ms: 0.0, up_mbps: 0.0, free_gb: 0.0, total_gb: 0.0, mem_gbs: 0.0, os: String::new(), engine: false, gpu: None, local: d.local, shared: is_shared(d) }
            }
        })
        .collect()
}

async fn targets(state: &AppState) -> CmdResult<Vec<(String, iroh::EndpointAddr)>> {
    let me = crate::device_id(&state.home)?;
    let cloud = state.cloud();
    mesh_targets(&cloud, &me, &state.home).await.map_err(err_chain)
}

async fn endpoint(state: &AppState) -> CmdResult<iroh::Endpoint> {
    let key = bc_net::load_or_create_key(&bc_cli::flows::key_path(&state.home)).map_err(err_chain)?;
    bc_net::bind(key, bc_cli::flows::mac_net(&state.cloud(), false).await).await.map_err(err_chain)
}

/// Every paired device and this one, as they are now. The page asks again and again while
/// it is on screen: a device is measured in full the first time and every few minutes, and
/// only checked in between. While a model runs or starts, its links are left alone.
#[tauri::command]
pub async fn mesh_devices(state: State<'_, AppState>, mesh: State<'_, MeshState>) -> CmdResult<Vec<DeviceRow>> {
    let targets = targets(&state).await?;
    let ep = endpoint(&state).await?;
    // A start holds the lock until the model runs.
    let busy = mesh.running.try_lock().map_or(true, |r| r.is_some());
    let last: HashMap<EndpointId, _> = {
        let seen = mesh.seen.lock().await;
        let fresh = |id: &EndpointId| busy || seen.measured.get(id).is_some_and(|t| t.elapsed() < MEASURE_EVERY);
        seen.devices.iter().filter(|d| fresh(&d.addr.id)).filter_map(|d| Some((d.addr.id, d.report.clone().ok()?))).collect()
    };
    let (mut devices, me) = tokio::join!(check_all(&ep, targets, |id| last.get(&id).cloned()), this_computer(&ep));
    bc_net::release(ep).await;
    devices.push(me);
    let mut seen = mesh.seen.lock().await;
    for d in devices.iter().filter(|d| !d.local) {
        let id = d.addr.id;
        match (&d.report, last.get(&id)) {
            (Ok(_), None) => {
                seen.measured.insert(id, Instant::now());
            }
            (Ok(now), Some(before)) if now.via_relay != before.via_relay && seen.measured.get(&id).is_none_or(|t| t.elapsed() > MEASURE_MIN) => {
                seen.measured.remove(&id);
            }
            _ => {}
        }
    }
    let rows = rows(&devices, &state.home);
    seen.devices = devices;
    Ok(rows)
}

/// Plans `model` over this computer and `devices` (ids of the ones plugged in), from what
/// [`mesh_devices`] measured. Only links between two of them not yet known are measured.
/// Devices in `use_anyway` get layers even when the plan is faster without them.
#[tauri::command]
pub async fn mesh_plan(state: State<'_, AppState>, mesh: State<'_, MeshState>, model: String, throughput: bool, devices: Vec<String>, use_anyway: Vec<String>) -> CmdResult<Planned> {
    let link = model.trim().to_string();
    let (known, usable) = {
        let seen = mesh.seen.lock().await;
        let usable: Vec<MeshDevice> = seen.devices.iter().filter(|d| (d.local || devices.contains(&d.addr.id.to_string())) && d.report.as_ref().is_ok_and(|r| r.device.engine)).cloned().collect();
        (seen.model.clone().filter(|(l, _)| *l == link), usable)
    };
    let spec = match known {
        Some((_, m)) => m,
        None => bc_cli::mesh::model_for(&link).await.map_err(err_chain)?,
    };
    let pairs = device_links(&state, &mesh, &usable).await?;
    mesh.seen.lock().await.model = Some((link, spec.clone()));
    let goal = if throughput { Goal::Throughput } else { Goal::Latency };
    let include = names_of(&usable, &use_anyway);
    let (plan, names) = plan_with(&spec, &usable, &pairs, goal, 1.0, &include);
    let free_ms = (!include.is_empty()).then(|| plan_with(&spec, &usable, &pairs, goal, 1.0, &[]).0.pipelines.first().map(|p| p.token_ms)).flatten();
    Ok(Planned {
        pipelines: plan
            .pipelines
            .iter()
            .map(|p| PipelineRow {
                stages: p.stages.iter().map(|s| StageRow { device: names[s.device].name.clone(), start: s.layers.start, end: s.layers.end, ms: 0.0 }).collect(),
                token_ms: p.token_ms,
                network_ms: p.network_ms,
                tokens_per_s: p.tokens_per_s,
            })
            .collect(),
        unused: plan.unused.iter().map(|&i| names[i].name.clone()).collect(),
        gb: (spec.layer_bytes * spec.layers as u64 + spec.extra_bytes) as f64 / (1u64 << 30) as f64,
        model: spec.name,
        free_ms,
    })
}

/// The planner knows devices by name; the page by id, which two devices never share.
fn names_of(devices: &[MeshDevice], ids: &[String]) -> Vec<String> {
    devices.iter().filter(|d| ids.contains(&d.addr.id.to_string())).map(|d| d.name.clone()).collect()
}

/// Links between every two of `devices`, by their place in it, measuring those not
/// measured lately.
async fn device_links(state: &AppState, mesh: &MeshState, devices: &[MeshDevice]) -> CmdResult<bc_cli::mesh::Pairs> {
    let ids: Vec<EndpointId> = devices.iter().map(|d| d.addr.id).collect();
    let remote: Vec<usize> = (0..devices.len()).filter(|&i| !devices[i].local).collect();
    let all: Vec<(usize, usize)> = remote.iter().flat_map(|&i| remote.iter().filter(move |&&j| j > i).map(move |&j| (i, j))).collect();
    let key = |i: usize, j: usize| if ids[i] < ids[j] { (ids[i], ids[j]) } else { (ids[j], ids[i]) };
    let stale = {
        let seen = mesh.seen.lock().await;
        all.iter().any(|&(i, j)| seen.pairs.get(&key(i, j)).is_none_or(|(_, t)| t.elapsed() > MEASURE_EVERY))
    };
    if stale {
        let ep = endpoint(state).await?;
        let found: HashMap<(usize, usize), Link> = probe_pairs(&ep, devices).await.into_iter().collect();
        bc_net::release(ep).await;
        let mut seen = mesh.seen.lock().await;
        for &(i, j) in &all {
            seen.pairs.insert(key(i, j), (found.get(&(i, j)).copied(), Instant::now()));
        }
    }
    let seen = mesh.seen.lock().await;
    Ok(all.iter().filter_map(|&(i, j)| Some(((i, j), seen.pairs.get(&key(i, j))?.0?))).collect())
}

#[derive(Serialize)]
pub struct MeshStatus {
    running: bool,
    model: String,
    url: String,
    pipelines: Vec<PipelineRow>,
    /// Devices drafting guesses for the swarm.
    drafters: Vec<String>,
}

async fn status_of(running: &Option<Running>) -> MeshStatus {
    let Some(r) = running else {
        return MeshStatus { running: false, model: String::new(), url: String::new(), pipelines: Vec::new(), drafters: Vec::new() };
    };
    let layout = r.session.layout().await;
    let replicas = r.session.llm.replicas();
    let pipelines = layout
        .into_iter()
        .zip(replicas.iter())
        .map(|(stages, c)| {
            let ms = c.stage_ms.lock().unwrap().clone();
            PipelineRow {
                stages: stages.into_iter().enumerate().map(|(i, (device, l))| StageRow { device, start: l.start, end: l.end, ms: ms.get(i).copied().unwrap_or(0.0) }).collect(),
                token_ms: c.plan.token_ms,
                network_ms: c.plan.network_ms,
                tokens_per_s: c.plan.tokens_per_s,
            }
        })
        .collect();
    MeshStatus { running: true, model: r.session.name.clone(), url: format!("http://127.0.0.1:{}/v1", r.port), pipelines, drafters: r.session.drafter_names.clone() }
}

#[tauri::command]
pub async fn mesh_status(mesh: State<'_, MeshState>) -> CmdResult<MeshStatus> {
    Ok(status_of(&*mesh.running.lock().await).await)
}

/// Starts `model` across this computer and `devices` (ids of the ones plugged in) and
/// serves it on `port`. Sends `mesh-phase` events while it starts.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // each is a named value from the page
pub async fn mesh_start(app: AppHandle, state: State<'_, AppState>, mesh: State<'_, MeshState>, model: String, throughput: bool, devices: Vec<String>, use_anyway: Vec<String>, port: u16) -> CmdResult<MeshStatus> {
    let mut running = mesh.running.lock().await;
    if running.is_some() {
        return Err("a model is already running; stop it first".into());
    }
    // Only what is plugged in, now and when a failed pipeline looks for devices again.
    let plugged: HashSet<String> = devices.into_iter().collect();
    let mut targets = targets(&state).await?;
    targets.retain(|(_, a)| plugged.contains(&a.id.to_string()));
    let include = targets.iter().filter(|(_, a)| use_anyway.contains(&a.id.to_string())).map(|(n, _)| n.clone()).collect();
    let ep = endpoint(&state).await?;
    let goal = if throughput { Goal::Throughput } else { Goal::Latency };
    let phase = app.clone();
    let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
    *mesh.starting.lock().unwrap() = Some(cancel);
    // Dropping the start closes its connections, and the devices stop downloading.
    let started = tokio::select! {
        s = Session::start(ep, targets, &model, goal, None, include, move |s| {
            let _ = phase.emit("mesh-phase", s.to_string());
        }) => s.map_err(err_chain),
        _ = cancelled => Err("Stopped before it finished starting.".to_string()),
    };
    mesh.starting.lock().unwrap().take();
    let session = Arc::new(started?);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| format!("port {port}: {e}"))?;
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let home = state.home.clone();
    let model_stopped = Arc::new(AtomicBool::new(false));
    let halted = model_stopped.clone();
    let again: Targets = Arc::new(move || {
        let (home, plugged, halted) = (home.clone(), plugged.clone(), halted.clone());
        Box::pin(async move {
            if halted.load(Ordering::Relaxed) {
                return Err(anyhow::anyhow!("the model was stopped on the Mesh page"));
            }
            let me = bc_net::load_or_create_key(&bc_cli::flows::key_path(&home))?.public().to_string();
            let cloud = bc_auth::CloudClient::from_home(bc_auth::cloud_url_for(&home), &home);
            let mut targets = mesh_targets(&cloud, &me, &home).await?;
            targets.retain(|(_, a)| plugged.contains(&a.id.to_string()));
            Ok(targets)
        })
    });
    let served = Arc::new(bc_cli::serve::Served::new(session.clone(), again.clone()));
    let balancer = session.clone();
    tokio::spawn(async move {
        let server = axum::serve(listener, bc_cli::serve::router(served)).with_graceful_shutdown(async {
            let _ = stopped.await;
        });
        let rebalance = async {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let _ = balancer.rebalance().await;
            }
        };
        tokio::select! {
            _ = server => {}
            _ = rebalance => {}
        }
    });
    *running = Some(Running { session, port, stop, targets: again, stopped: model_stopped });
    Ok(status_of(&running).await)
}

/// Stops serving. The devices drop their layers once the grace period passes.
/// The connected Hugging Face account's name.
#[tauri::command]
pub fn hf_account(state: State<'_, AppState>) -> Option<String> {
    bc_cli::hf_login::account(&state.home)
}

/// Connects a Hugging Face account in the browser; `hf_disconnect` also ends the wait.
#[tauri::command]
pub async fn hf_connect(app: AppHandle, state: State<'_, AppState>, mesh: State<'_, MeshState>) -> CmdResult<Option<String>> {
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    // A second try takes over from one still waiting for its browser page.
    *mesh.connecting.lock().unwrap() = Some(cancel);
    let open = |page: &str| {
        let _ = app.opener().open_url(page, None::<&str>);
    };
    tokio::select! {
        name = bc_cli::hf_login::connect(&state.home, open) => name.map(Some).map_err(err_chain),
        _ = cancelled => Ok(None),
    }
}

#[tauri::command]
pub fn hf_disconnect(state: State<'_, AppState>, mesh: State<'_, MeshState>) -> CmdResult<()> {
    mesh.connecting.lock().unwrap().take();
    bc_cli::hf_login::disconnect(&state.home).map_err(err_chain)
}

/// Models on Hugging Face that match what was typed, runnable ones only.
#[tauri::command]
pub async fn hf_search(query: String) -> CmdResult<Vec<bc_cli::hf::Found>> {
    bc_cli::hf::search(&query).await.map_err(err_chain)
}

#[tauri::command]
pub async fn mesh_stop(mesh: State<'_, MeshState>) -> CmdResult<()> {
    if let Some(cancel) = mesh.starting.lock().unwrap().take() {
        let _ = cancel.send(());
        return Ok(());
    }
    if let Some(r) = mesh.running.lock().await.take() {
        r.stopped.store(true, Ordering::Relaxed);
        let _ = r.stop.send(());
        r.session.llm.set_replicas(Vec::new());
    }
    Ok(())
}

/// What this device runs for other devices' meshes, loading or running, for its This
/// device and Mesh pages.
#[derive(Serialize)]
pub struct HostedView {
    stages: Vec<bc_mesh::engine::Hosted>,
    /// Bytes of model weights in memory now, including ones kept a short while after a
    /// stage ends.
    held_bytes: u64,
}

#[tauri::command]
pub fn mesh_hosted() -> HostedView {
    HostedView { stages: bc_mesh::engine::hosted_now(), held_bytes: bc_mesh::engine::held_bytes() }
}
