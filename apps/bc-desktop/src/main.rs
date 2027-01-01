//! Sidle: the desktop app, on Mac and Windows. It both uses other devices
//! (sends a project and a command to a paired device and streams the output back, the
//! same flows as the `sidle` command) and lends this one (`lend.rs`).
//!
//! It is a normal app with a Dock icon or taskbar button. With "Run in background" on,
//! quitting only hides it: it keeps lending and shows a menu-bar or tray icon to reopen it
//! or quit for real.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod lend;
mod logs;
mod agent;
mod crab;
mod crab_size;
mod mesh;
mod reader;
#[cfg(target_os = "macos")]
mod quit_guard;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime};

use anyhow::Context;
use bc_auth::{
    clear_session, cloud_url_for, default_device_name, is_unauthorized, load_session, save_cloud_url,
    save_session, CloudClient, DEFAULT_CLOUD_URL,
};
use bc_cli::detect::Os;
use bc_cli::flows::{
    append_timing, client_home, default_mac, key_path, load_spec, mac_net, resolve_mac,
    set_default_mac, split_command, wait_for_pairing,
};
use bc_cli::forward::{forward_services, ForwardEvent, Forwarded};
use bc_cli::pack::pack;
use bc_cli::route::RouteMemory;
use bc_cli::run::{attach_service, run_on_mac, stop_service, Exit, RunOutcome};
use bc_net::load_or_create_key;
use bc_proto::cloud::{DeviceInfo, DeviceKind, PairingInfo, Provider, Providers};
use bc_proto::wire::{JobUsage, ServiceInfo};
use bc_proto::JobSpec;
use lend::LendState;
use logs::log;
use serde::Serialize;
use std::sync::atomic::Ordering;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::UpdaterExt;
use tokio::sync::oneshot;

impl AppState {
    /// A client for the saved cloud address and session. Read from disk each time, so a
    /// sign-in with the `sidle` command shows up here too.
    fn cloud(&self) -> CloudClient {
        CloudClient::from_home(cloud_url_for(&self.home), &self.home)
    }
}

struct AppState {
    home: PathBuf,
    /// Cancels the running job. At most one job runs at a time.
    job: StdMutex<Option<oneshot::Sender<()>>>,
    /// Port forwarding to one Mac's services, and what it has opened so far.
    forwarding: StdMutex<Option<(String, oneshot::Sender<()>)>>,
    forwards: Arc<StdMutex<Vec<Forwarded>>>,
    /// Macs heard on the local network, so the window can offer them without a typed code.
    nearby: Arc<StdMutex<Vec<bc_net::lan::NearbyDevice>>>,
}

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn err_chain(e: anyhow::Error) -> String {
    format!("{e:#}")
}

fn device_id(home: &Path) -> CmdResult<String> {
    Ok(load_or_create_key(&key_path(home)).map_err(err_chain)?.public().to_string())
}

#[derive(Serialize)]
struct Status {
    signed_in: bool,
    device_id: Option<String>,
    default_mac: Option<String>,
    cloud_url: String,
    /// False while the address is still the built-in default, which only works when this
    /// computer is the Mac itself.
    cloud_url_set: bool,
    /// Macs shared with this PC through invites; usable without signing in.
    shared: Vec<bc_cli::shared::SharedMac>,
    /// This device as a lender.
    lend: lend::LendStatus,
    /// This device's operating system, `mac` or `windows`.
    kind: DeviceKind,
}

#[derive(Serialize)]
struct Account {
    login: String,
    device_name: Option<String>,
}

#[derive(Serialize)]
struct Devices {
    me: String,
    devices: Vec<DeviceInfo>,
    /// Pairings where this device is the client.
    pairings: Vec<PairingInfo>,
}

#[derive(Serialize)]
struct ProjectInfo {
    has_spec: bool,
    command: Option<String>,
    spec_error: Option<String>,
    /// What the folder looks like, when it has no bc.toml.
    detected: Option<DetectedView>,
}

#[derive(Serialize)]
struct DetectedView {
    kind: String,
    reason: String,
    suggestions: Vec<SuggestionView>,
    /// Everything else the project can run.
    more: Vec<SuggestionView>,
}

#[derive(Serialize)]
struct SuggestionView {
    label: String,
    /// The command as the command box shows it; `split_command` turns it back into argv.
    command: String,
    /// A server: picking it ticks Keep running.
    service: bool,
}

#[derive(Serialize)]
struct TimingsView {
    connect_ms: u128,
    upload_ms: u128,
    start_ms: Option<u128>,
    first_log_ms: Option<u128>,
    total_ms: u128,
    via_relay: bool,
    archive_bytes: u64,
}

#[derive(Serialize)]
struct JobResult {
    job_id: String,
    status: i32,
    outcome: &'static str,
    message: String,
    timings: TimingsView,
    usage: Option<JobUsage>,
    /// `JobUsage::summary`, so the window shows the same text as the log.
    usage_text: Option<String>,
    log_path: String,
}

/// Each run's output and result go to `<home>/logs/job-<time>.log`; the oldest beyond this
/// many are deleted.
const MAX_JOB_LOGS: usize = 200;

type SharedLog = Arc<StdMutex<std::fs::File>>;

fn logs_dir(home: &Path) -> PathBuf {
    home.join("logs")
}

/// Creates the log for one run, headed with what is being run where.
fn open_job_log(home: &Path, mac: &str, folder: &str, argv: &[String]) -> anyhow::Result<(PathBuf, SharedLog)> {
    let dir = logs_dir(home);
    std::fs::create_dir_all(&dir)?;
    prune_job_logs(&dir);
    let now = humantime::format_rfc3339_seconds(SystemTime::now()).to_string();
    // Colons are not allowed in Windows file names.
    let path = dir.join(format!("job-{}.log", now.replace(':', "-")));
    let mut file = std::fs::File::create(&path)?;
    writeln!(file, "Started {now}\nMac: {mac}\nFolder: {folder}\nCommand: {}\n", join_command(argv))?;
    Ok((path, Arc::new(StdMutex::new(file))))
}

fn prune_job_logs(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut logs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("job-")))
        .collect();
    // Names start with the time, so they sort oldest first.
    logs.sort();
    let excess = logs.len().saturating_sub(MAX_JOB_LOGS - 1);
    for old in &logs[..excess] {
        let _ = std::fs::remove_file(old);
    }
}

#[derive(Clone, Serialize)]
struct OutputChunk {
    stream: &'static str,
    text: String,
}

/// Devices holding an account on this network right now, Mac or PC; `nearby` events
/// carry later changes.
#[tauri::command]
fn nearby_devices(state: State<'_, AppState>) -> Vec<bc_net::lan::NearbyDevice> {
    state.nearby.lock().unwrap().clone()
}

/// Listens for devices on the local network for as long as the app runs. A device that
/// holds the account advertises itself too, and is left out of its own list.
fn watch_nearby(app: AppHandle, home: PathBuf, list: Arc<StdMutex<Vec<bc_net::lan::NearbyDevice>>>) {
    tauri::async_runtime::spawn(async move {
        let mut rx = match bc_net::lan::watch_nearby() {
            Ok(rx) => rx,
            Err(e) => return eprintln!("not looking for devices on the local network: {e:#}"),
        };
        while rx.changed().await.is_ok() {
            let me = device_id(&home).ok();
            let now: Vec<_> = rx.borrow().iter().filter(|n| Some(&n.id) != me.as_ref()).cloned().collect();
            *list.lock().unwrap() = now.clone();
            let _ = app.emit("nearby", now);
        }
    });
}

#[tauri::command]
fn get_status(state: State<'_, AppState>, lend: State<'_, LendState>) -> Status {
    Status {
        lend: lend.status(),
        kind: DeviceKind::current(),
        signed_in: load_session(&state.home).is_some(),
        device_id: device_id(&state.home).ok(),
        default_mac: default_mac(&state.home),
        cloud_url: cloud_url_for(&state.home),
        // The default address is set too when the account lives on this device.
        cloud_url_set: cloud_url_for(&state.home) != DEFAULT_CLOUD_URL || lend.host.lock().unwrap().hosting,
        shared: bc_cli::shared::list(&state.home),
    }
}

/// Joins a Mac shared through an invite. Sends `join-code` with the code to read to the
/// Mac's owner, then resolves once they approve it.
#[tauri::command]
async fn join_mac(app: AppHandle, state: State<'_, AppState>, invite: String) -> CmdResult<bc_cli::shared::SharedMac> {
    let key = load_or_create_key(&key_path(&state.home)).map_err(err_chain)?;
    let net = mac_net(&state.cloud(), false).await;
    let name = bc_auth::default_device_name();
    let mac = bc_cli::shared::join(&state.home, key, net, &invite, &name, |code| {
        let _ = app.emit("join-code", code.to_string());
    })
    .await
    .map_err(err_chain)?;
    set_default_mac(&state.home, &mac.name).map_err(err_chain)?;
    Ok(mac)
}

/// Forgets a shared Mac on this PC.
#[tauri::command]
fn leave_mac(state: State<'_, AppState>, mac: String) -> CmdResult<()> {
    bc_cli::shared::remove(&state.home, &mac).map_err(err_chain)?;
    Ok(())
}

#[tauri::command]
async fn get_account(app: AppHandle, state: State<'_, AppState>, lend: State<'_, LendState>) -> CmdResult<Account> {
    let cloud = state.cloud();
    let me = match cloud.me().await {
        Ok(me) => me,
        // The session belongs to another cloud (or expired): sign out so the window
        // offers sign-in again instead of failing on every request.
        Err(e) if is_unauthorized(&e) => {
            sign_out_locally(&state, &lend).await;
            return Err("signed-out".into());
        }
        Err(e) => return Err(err_chain(e)),
    };
    // A session that appeared on disk (for example from `sidle login`) starts lending too.
    lend::start(&app);
    let id = device_id(&state.home)?;
    let device_name = cloud
        .devices()
        .await
        .ok()
        .and_then(|list| list.into_iter().find(|d| d.endpoint_id == id))
        .map(|d| d.name);
    if let Some(name) = &device_name {
        lend.set_lan_name(name);
    }
    Ok(Account { login: me.login, device_name })
}

#[tauri::command]
async fn login(
    app: AppHandle,
    state: State<'_, AppState>,
    lend: State<'_, LendState>,
    name: String,
    provider: Option<String>,
) -> CmdResult<Account> {
    let provider = match provider.as_deref() {
        Some("google") => Provider::Google,
        _ => Provider::Github,
    };
    // A fresh client, so other commands are not blocked while the user is on GitHub.
    let mut client = CloudClient::new(cloud_url_for(&state.home), None);
    let emitter = app.clone();
    let (token, login) = client
        .login_with(provider, |start| {
            let _ = emitter.emit("login-code", start);
            // The window shows the same page as a link, so sign-in goes on without this.
            if let Err(e) = open_url(emitter.clone(), start.verification_uri.clone()) {
                log(format_args!("could not open the sign-in page: {e}"));
            }
        })
        .await
        .map_err(err_chain)?;
    save_session(&state.home, &token).map_err(err_chain)?;
    let key = load_or_create_key(&key_path(&state.home)).map_err(err_chain)?;
    let name = match name.trim() {
        "" => default_device_name(),
        n => n.to_string(),
    };
    let device = client.register(&key, &name, DeviceKind::current()).await.map_err(err_chain)?;
    drop(client);
    lend::start(&app);
    lend.signed_in_or_out().await;
    lend.set_lan_name(&device.name);
    Ok(Account { login, device_name: Some(device.name) })
}

/// Which sign-in buttons to show. The cloud decides; an unreachable cloud shows GitHub
/// only, and sign-in then reports the real problem.
#[tauri::command]
async fn providers(state: State<'_, AppState>) -> CmdResult<Providers> {
    let client = CloudClient::new(cloud_url_for(&state.home), None);
    Ok(client.providers().await.unwrap_or(Providers { github: true, google: false }))
}

#[tauri::command]
async fn logout(state: State<'_, AppState>, lend: State<'_, LendState>) -> CmdResult<()> {
    let cloud = state.cloud();
    if cloud.token().is_some() {
        let _ = cloud.logout().await;
    }
    sign_out_locally(&state, &lend).await;
    Ok(())
}

async fn sign_out_locally(state: &AppState, lend: &LendState) {
    clear_session(&state.home);
    lend.signed_in_or_out().await;
}

/// Normalizes a device code. The app pairs by code only; web addresses stay a `sidle` option.
fn device_code(input: &str) -> CmdResult<String> {
    let url = bc_auth::normalize_cloud_url(input).map_err(err_chain)?;
    if !url.starts_with("iroh://") {
        return Err("That is not a device code. Copy the code from the other computer.".into());
    }
    Ok(url)
}

/// Checks that the account device with this code answers, without saving it.
#[tauri::command]
async fn test_cloud_url(url: String) -> CmdResult<String> {
    let url = device_code(&url)?;
    CloudClient::new(&url, None).health().await.map_err(err_chain)?;
    Ok(url)
}

/// Saves the cloud address. A new address means a different cloud, so this device signs
/// out and signs in again there.
#[tauri::command]
async fn set_cloud_url(app: AppHandle, state: State<'_, AppState>, lend: State<'_, LendState>, url: String) -> CmdResult<String> {
    let url = device_code(&url)?;
    let before = cloud_url_for(&state.home);
    let saved = save_cloud_url(&state.home, &url).map_err(err_chain)?;
    if saved != before {
        sign_out_locally(&state, &lend).await;
    }
    // The account now lives elsewhere; the cloud running here, if any, goes at restart.
    let was_hosting = std::mem::take(&mut lend.host.lock().unwrap().hosting);
    let _ = std::fs::remove_file(state.home.join("hosts-account"));
    if was_hosting && saved != DEFAULT_CLOUD_URL {
        restart_app(&app);
    }
    Ok(saved)
}

#[tauri::command]
async fn list_devices(state: State<'_, AppState>) -> CmdResult<Devices> {
    let me = device_id(&state.home)?;
    let cloud = state.cloud();
    let devices = cloud.devices().await.map_err(err_chain)?;
    let pairings = cloud
        .pairings(&me)
        .await
        .map_err(err_chain)?
        .into_iter()
        .filter(|p| p.client_id == me)
        .collect();
    Ok(Devices { me, devices, pairings })
}

#[tauri::command]
async fn request_pairing(state: State<'_, AppState>, mac: String) -> CmdResult<PairingInfo> {
    let me = device_id(&state.home)?;
    let cloud = state.cloud();
    cloud.request_pairing(&me, &mac).await.map_err(err_chain)
}

/// Resolves true once the Mac approves, false if the code expires.
#[tauri::command]
async fn wait_pairing(state: State<'_, AppState>, id: i64, expires_in_secs: i64) -> CmdResult<bool> {
    let me = device_id(&state.home)?;
    let cloud = state.cloud();
    let expires = Duration::from_secs(expires_in_secs.max(0) as u64);
    wait_for_pairing(&cloud, &me, id, expires, || {}).await.map_err(err_chain)
}

#[tauri::command]
fn choose_mac(state: State<'_, AppState>, mac: String) -> CmdResult<()> {
    set_default_mac(&state.home, &mac).map_err(err_chain)
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> CmdResult<Option<String>> {
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog().file().set_title("Choose the project folder").blocking_pick_folder()
    })
    .await
    .map_err(err)?;
    Ok(picked.and_then(|p| p.into_path().ok()).map(|p| p.display().to_string()))
}

/// What the folder's `bc.toml` would run, so the window can prefill the command.
#[tauri::command(async)]
fn project_info(folder: String, kind: Option<DeviceKind>) -> ProjectInfo {
    let path = Path::new(&folder).join("bc.toml");
    if !path.exists() {
        let view = |all: Vec<bc_cli::detect::Suggestion>| {
            all.into_iter().map(|s| SuggestionView { label: s.label, command: join_command(&s.argv), service: s.service }).collect()
        };
        let detected = bc_cli::detect::detect(Path::new(&folder), Os::of(kind))
            .map(|d| DetectedView { kind: d.kind, reason: d.reason, suggestions: view(d.suggestions), more: view(d.more) });
        return ProjectInfo { has_spec: false, command: None, spec_error: None, detected };
    }
    match std::fs::read_to_string(&path).map_err(anyhow::Error::from).and_then(|t| Ok(JobSpec::from_toml(&t)?)) {
        Ok(spec) => ProjectInfo { has_spec: true, command: Some(join_command(&spec.job.argv)), spec_error: None, detected: None },
        Err(e) => ProjectInfo { has_spec: true, command: None, spec_error: Some(format!("{e:#}")), detected: None },
    }
}

/// What a run of `command` does on the other device before it: installing, building.
#[tauri::command(async)]
fn run_steps(folder: String, command: String, kind: Option<DeviceKind>) -> Vec<String> {
    let os = Os::of(kind);
    let argv = split_command(&command).unwrap_or_default();
    bc_cli::autofix::preflight(Path::new(&folder), &bc_cli::autofix::for_device(&argv, os), os).map(|f| f.first).unwrap_or_default()
}

/// Inverse of `split_command` for display: quotes words that need it.
fn join_command(argv: &[String]) -> String {
    argv.iter()
        .map(|a| {
            if a.is_empty() || a.chars().any(|c| c.is_whitespace() || c == '"' || c == '\'') {
                if a.contains('"') { format!("'{a}'") } else { format!("\"{a}\"") }
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn phase(app: &AppHandle, text: impl Into<String>) {
    let _ = app.emit("job-phase", text.into());
}

#[tauri::command]
async fn run_job(
    app: AppHandle,
    state: State<'_, AppState>,
    mac: String,
    folder: String,
    command: String,
    relay_only: bool,
    service: bool,
) -> CmdResult<JobResult> {
    let cancel_rx = claim_job(&state)?;
    let result = run_job_inner(&app, &state, &mac, &folder, &command, relay_only, service, cancel_rx).await;
    state.job.lock().unwrap().take();
    result.map_err(err_chain)
}

/// Takes the one job slot; its sender cancels the run (or detaches from a service).
fn claim_job(state: &AppState) -> CmdResult<oneshot::Receiver<()>> {
    let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
    let mut job = state.job.lock().unwrap();
    if job.is_some() {
        return Err("a job is already running".into());
    }
    *job = Some(cancel_tx);
    Ok(cancel_rx)
}

#[allow(clippy::too_many_arguments)]
async fn run_job_inner(
    app: &AppHandle,
    state: &AppState,
    mac: &str,
    folder: &str,
    command: &str,
    relay_only: bool,
    service: bool,
    cancel: oneshot::Receiver<()>,
) -> anyhow::Result<JobResult> {
    let root = PathBuf::from(folder);
    if !root.is_dir() {
        anyhow::bail!("{folder} is not a folder");
    }
    let mut spec = load_spec(&root, None, split_command(command)?)?;
    spec.job.service |= service;
    let service = spec.job.service;

    phase(app, format!("Finding {mac}…"));
    let cloud = state.cloud();
    let resolved = resolve_mac(&cloud, &state.home, mac).await?;
    if let Some(warning) = &resolved.offline_warning {
        let _ = app.emit("job-output", OutputChunk { stream: "notice", text: format!("{warning}\n") });
    }

    phase(app, "Packing the project…");
    let excludes = spec.files.exclude.clone();
    let pack_root = root.clone();
    let archive = tauri::async_runtime::spawn_blocking(move || pack(&pack_root, &excludes))
        .await
        .context("packing")??;

    phase(app, format!("Connecting and uploading {}…", human_bytes(archive.len)));
    let key = load_or_create_key(&key_path(&state.home))?;
    let (log_path, log) = open_job_log(&state.home, mac, folder, &spec.job.argv)?;
    let mut stdout = EmitWriter::new(app.clone(), "stdout", log.clone());
    let mut stderr = EmitWriter::new(app.clone(), "stderr", log.clone());
    let started_phase = app.clone();
    let notice_app = app.clone();
    let notice_log = log.clone();
    let outcome = run_on_mac(
        &key,
        mac_net(&cloud, relay_only).await,
        resolved.addr,
        &spec,
        archive,
        &mut stdout,
        &mut stderr,
        async move {
            let _ = cancel.await;
            phase(&started_phase, if service { "Detaching…" } else { "Cancelling…" });
        },
        Some(&root),
        Os::of(resolved.kind),
        &RouteMemory::at(&state.home),
        move |text: &str| {
            let _ = writeln!(notice_log.lock().unwrap(), "\n{text}");
            let _ = notice_app.emit("job-output", OutputChunk { stream: "notice", text: format!("{text}\n") });
            phase(&notice_app, if text.starts_with("Auto-fix") { "Getting the project ready…" } else { "Switching route…" });
        },
    )
    .await;
    stdout.flush()?;
    stderr.flush()?;
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(e) => {
            let _ = writeln!(log.lock().unwrap(), "\nCould not finish the run: {e:#}");
            return Err(e);
        }
    };

    Ok(job_result(state, &outcome, &log, &log_path))
}

/// Records how a run ended in the timing log and the run's log file, for the window.
fn job_result(state: &AppState, outcome: &RunOutcome, log: &SharedLog, log_path: &Path) -> JobResult {
    let timing = outcome.timings.to_json(&outcome.job_id, &outcome.exit, outcome.usage.as_ref());
    append_timing(&state.home, &timing);
    let (kind, message) = match &outcome.exit {
        Exit::Code(0) => ("success", "Finished with exit code 0".to_string()),
        Exit::Code(c) => ("failure", format!("Finished with exit code {c}")),
        Exit::TimedOut => ("failure", "Timed out on the Mac".to_string()),
        Exit::Killed => ("failure", "Stopped on the Mac without an exit code".to_string()),
        Exit::Failed(r) => ("failure", format!("Could not run on the Mac: {r}")),
        Exit::Rejected(r) => ("rejected", format!("The Mac rejected the job: {r}")),
        Exit::Cancelled => ("cancelled", "Cancelled".to_string()),
        Exit::Detached => ("detached", "Still running on the Mac".to_string()),
    };
    let usage_text = outcome.usage.as_ref().map(JobUsage::summary);
    let _ = writeln!(
        log.lock().unwrap(),
        "\n{message}\nUsed on the Mac: {}\nJob {}: {timing}",
        usage_text.as_deref().unwrap_or("not reported"),
        outcome.job_id,
    );
    let t = &outcome.timings;
    JobResult {
        job_id: outcome.job_id.clone(),
        status: outcome.exit.status(),
        outcome: kind,
        message,
        usage: outcome.usage,
        usage_text,
        log_path: log_path.to_string_lossy().into_owned(),
        timings: TimingsView {
            connect_ms: t.connect.as_millis(),
            upload_ms: t.upload.as_millis(),
            start_ms: t.start.map(|d| d.as_millis()),
            first_log_ms: t.first_log.map(|d| d.as_millis()),
            total_ms: t.total.as_millis(),
            via_relay: t.via_relay,
            archive_bytes: t.archive_bytes,
        },
    }
}

/// The services this PC started on `mac`.
#[tauri::command]
async fn stop_job_service(state: State<'_, AppState>, mac: String, job_id: String) -> CmdResult<()> {
    let resolved = resolve_mac(&state.cloud(), &state.home, &mac).await.map_err(err_chain)?;
    let key = load_or_create_key(&key_path(&state.home)).map_err(err)?;
    stop_service(&key, mac_net(&state.cloud(), false).await, resolved.addr, &RouteMemory::at(&state.home), &job_id)
        .await
        .map_err(err_chain)
}

#[derive(Clone, Serialize)]
struct ForwardView {
    job_id: String,
    remote: u16,
    local: u16,
}

/// The services a Mac runs for this PC, as the forwarding task last heard them.
#[derive(Clone, Serialize)]
struct ServicesView {
    mac: String,
    services: Vec<ServiceInfo>,
}

/// Starts forwarding `mac`'s services' ports to this PC's localhost, replacing forwarding
/// to any other Mac. The window gets the open ports as `forwards` events and the running
/// services as `services` events; this task is the window's only source of either, so one
/// endpoint polls the Mac instead of a new one per check.
#[tauri::command]
async fn start_forwarding(app: AppHandle, state: State<'_, AppState>, mac: String) -> CmdResult<()> {
    if state.forwarding.lock().unwrap().as_ref().is_some_and(|(m, _)| *m == mac) {
        return Ok(());
    }
    stop_forwarding(app.clone(), state.clone());
    let resolved = resolve_mac(&state.cloud(), &state.home, &mac).await.map_err(err_chain)?;
    let key = load_or_create_key(&key_path(&state.home)).map_err(err)?;
    let (stop_tx, stop_rx) = oneshot::channel();
    *state.forwarding.lock().unwrap() = Some((mac.clone(), stop_tx));
    let memory = RouteMemory::at(&state.home);
    let net = mac_net(&state.cloud(), false).await;
    let forwards = state.forwards.clone();
    tauri::async_runtime::spawn(async move {
        let emit = |list: &Vec<Forwarded>| {
            let view: Vec<ForwardView> =
                list.iter().map(|f| ForwardView { job_id: f.job_id.clone(), remote: f.remote, local: f.local }).collect();
            let _ = app.emit("forwards", view);
        };
        let on_event = |event: ForwardEvent| {
            let mut list = forwards.lock().unwrap();
            match event {
                ForwardEvent::Opened(f) => list.push(f),
                ForwardEvent::Closed { job_id } => list.retain(|f| f.job_id != job_id),
                ForwardEvent::Services(services) => {
                    let _ = app.emit("services", ServicesView { mac: mac.clone(), services });
                    return;
                }
            }
            emit(&list);
        };
        let cancel = async {
            let _ = stop_rx.await;
        };
        if let Err(e) = forward_services(&key, net, resolved.addr, &memory, on_event, cancel).await {
            eprintln!("port forwarding ended: {e:#}");
        }
        forwards.lock().unwrap().clear();
        emit(&Vec::new());
        // Ended by itself (not replaced or stopped): let the next start_forwarding begin again.
        let state = app.state::<AppState>();
        let mut forwarding = state.forwarding.lock().unwrap();
        if forwarding.as_ref().is_some_and(|(m, stop)| *m == mac && stop.is_closed()) {
            *forwarding = None;
        }
    });
    Ok(())
}

#[tauri::command]
fn stop_forwarding(app: AppHandle, state: State<'_, AppState>) {
    if let Some((_, stop)) = state.forwarding.lock().unwrap().take() {
        let _ = stop.send(());
    }
    state.forwards.lock().unwrap().clear();
    let _ = app.emit("forwards", Vec::<ForwardView>::new());
}

/// Watches a running service in the output pane, like a run; Cancel detaches.
#[tauri::command]
async fn attach_job_service(app: AppHandle, state: State<'_, AppState>, mac: String, job_id: String) -> CmdResult<JobResult> {
    let cancel = claim_job(&state)?;
    let result = async {
        phase(&app, format!("Attaching to {job_id}…"));
        let resolved = resolve_mac(&state.cloud(), &state.home, &mac).await?;
        let key = load_or_create_key(&key_path(&state.home))?;
        let (log_path, log) = open_job_log(&state.home, &mac, "(attached)", std::slice::from_ref(&job_id))?;
        let mut stdout = EmitWriter::new(app.clone(), "stdout", log.clone());
        let mut stderr = EmitWriter::new(app.clone(), "stderr", log.clone());
        let detach_app = app.clone();
        let outcome = attach_service(
            &key,
            mac_net(&state.cloud(), false).await,
            resolved.addr,
            &RouteMemory::at(&state.home),
            &job_id,
            &mut stdout,
            &mut stderr,
            async move {
                let _ = cancel.await;
                phase(&detach_app, "Detaching…");
            },
        )
        .await?;
        stdout.flush()?;
        stderr.flush()?;
        anyhow::Ok(job_result(&state, &outcome, &log, &log_path))
    }
    .await;
    state.job.lock().unwrap().take();
    result.map_err(err_chain)
}

#[tauri::command]
fn cancel_job(state: State<'_, AppState>) {
    if let Some(cancel) = state.job.lock().unwrap().take() {
        let _ = cancel.send(());
    }
}

#[derive(Serialize)]
struct UpdateInfo {
    current: String,
    /// The newer version, or `None` when this one is the latest.
    available: Option<String>,
}

#[tauri::command]
async fn check_update(app: AppHandle) -> CmdResult<UpdateInfo> {
    let update = app.updater().map_err(err)?.check().await.map_err(err)?;
    Ok(UpdateInfo {
        current: app.package_info().version.to_string(),
        available: update.map(|u| u.version),
    })
}

/// Downloads, verifies and installs the latest version, then restarts into it. On Windows
/// the installer closes the app itself.
#[tauri::command]
async fn install_update(app: AppHandle, state: State<'_, AppState>, lend: State<'_, LendState>) -> CmdResult<()> {
    if state.job.lock().unwrap().is_some() {
        return Err("A job is running. Update when it finishes.".into());
    }
    if lend.job_running() {
        return Err("Another device's job is running here. Update when it finishes; restarting now would stop it.".into());
    }
    // On Windows install() starts the installer and exits the process at once. Closing the
    // window and web view first lets the app go quickly, before the installer looks for it.
    let cleanup = app.clone();
    let updater = app.updater_builder().on_before_exit(move || cleanup.cleanup_before_exit()).build().map_err(err)?;
    let Some(update) = updater.check().await.map_err(err)? else {
        return Err("Already up to date.".into());
    };
    log(format_args!("installing update {}", update.version));
    let bytes = download_update(&app, &update).await?;
    lend.quitting.store(true, Ordering::Relaxed);
    update.install(bytes).map_err(err)?;
    restart_app(&app);
    Ok(())
}

/// Starts the app again. On a Mac it opens again only once this process has exited:
/// Tauri's own restart opens the new copy while this one is still shutting down, the two
/// then overlap on the cloud's port and WebKit's storage, and after an update the new
/// window stayed blank.
fn restart_app(app: &AppHandle) {
    app.state::<LendState>().quitting.store(true, Ordering::Relaxed);
    #[cfg(target_os = "macos")]
    match relaunch_after_exit() {
        Ok(()) => app.exit(0),
        Err(e) => log(format_args!("could not restart: {e}")),
    }
    #[cfg(not(target_os = "macos"))]
    app.restart();
}

/// The app was called Borrowed Compute (and Borrowed Compute Agent on a Mac) before it was
/// Sidle. Finder and the Dock show the file's name, so a copy that still has an old one is
/// renamed and opened again; true when this process should end for that. A copy that cannot
/// be renamed, or with a Sidle already beside it, just runs under the name it has.
#[cfg(target_os = "macos")]
fn take_new_name() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let Some((old, new)) = exe.ancestors().nth(3).and_then(|b| Some((b, renamed_bundle(b)?))) else { return false };
    std::fs::rename(old, &new).is_ok() && open_after_exit(&new).is_ok()
}

/// Where the app at `bundle` belongs, when it has an old name and the new one is free.
#[cfg(target_os = "macos")]
fn renamed_bundle(bundle: &Path) -> Option<PathBuf> {
    let name = bundle.file_name()?.to_str()?;
    let new = bundle.with_file_name("Sidle.app");
    (matches!(name, "Borrowed Compute.app" | "Borrowed Compute Agent.app") && !new.exists()).then_some(new)
}

/// Opens the app again once this process has exited.
#[cfg(target_os = "macos")]
fn relaunch_after_exit() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    open_after_exit(exe.ancestors().nth(3).ok_or_else(|| std::io::Error::other("not inside an app bundle"))?)
}

/// Opens the app at `bundle` once this process has exited, killing it if it has not after
/// 20 seconds, so a hung exit never leaves the device without its agent. macOS keeps the
/// icon it drew for an app until told the app changed, so it is told first.
#[cfg(target_os = "macos")]
fn open_after_exit(bundle: &Path) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    std::process::Command::new("/bin/sh")
        .args([
            "-c",
            "i=0; while kill -0 \"$1\" 2>/dev/null; do i=$((i+1)); [ $i -gt 100 ] && kill -9 \"$1\"; sleep 0.2; done; \
             /usr/bin/touch \"$2\"; \
             /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f \"$2\"; \
             exec /usr/bin/open -n \"$2\"",
            "relaunch",
        ])
        .arg(std::process::id().to_string())
        .arg(bundle)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()?;
    Ok(())
}

/// Download attempts before an update gives up. Release downloads come from GitHub's file
/// host, which can be slow and drop connections partway.
const UPDATE_ATTEMPTS: u32 = 4;

/// A download that receives nothing for this long counts as dropped and starts again.
const UPDATE_STALL: std::time::Duration = std::time::Duration::from_secs(45);

/// Sent to the window as `update-progress` while an update downloads.
#[derive(Clone, Serialize)]
struct UpdateProgress {
    attempt: u32,
    attempts: u32,
    downloaded: u64,
    total: Option<u64>,
}

/// Downloads and verifies `update`, starting again after a dropped or stalled connection.
/// A bad signature is not retried.
async fn download_update(app: &AppHandle, update: &tauri_plugin_updater::Update) -> Result<Vec<u8>, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;
    let mut last_error = String::new();
    for attempt in 1..=UPDATE_ATTEMPTS {
        if attempt > 1 {
            tokio::time::sleep(std::time::Duration::from_secs(2 << attempt)).await;
        }
        let downloaded = AtomicU64::new(0);
        let last_chunk = StdMutex::new(Instant::now());
        let last_emit = StdMutex::new(Instant::now());
        let on_chunk = |len: usize, total: Option<u64>| {
            let done = downloaded.fetch_add(len as u64, Ordering::Relaxed) + len as u64;
            *last_chunk.lock().unwrap() = Instant::now();
            let mut emitted = last_emit.lock().unwrap();
            // A few updates a second is plenty for a progress bar.
            if emitted.elapsed().as_millis() >= 200 || Some(done) == total {
                *emitted = Instant::now();
                let _ = app.emit("update-progress", UpdateProgress { attempt, attempts: UPDATE_ATTEMPTS, downloaded: done, total });
            }
        };
        let stalled = async {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                if last_chunk.lock().unwrap().elapsed() > UPDATE_STALL {
                    return;
                }
            }
        };
        let _ = app.emit("update-progress", UpdateProgress { attempt, attempts: UPDATE_ATTEMPTS, downloaded: 0, total: None });
        tokio::select! {
            result = update.download(on_chunk, || {}) => match result {
                Ok(bytes) => return Ok(bytes),
                Err(e @ (tauri_plugin_updater::Error::Reqwest(_) | tauri_plugin_updater::Error::Network(_))) => {
                    last_error = e.to_string();
                }
                Err(e) => return Err(e.to_string()),
            },
            _ = stalled => last_error = format!("nothing arrived for {} seconds", UPDATE_STALL.as_secs()),
        }
        eprintln!("update download attempt {attempt} failed: {last_error}");
    }
    Err(format!("the download failed {UPDATE_ATTEMPTS} times (last: {last_error}). Check your connection and try again."))
}

/// Opens a run's log. Only files in the logs folder can be opened this way.
#[tauri::command]
fn open_log(app: AppHandle, state: State<'_, AppState>, path: String) -> CmdResult<()> {
    let path = PathBuf::from(path);
    if path.parent() != Some(logs_dir(&state.home).as_path()) {
        return Err("not a job log".into());
    }
    app.opener().open_path(path.to_string_lossy(), None::<&str>).map_err(err)
}

#[tauri::command]
fn open_url(app: AppHandle, url: String) -> CmdResult<()> {
    // Forwarded services are plain http on this PC's own localhost.
    if !url.starts_with("https://") && !url.starts_with("http://localhost:") {
        return Err("only https links and forwarded services can be opened".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(err)
}

fn human_bytes(n: u64) -> String {
    match n {
        n if n < 1 << 10 => format!("{n} B"),
        n if n < 1 << 20 => format!("{:.1} KB", n as f64 / 1024.0),
        n if n < 1 << 30 => format!("{:.1} MB", n as f64 / (1 << 20) as f64),
        n => format!("{:.2} GB", n as f64 / (1 << 30) as f64),
    }
}

/// Sends job output to the window as text. Holds back an incomplete UTF-8 sequence at
/// the end of a chunk until the rest arrives, so characters are never split.
struct EmitWriter {
    app: AppHandle,
    stream: &'static str,
    pending: Vec<u8>,
    /// The run's log file, shared by stdout and stderr so it keeps their order.
    log: SharedLog,
}

impl EmitWriter {
    fn new(app: AppHandle, stream: &'static str, log: SharedLog) -> Self {
        EmitWriter { app, stream, pending: Vec::new(), log }
    }

    fn emit(&self, text: String) {
        if !text.is_empty() {
            let _ = self.app.emit("job-output", OutputChunk { stream: self.stream, text });
        }
    }
}

impl Write for EmitWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // A full disk must not stop the job's output reaching the window.
        let _ = self.log.lock().unwrap().write_all(buf);
        self.pending.extend_from_slice(buf);
        let valid = match std::str::from_utf8(&self.pending) {
            Ok(_) => self.pending.len(),
            // An incomplete sequence at the end: wait for more bytes.
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            // Invalid bytes: show them as replacement characters now.
            Err(_) => self.pending.len(),
        };
        let ready: Vec<u8> = self.pending.drain(..valid).collect();
        self.emit(String::from_utf8_lossy(&ready).into_owned());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let rest = std::mem::take(&mut self.pending);
        self.emit(String::from_utf8_lossy(&rest).into_owned());
        Ok(())
    }
}

/// One home per device, so lending and using share one key, one session and one account:
/// on a Mac the folder the Mac app used, elsewhere the PC app's, which `sidle` shares. Each
/// device keeps what it had before the two apps merged.
fn device_home() -> PathBuf {
    let home = if cfg!(target_os = "macos") {
        bc_net::home_dir().map(|root| root.join("agent"))
    } else {
        client_home()
    };
    home.expect("config directory")
}

/// Where the account's cloud keeps its database when it lives on this device.
fn cloud_dir(home: &Path) -> PathBuf {
    home.parent().unwrap_or(home).join("cloud")
}

/// Hides the app from the Dock or taskbar and shows the menu-bar or tray icon, so it keeps
/// lending with nothing on screen.
fn go_to_background(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_visible(true);
    }
    log("quit while Run in background is on: still lending");
}

fn come_to_foreground(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_visible(false);
    }
    show_window(app);
}

fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Run in background is on and nothing asked for a real exit.
fn stays_in_background(app: &AppHandle) -> bool {
    let lend = app.state::<LendState>();
    lend.run_in_background.load(Ordering::Relaxed) && !lend.quitting.load(Ordering::Relaxed)
}

/// The app's configuration and window files, which may be built in only once.
fn context() -> tauri::Context {
    tauri::generate_context!()
}

fn main() {
    // An update replaces the app where it is, under the name it was installed with.
    #[cfg(target_os = "macos")]
    if take_new_name() {
        return;
    }
    // This program also runs as a relay inside a job's AppContainer and as the elevated
    // one-time setup on Windows.
    #[cfg(windows)]
    if let Some(code) = bc_agent::sandbox_windows::helper_main() {
        std::process::exit(code);
    }
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--bc-read") {
        return reader::read_and_print(args.collect());
    }
    // Keys and the session token belong in the OS keychain, not in files.
    bc_net::use_keychain();
    let home = device_home();
    let lend = LendState::new(&home);
    if let Err(e) = lend.logs.capture_stderr() {
        eprintln!("could not open agent.log: {e}");
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState { home: home.clone(), job: StdMutex::new(None), forwarding: StdMutex::new(None), forwards: Arc::default(), nearby: Arc::default() })
        .manage(lend)
        .manage(mesh::MeshState::default())
        .manage(crab::CrabState::default())
        .manage(agent::AgentState::default())
        .setup(move |app| {
            // The app's version comes from tauri.conf.json, which CI sets for each release;
            // the crate version stays 0.1.0.
            log(format_args!("Sidle {} starting", app.package_info().version));
            let list = app.state::<AppState>().nearby.clone();
            watch_nearby(app.handle().clone(), home.clone(), list);
            agent::watch_reminders(app.handle().clone(), home.clone());

            let open = MenuItem::with_id(app, "open", "Open Sidle", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit (stops lending)", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            let tray = TrayIconBuilder::with_id("main")
                .icon(tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?)
                .icon_as_template(true)
                .tooltip("Sidle")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => come_to_foreground(app),
                    "quit" => {
                        app.state::<LendState>().quitting.store(true, Ordering::Relaxed);
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        come_to_foreground(tray.app_handle());
                    }
                })
                .build(app)?;
            // The tray icon is only for when the app runs in the background.
            tray.set_visible(false)?;

            #[cfg(target_os = "macos")]
            {
                let handle = app.handle().clone();
                quit_guard::install(move || {
                    let stay = stays_in_background(&handle);
                    if stay {
                        go_to_background(&handle);
                    }
                    !stay
                });
            }

            let lend = app.state::<LendState>();
            if lend.host.lock().unwrap().hosting {
                lend::start_cloud(app.handle(), cloud_dir(&home));
            }
            if lend.host.lock().unwrap().hosting || load_session(&home).is_some() {
                lend::start(app.handle());
            }
            show_window(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            // As in other Mac apps, closing the window leaves the app running in the Dock.
            #[cfg(target_os = "macos")]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (window, event);
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            get_account,
            login,
            providers,
            logout,
            list_devices,
            request_pairing,
            wait_pairing,
            choose_mac,
            pick_folder,
            project_info,
            run_steps,
            run_job,
            cancel_job,
            stop_job_service,
            attach_job_service,
            start_forwarding,
            stop_forwarding,
            open_log,
            check_update,
            install_update,
            open_url,
            test_cloud_url,
            set_cloud_url,
            join_mac,
            leave_mac,
            nearby_devices,
            crab::crab_model,
            crab::crab_read,
            crab_size::crab_size,
            mesh::mesh_devices,
            mesh::mesh_plan,
            mesh::mesh_status,
            mesh::mesh_start,
            mesh::mesh_stop,
            mesh::hf_account,
            mesh::hf_connect,
            mesh::hf_disconnect,
            mesh::hf_search,
            agent::agent_new,
            agent::agent_send,
            agent::agent_approve,
            agent::agent_stop,
            agent::agent_conversations,
            agent::agent_open,
            agent::agent_delete,
            agent::agent_detach_folder,
            agent::memory_get,
            agent::memory_set,
            agent::agent_model,
            agent::model_server_get,
            agent::model_server_set,
            agent::mcp_get,
            agent::mcp_set,
            mesh::mesh_hosted,
            lend::keep_account_here,
            lend::set_lending,
            lend::list_pairings,
            lend::approve,
            lend::unpair,
            lend::list_services,
            lend::stop_service,
            lend::guests,
            lend::set_sharing,
            lend::set_guest_mesh,
            lend::create_invite,
            lend::delete_invite,
            lend::approve_guest,
            lend::remove_guest,
            lend::recent_jobs,
            lend::cpu_load,
            lend::open_logs,
            lend::get_settings,
            lend::set_run_in_background
        ])
        .build(context())
        .expect("error while building Sidle")
        .run(|app, event| match event {
            RunEvent::ExitRequested { api, .. } if stays_in_background(app) => {
                api.prevent_exit();
                go_to_background(app);
            }
            // Clicking the Dock icon brings back the window.
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => come_to_foreground(app),
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn only_a_copy_with_an_old_name_takes_the_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        assert_eq!(renamed_bundle(&at("Borrowed Compute.app")), Some(at("Sidle.app")));
        assert_eq!(renamed_bundle(&at("Borrowed Compute Agent.app")), Some(at("Sidle.app")));
        // Its own name, one the owner chose, and a development build outside a bundle.
        assert_eq!(renamed_bundle(&at("Sidle.app")), None);
        assert_eq!(renamed_bundle(&at("My tools.app")), None);
        assert_eq!(renamed_bundle(&at("target")), None);
        std::fs::create_dir(at("Sidle.app")).unwrap();
        assert_eq!(renamed_bundle(&at("Borrowed Compute.app")), None, "never over another copy");
    }

    #[test]
    fn join_command_round_trips_through_split() {
        for argv in [
            vec!["cargo", "test"],
            vec!["sh", "-c", "echo hi; exit 3"],
            vec!["python", "scripts\\run.py", ""],
            vec!["echo", "say \"hi\""],
        ] {
            let argv: Vec<String> = argv.into_iter().map(String::from).collect();
            assert_eq!(split_command(&join_command(&argv)).unwrap(), argv);
        }
    }

    #[test]
    fn prunes_oldest_job_logs() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..MAX_JOB_LOGS + 5 {
            std::fs::write(dir.path().join(format!("job-{i:04}.log")), "").unwrap();
        }
        std::fs::write(dir.path().join("other.txt"), "").unwrap();
        prune_job_logs(dir.path());
        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        // Room for the run about to start.
        assert_eq!(left.len(), MAX_JOB_LOGS);
        assert_eq!(left[0], "job-0006.log");
        assert!(left.contains(&"other.txt".to_string()));
    }

    #[test]
    fn human_bytes_units() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2.0 KB");
        assert_eq!(human_bytes(5 << 20), "5.0 MB");
    }
}
