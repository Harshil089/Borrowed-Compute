//! Spawning, streaming, cancellation and ingest (PART 2.6, PART 3): the child runs
//! in a temp dir with a scrubbed environment and rlimits, stdout and stderr are read
//! on separate tasks with independent byte caps, and a cancelled or over-deadline
//! run is killed (SIGTERM, 2 s grace, SIGKILL) with its partial output still
//! ingested — a killed nuclei run's partial JSONL is valid evidence.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::error::{Error, Result};

use super::manifest::Manifest;
use super::parse;
use super::sandbox;
use super::{Observation, Sink};

/// Byte cap on a child's stdout. Beyond it the stream is truncated and the artifact
/// is marked (`truncated`), never grown without bound (§0.5.2).
pub const STDOUT_CAP: usize = 8 * 1024 * 1024;
/// Byte cap on a child's stderr, independently of stdout.
pub const STDERR_CAP: usize = 1 * 1024 * 1024;
/// Grace between SIGTERM and SIGKILL on cancel or deadline (§2.6). POSIX only:
/// the Windows variant of `terminate` kills directly, with no grace window.
#[cfg(unix)]
pub const KILL_GRACE: Duration = Duration::from_secs(2);
/// Default deadline when a job sets none.
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(300);

/// One run request: a scoped argv built from the manifest's `arg_map`, a deadline
/// and a cancellation flag. No shell string ever (§0.5.1).
#[derive(Debug, Clone)]
pub struct Job {
    /// The target the tool points at.
    pub target: String,
    /// Values for `arg_map` roles: `severity`, `type`, `param`, …
    pub args: BTreeMap<String, String>,
    /// The rate the budget bucket grants, fed via the manifest's `rate_flag` (§2.5).
    pub rate: Option<u32>,
    /// The concurrency the harness grants. Tools that do not own their parallelism
    /// are capped at 1 (§2.5).
    pub concurrency: Option<u32>,
    /// The deadline in seconds; [`DEFAULT_DEADLINE`] when unset.
    pub timeout: Option<u64>,
    /// Set by the harness on halt or cancel; the watchdog turns it into the kill.
    pub cancel: Arc<AtomicBool>,
}

impl Job {
    /// A job for one target with no extra args, no rate, the default deadline and a
    /// fresh cancel flag.
    pub fn new(target: impl Into<String>) -> Self {
        Self {
            target: target.into(),
            args: BTreeMap::new(),
            rate: None,
            concurrency: None,
            timeout: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// The outcome of one run: whether it completed, whether it was killed with its
/// partial output ingested, and the ingest counts.
#[derive(Debug, Clone, Default)]
pub struct ToolOutcome {
    /// The child exited 0 within the deadline.
    pub ok: bool,
    /// The watchdog killed the child (cancel or deadline); the partial output was
    /// still parsed and emitted (§2.6).
    pub partial: bool,
    /// Observations emitted into the sink.
    pub records: usize,
    /// Malformed lines the parser skipped (counted, never silent — PART 5).
    pub skipped: usize,
    /// stdout or stderr hit its byte cap.
    pub truncated: bool,
    /// The child's exit code, when it exited.
    pub exit_code: Option<i32>,
    /// Whether bubblewrap wrapped the child (PART 3; false is degradation, not
    /// failure — the run still happened).
    pub sandboxed: bool,
}

/// A temp dir the layer owns for one run: cwd, `HOME` and `TMPDIR`. Removed on drop.
struct SandboxDir {
    path: PathBuf,
}

impl SandboxDir {
    fn new() -> Result<Self> {
        let base = std::env::temp_dir().join(format!("bc-tools-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&base).map_err(|e| Error::data("sandbox dir", e.to_string()))?;
        Ok(Self { path: base })
    }
}

impl Drop for SandboxDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Builds the child argv from the manifest and the job: always `Vec<OsString>`,
/// placeholders expanded, never a shell string (§0.5.1).
pub fn build_argv(manifest: &Manifest, binary: &str, job: &Job) -> Vec<OsString> {
    let values: BTreeMap<String, String> = job.args.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let mut argv: Vec<OsString> = Vec::new();
    argv.push(OsString::from(binary));
    let mut roles: Vec<&String> = manifest.arg_map.keys().collect();
    roles.sort();
    for role in roles {
        // The target role always fires; other roles fire when the job carries them.
        if role != "target" && !job.args.contains_key(role) {
            continue;
        }
        let mut vals = values.clone();
        if role == "target" {
            vals.insert("target".into(), job.target.clone());
        }
        for piece in manifest.expand(role, &vals) {
            argv.push(OsString::from(piece));
        }
    }
    if let Some(flag) = manifest.rate_flag.as_ref().filter(|_| job.rate.is_some()) {
        let rate = job.rate.map(|r| r.to_string()).unwrap_or_default();
        for piece in flag {
            argv.push(OsString::from(piece.replace("{rate}", &rate)));
        }
    }
    if let Some(flag) = manifest.concurrency_flag.as_ref() {
        // Tools that own their parallelism keep the granted concurrency; the rest
        // are forced to 1 and the harness parallelizes itself (§2.5).
        let conc = if manifest.owns_parallelism { job.concurrency.unwrap_or(1) } else { 1 };
        for piece in flag {
            argv.push(OsString::from(piece.replace("{concurrency}", &conc.to_string())));
        }
    }
    if let Some(flag) = manifest.timeout_flag.as_ref() {
        let secs = job.timeout.unwrap_or_else(|| DEFAULT_DEADLINE.as_secs());
        for piece in flag {
            argv.push(OsString::from(piece.replace("{timeout}", &secs.to_string())));
        }
    }
    argv
}

/// Runs the child, streams and ingests. Exposed on the [`ToolAdapter`] trait; the
/// generic [`super::adapters::BinaryAdapter`] delegates here.
pub async fn run_with(manifest: &Manifest, binary: &str, job: &Job, sink: &mut dyn Sink) -> Result<ToolOutcome> {
    let sandbox_dir = SandboxDir::new()?;
    let mut argv = build_argv(manifest, binary, job);
    let sandboxed = sandbox::wrap(&mut argv, &sandbox_dir.path);

    let mut cmd = tokio::process::Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(&sandbox_dir.path)
        .env_clear()
        .envs(sandbox::scrub_env(&std::env::vars_os().collect::<Vec<_>>(), &sandbox_dir.path))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    bc_harbor_sys::apply_rlimits(&mut cmd);

    let mut child = cmd.spawn().map_err(|e| Error::data("spawn", format!("{}: {e}", argv[0].to_string_lossy())))?;

    // Separate readers with independent caps: neither stream can starve the other
    // or grow without bound (§0.5.2, PART 3).
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let stdout_task = tokio::spawn(read_bounded(stdout, STDOUT_CAP));
    let stderr_task = tokio::spawn(read_bounded(stderr, STDERR_CAP));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(job.timeout.unwrap_or_else(|| DEFAULT_DEADLINE.as_secs()));
    let mut partial = false;
    let mut exit_code = None;
    loop {
        if job.cancel.load(Ordering::Relaxed) {
            partial = true;
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            partial = true;
            break;
        }
        if let Ok(Some(status)) = child.try_wait() {
            exit_code = status.code();
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    if partial {
        // SIGTERM, 2 s grace, SIGKILL (§2.6); the readers drain whatever arrived.
        terminate(&mut child).await;
    }

    let (stdout_res, stderr_res) = tokio::join!(stdout_task, stderr_task);
    let stdout_res = stdout_res.unwrap_or_else(|_| (Vec::new(), true));
    let stderr_res = stderr_res.unwrap_or_else(|_| (Vec::new(), true));
    let stdout_trunc = stdout_res.1;
    let truncated = stdout_trunc || stderr_res.1;
    let text = String::from_utf8_lossy(&stdout_res.0).into_owned();

    // Ingest: hash the raw transcript, parse defensively, emit every observation.
    // A killed run's partial output is valid evidence and goes through the same
    // path (§2.6).
    let raw_ref = format!("blake3:{}", blake3::hash(text.as_bytes()));
    let (observations, skipped, capped) = parse::parse_for(manifest, &text, &job.target, &raw_ref);
    let truncated = truncated || capped;
    let mut records = 0usize;
    for obs in &observations {
        sink.emit(obs.clone()).await?;
        records += 1;
    }

    Ok(ToolOutcome {
        ok: !partial && exit_code == Some(0),
        partial,
        records,
        skipped,
        truncated,
        exit_code,
        sandboxed,
    })
}

/// Kills the child: SIGTERM, [`KILL_GRACE`] of grace, then SIGKILL. The readers
/// drain the pipes afterwards, so partial output survives. On Windows there are
/// no signals: the `not(unix)` variant below kills immediately
/// (`start_kill`, TerminateProcess), with no grace window.
#[cfg(unix)]
async fn terminate(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        bc_harbor_sys::sigterm(pid);
    }
    let start = tokio::time::Instant::now();
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        if start.elapsed() >= KILL_GRACE {
            child.start_kill().ok();
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(not(unix))]
async fn terminate(child: &mut tokio::process::Child) {
    child.start_kill().ok();
}

/// Reads a pipe to EOF with a byte cap: returns the bytes and whether the cap cut
/// the stream. Bounded by construction (§0.5.2).
async fn read_bounded<R>(reader: R, cap: usize) -> (Vec<u8>, bool)
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut out: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut truncated = false;
    let mut reader = reader;
    loop {
        let n = match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        let room = cap.saturating_sub(out.len());
        if room == 0 {
            truncated = true;
            continue;
        }
        out.extend_from_slice(&chunk[..n.min(room)]);
        if out.len() == cap {
            truncated = true;
        }
    }
    (out, truncated)
}

/// Emits nothing: a sink for callers that only want the counts.
pub struct NullSink;

#[async_trait::async_trait]
impl Sink for NullSink {
    async fn emit(&mut self, _observation: Observation) -> Result<()> {
        Ok(())
    }
}