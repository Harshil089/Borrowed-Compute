//! The channel (HARBOR POST PART 2 §2.2): one trait over one execution primitive, and a
//! decorator stack that enforces the operating contract around it —
//!
//! ```text
//! PEgate → Budget → NonceFramer → IdempotencyGuard → RedactingAudit → channel impl
//! ```
//!
//! The bottom of the stack is a [`Framed`] bridge over a [`Primitive`] (the raw wire:
//! send one payload, get one response). Seven named implementations sit on that bridge —
//! [`SstiExec`], [`DeserExec`], [`CmdInjectExec`], [`UploadExec`], [`SsrfToService`],
//! [`FileWriteExec`], [`EvalExec`] — each declaring its dialect and its native caps.
//!
//! Everything above the bridge is a decorator implementing the same [`Channel`] trait:
//! [`PeGate`] refuses commands past the ceiling, [`BudgetGate`] refuses past the command
//! budget, [`NonceFramer`] frames and slices, [`IdempotencyGuard`](crate::harbor_post::idempotency::Wrapped)
//! replays tagged commands, and [`RedactingAudit`] stores the wire traffic in the CAS and
//! appends one audit line per command.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::cas::{Cas, EvidenceKind};
use crate::error::{Error, Result};
use crate::finding::Primitive as FindingPrimitive;
pub use crate::harbor_post::dialect::Dialect;
use crate::harbor_post::frame::{self, Nonce};
use crate::harbor_post::idempotency;
use crate::harbor_post::negotiate::{self, Axis};
use crate::harbor_post::pe::{admits, PeClass, PostBudget};

// The seven named channel types differ only in their seeds and their docs; each
// implements `Channel` by forwarding to its inner `Framed` field — the forwarding is
// written per type, because an `#[async_trait]` on the `impl` block does not reach items
// produced inside a `macro_rules!` expansion.

pub mod cmdinject;
pub mod deser;
pub mod eval;
pub mod filewrite;
pub mod ssrf;
pub mod ssti;
pub mod upload;

pub use cmdinject::CmdInjectExec;
pub use deser::DeserExec;
pub use eval::EvalExec;
pub use filewrite::FileWriteExec;
pub use ssrf::SsrfToService;
pub use ssti::SstiExec;
pub use upload::UploadExec;

/// The default output ceiling per response: 64 KiB, the blind-mode round-trip size.
pub const DEFAULT_MAX_OUTPUT: usize = 64 * 1024;

/// The capabilities a channel proved (PART 3 §3.2). Filled by negotiation; every axis
/// the probe did not prove stays `false` — the harness never assumes more than it measured.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Caps {
    /// The primitive echoes stdout back.
    pub echo: bool,
    /// The primitive surfaces stderr.
    pub stderr: bool,
    /// The primitive surfaces the exit code.
    pub exit_code: bool,
    /// The primitive answers `pwd`.
    pub cwd: bool,
    /// The primitive completes a bounded sleep.
    pub timeout: bool,
    /// The primitive can read a file.
    pub file_read: bool,
    /// The primitive can write a file.
    pub file_write: bool,
    /// The primitive round-trips non-ASCII bytes.
    pub binary_safe: bool,
    /// The output ceiling in force (bytes).
    pub max_output: usize,
    /// The dialect the channel speaks.
    pub dialect: Dialect,
    /// The user the identity stage proved, empty until then.
    pub user: String,
}

impl Caps {
    /// The minimal caps: every axis false, the dialect set. Negotiation lifts them.
    #[must_use]
    pub fn minimal(dialect: Dialect) -> Self {
        Self { echo: false, stderr: false, exit_code: false, cwd: false, timeout: false, file_read: false, file_write: false, binary_safe: false, max_output: DEFAULT_MAX_OUTPUT, dialect, user: String::new() }
    }
}

/// One command the harness sends: the text, the safety class it declares, and an
/// optional idempotence tag (PART 3 §3.4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Command {
    /// The command text, unframed.
    pub text: String,
    /// The safety class the caller declares (PART 3 §3.1).
    pub pe: PeClass,
    /// The idempotence tag; a repeated tag replays the recorded result.
    #[serde(default)]
    pub tag: Option<String>,
}

impl Command {
    /// A PE1 command, untagged.
    #[must_use]
    pub fn read_only(text: impl Into<String>) -> Self {
        Self { text: text.into(), pe: PeClass::Pe1, tag: None }
    }
}

/// One response, as the primitive returned it: stdout, optional stderr, optional exit
/// code. The framing layer slices `stdout` between the nonce markers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawResponse {
    /// The response body as text.
    pub stdout: String,
    /// The stderr stream, when the primitive surfaces one.
    pub stderr: Option<String>,
    /// The exit code, when the primitive surfaces one.
    pub exit_code: Option<i32>,
}

/// The raw wire beneath a channel: send one framed payload, get one response. The
/// transport plumbing (HTTP, a queue, a metadata service) implements this; the channels
/// and decorators above never see it.
#[async_trait]
pub trait Primitive: Send + Sync {
    /// Sends one wire payload and returns the raw response.
    async fn send(&self, wire: &str) -> Result<RawResponse>;
}

/// One execution primitive, framed, budgeted, audited: the contract every channel and
/// every decorator implements (PART 2 §2.2).
#[async_trait]
pub trait Channel: Send + Sync {
    /// The dialect the channel speaks.
    fn dialect(&self) -> Dialect;

    /// Probes the primitive along every axis and returns the proved capabilities.
    /// Fails closed when the echo probe fails: a channel that cannot echo is down.
    async fn negotiate(&mut self) -> Result<Caps>;

    /// Runs one command and returns its response.
    async fn exec(&self, cmd: &Command) -> Result<ExecResult>;
}

/// One command's result, after framing, redaction and truncation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecResult {
    /// The sliced output between the nonce markers.
    pub stdout: String,
    /// The stderr stream, when the channel proved the axis.
    pub stderr: Option<String>,
    /// The exit code, when the channel proved the axis.
    pub exit_code: Option<i32>,
    /// True when `stdout` was cut at the output ceiling.
    pub truncated: bool,
    /// Anomalies the framing layer saw (PART 4 §4.1).
    pub anomalies: Vec<String>,
    /// Wall time in milliseconds.
    pub wall_ms: u64,
}

/// The bridge: a named channel over one primitive. `seeds` pre-fills the capabilities
/// the primitive kind claims natively; negotiation overwrites every axis it probes.
pub struct Framed {
    /// The wire beneath.
    pub primitive: Arc<dyn Primitive>,
    /// The dialect spoken.
    pub dialect: Dialect,
    /// The native claims, pre-filled before negotiation.
    pub seeds: Caps,
}

impl Framed {
    /// A bridge over `primitive`, speaking `dialect`, seeded with `seeds`.
    #[must_use]
    pub fn new(primitive: Arc<dyn Primitive>, dialect: Dialect, seeds: Caps) -> Self {
        Self { primitive, dialect, seeds }
    }
}

#[async_trait]
impl Channel for Framed {
    fn dialect(&self) -> Dialect {
        self.dialect
    }

    async fn negotiate(&mut self) -> Result<Caps> {
        let mut caps = self.seeds.clone();
        for axis in Axis::ALL {
            let wire = negotiate::probe(axis, self.dialect);
            match self.primitive.send(&wire).await {
                Ok(resp) => {
                    let proved = negotiate::saw(axis, &resp.stdout, resp.stderr.as_deref(), resp.exit_code);
                    negotiate::apply(&mut caps, axis, proved);
                }
                Err(_) => negotiate::apply(&mut caps, axis, false),
            }
        }
        if !caps.echo {
            return Err(Error::Transport { name: self.dialect.to_string(), reason: "echo probe failed; channel down".into() });
        }
        Ok(caps)
    }

    async fn exec(&self, cmd: &Command) -> Result<ExecResult> {
        let resp = self.primitive.send(&cmd.text).await?;
        Ok(ExecResult { stdout: resp.stdout, stderr: resp.stderr, exit_code: resp.exit_code, truncated: false, anomalies: Vec::new(), wall_ms: 0 })
    }
}

/// Builds the named channel for `primitive`: the dialect is parsed from the primitive's
/// declaration (an unknown dialect fails closed), and the seeds are the kind's native
/// claims.
pub fn channel_for(primitive: &FindingPrimitive, wire: Arc<dyn Primitive>) -> Result<Box<dyn Channel>> {
    let dialect = Dialect::parse(primitive.dialect())?;
    let seeds = Caps::minimal(dialect);
    let framed = Framed::new(wire, dialect, seeds);
    Ok(match primitive {
        FindingPrimitive::Ssti { .. } => Box::new(SstiExec { inner: framed }),
        FindingPrimitive::Deser { .. } => Box::new(DeserExec { inner: framed }),
        FindingPrimitive::CmdInject { .. } => Box::new(CmdInjectExec { inner: framed }),
        FindingPrimitive::Upload { .. } => Box::new(UploadExec { inner: framed }),
        FindingPrimitive::Ssrf { .. } => Box::new(SsrfToService { inner: framed }),
        FindingPrimitive::FileWrite { .. } => Box::new(FileWriteExec { inner: framed }),
        FindingPrimitive::Eval { .. } => Box::new(EvalExec { inner: framed }),
    })
}

/// The PE-gate decorator (PART 3 §3.1): refuses a command past the ceiling, an unlisted
/// verb above PE1 without `--allow-arbitrary`, or a never-by-default verb.
pub struct PeGate {
    inner: Box<dyn Channel>,
    ceiling: PeClass,
    allow_arbitrary: bool,
}

impl PeGate {
    /// Wraps `inner` with a ceiling and the arbitrary escape hatch.
    #[must_use]
    pub fn new(inner: Box<dyn Channel>, ceiling: PeClass, allow_arbitrary: bool) -> Self {
        Self { inner, ceiling, allow_arbitrary }
    }
}

#[async_trait]
impl Channel for PeGate {
    fn dialect(&self) -> Dialect {
        self.inner.dialect()
    }

    async fn negotiate(&mut self) -> Result<Caps> {
        self.inner.negotiate().await
    }

    async fn exec(&self, cmd: &Command) -> Result<ExecResult> {
        admits(&cmd.text, cmd.pe, self.ceiling, self.allow_arbitrary)?;
        self.inner.exec(cmd).await
    }
}

/// The budget decorator: one command per [`PostBudget::try_acquire`]; breach refuses.
pub struct BudgetGate {
    inner: Box<dyn Channel>,
    budget: Arc<PostBudget>,
}

impl BudgetGate {
    /// Wraps `inner` with a shared post budget.
    #[must_use]
    pub fn new(inner: Box<dyn Channel>, budget: Arc<PostBudget>) -> Self {
        Self { inner, budget }
    }

    /// The budget in force.
    #[must_use]
    pub fn budget(&self) -> &Arc<PostBudget> {
        &self.budget
    }
}

#[async_trait]
impl Channel for BudgetGate {
    fn dialect(&self) -> Dialect {
        self.inner.dialect()
    }

    async fn negotiate(&mut self) -> Result<Caps> {
        self.inner.negotiate().await
    }

    async fn exec(&self, cmd: &Command) -> Result<ExecResult> {
        self.budget.try_acquire()?;
        self.inner.exec(cmd).await
    }
}

/// The nonce-framing decorator (PART 4 §4.1): wraps the command between fresh markers,
/// slices the response back out, and records the framing anomalies.
pub struct NonceFramer {
    inner: Box<dyn Channel>,
    max_output: usize,
}

impl NonceFramer {
    /// Wraps `inner` with an output ceiling.
    #[must_use]
    pub fn new(inner: Box<dyn Channel>, max_output: usize) -> Self {
        Self { inner, max_output }
    }
}

#[async_trait]
impl Channel for NonceFramer {
    fn dialect(&self) -> Dialect {
        self.inner.dialect()
    }

    async fn negotiate(&mut self) -> Result<Caps> {
        self.inner.negotiate().await
    }

    async fn exec(&self, cmd: &Command) -> Result<ExecResult> {
        let nonce = Nonce::fresh();
        let wire = self.inner.dialect().wrap(&cmd.text, &nonce.value);
        let framed = Command { text: wire, pe: cmd.pe, tag: cmd.tag.clone() };
        let mut res = self.inner.exec(&framed).await?;
        let s = frame::slice(&res.stdout, &nonce.begin(), &nonce.end(), self.max_output);
        res.stdout = s.output;
        res.truncated = s.truncated;
        res.anomalies = s.anomalies;
        Ok(res)
    }
}

/// One audit line: what went over the wire, when, and where its artifacts live.
#[derive(Debug, Clone, Serialize)]
pub struct AuditEntry {
    /// Epoch milliseconds at completion.
    pub ts_ms: u64,
    /// The command text, redacted.
    pub cmd: String,
    /// The safety class declared.
    pub pe: String,
    /// The nonce pair, for the chain walk.
    pub nonce: String,
    /// The idempotence tag, when the command carried one: a replayed command resolves
    /// to the *original* entry, so the chain never loses the wire it cites.
    pub tag: String,
    /// Wall time in milliseconds.
    pub wall_ms: u64,
    /// The CAS hash of the framed command as sent.
    pub sent: String,
    /// The CAS hash of the raw response as received.
    pub received: String,
}

/// The shared recorder state: every audit line this session wrote, in order.
#[derive(Debug, Default)]
pub struct RecorderState {
    entries: Mutex<Vec<AuditEntry>>,
}

impl RecorderState {
    /// Every entry so far.
    #[must_use]
    pub fn entries(&self) -> Vec<AuditEntry> {
        self.entries.lock().expect("recorder lock").clone()
    }

    /// The most recent entry, if any.
    #[must_use]
    pub fn last(&self) -> Option<AuditEntry> {
        self.entries.lock().expect("recorder lock").last().cloned()
    }

    /// The entry recorded under `tag`: the first command with that tag. Idempotent
    /// replays resolve here, so a replayed command cites the wire it originally used.
    #[must_use]
    pub fn find(&self, tag: &str) -> Option<AuditEntry> {
        self.entries.lock().expect("recorder lock").iter().find(|e| e.tag == tag).cloned()
    }
}

/// The redaction-and-audit decorator (PART 2 §2.2, PART 8 §8.2): stores the framed
/// command and the raw response in the CAS, redacts the response before it travels
/// further, appends one JSON line per command to the audit log, and keeps the entry in
/// the shared recorder state.
pub struct RedactingAudit {
    inner: Box<dyn Channel>,
    cas: Arc<Cas>,
    audit: PathBuf,
    state: Arc<RecorderState>,
}

impl RedactingAudit {
    /// Wraps `inner`, storing artifacts under `cas` and appending to `audit`.
    #[must_use]
    pub fn new(inner: Box<dyn Channel>, cas: Arc<Cas>, audit: PathBuf, state: Arc<RecorderState>) -> Self {
        Self { inner, cas, audit, state }
    }
}

#[async_trait]
impl Channel for RedactingAudit {
    fn dialect(&self) -> Dialect {
        self.inner.dialect()
    }

    async fn negotiate(&mut self) -> Result<Caps> {
        self.inner.negotiate().await
    }

    async fn exec(&self, cmd: &Command) -> Result<ExecResult> {
        let sent = self.cas.store(EvidenceKind::ExecSent, cmd.text.as_bytes())?;
        let start = Instant::now();
        let mut res = self.inner.exec(cmd).await?;
        res.wall_ms = start.elapsed().as_millis() as u64;
        let received = self.cas.store(EvidenceKind::ExecReceived, res.stdout.as_bytes())?;
        res.stdout = crate::cas::redact(&res.stdout);
        let entry = AuditEntry {
            ts_ms: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or_default(),
            cmd: crate::cas::redact(&cmd.text),
            pe: cmd.pe.slug().to_string(),
            nonce: extract_nonce(&cmd.text),
            tag: cmd.tag.clone().unwrap_or_default(),
            wall_ms: res.wall_ms,
            sent: sent.as_str().to_string(),
            received: received.as_str().to_string(),
        };
        if let Some(parent) = self.audit.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&self.audit) {
            let _ = serde_json::to_string(&entry).map(|line| writeln!(file, "{line}"));
        }
        self.state.entries.lock().expect("recorder lock").push(entry);
        Ok(res)
    }
}

/// The stack configuration: ceiling, escape hatches, the CAS and the audit log path.
#[derive(Clone)]
pub struct StackConfig {
    /// The PE ceiling in force (PART 3 §3.1).
    pub ceiling: PeClass,
    /// `--allow-arbitrary`: lifts the ceiling to PE4 and admits unlisted verbs.
    pub allow_arbitrary: bool,
    /// The audit log, appended one JSON line per command.
    pub audit: PathBuf,
    /// The CAS the wire artifacts are stored in.
    pub cas: Arc<Cas>,
}

/// Builds the decorator stack over `inner`, outermost first:
/// PEgate → Budget → NonceFramer → IdempotencyGuard → RedactingAudit → `inner`.
/// Returns the stacked channel and the shared recorder state.
#[must_use]
pub fn stack(inner: Box<dyn Channel>, cfg: &StackConfig, budget: Arc<PostBudget>) -> (Box<dyn Channel>, Arc<RecorderState>) {
    let state = Arc::new(RecorderState::default());
    let audited = Box::new(RedactingAudit::new(inner, cfg.cas.clone(), cfg.audit.clone(), state.clone()));
    let idempotent: Box<dyn Channel> = Box::new(idempotency::Wrapped { inner: audited, guard: idempotency::IdempotencyGuard::new() });
    let framed = Box::new(NonceFramer::new(idempotent, DEFAULT_MAX_OUTPUT));
    let budgeted = Box::new(BudgetGate::new(framed, budget));
    let gated = Box::new(PeGate::new(budgeted, cfg.ceiling, cfg.allow_arbitrary));
    (gated, state)
}

/// The audit log path under an evidence root.
#[must_use]
pub fn audit_path(evidence_root: &Path) -> PathBuf {
    evidence_root.join("post-audit.jsonl")
}

/// Extracts the nonce hex from a framed wire text: the 12 characters after `HPRB`.
/// Empty when the text carries no marker (the audit line still records the command).
#[must_use]
pub fn extract_nonce(wire: &str) -> String {
    match wire.find("HPRB") {
        Some(i) => {
            let rest = &wire[i + 4..];
            let end = rest.len().min(12);
            rest[..end].to_string()
        }
        None => String::new(),
    }
}