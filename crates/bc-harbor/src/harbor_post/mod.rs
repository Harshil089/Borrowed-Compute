//! HARBOR POST — post-exploitation over a declared execution primitive (PARTS 0–11).
//!
//! The mode activates on a *confirmed finding* that declares a [`Primitive`
//!](crate::finding::Primitive): an injection point the harness already proved. It climbs
//! a rung ladder (P0–P7) over twelve stages (G-01…G-12), every command gated by the PE
//! safety classes and the command budget, framed by fresh nonces, audited and redacted,
//! and closed by a cleanup manifest and a chain of custody over the records it wrote.
//!
//! Activation is fail-closed: a finding without a primitive, or with a dialect the
//! harness does not know, refuses to activate rather than degrading.
//!
//! ```text
//! findings.json ──activate──> Activation ──bind(primitive wire)──> PostMode
//! PostMode ──session()──> Session ──climb(rung)──> records + cleanup.json + post.json
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::cas::Cas;
use crate::error::{Error, Result};
use crate::finding::Finding;
use crate::harbor_post::channel::{Caps, Channel, Command, RecorderState};
use crate::harbor_post::dialect::Dialect;
use crate::harbor_post::ephemeral::Ephemeral;
use crate::harbor_post::frame::ExecutionProof;
use crate::harbor_post::pe::{PeClass, PostBudget, DEFAULT_COMMAND_BUDGET};

pub mod channel;
pub mod cleanup;
pub mod cloud;
pub mod dialect;
pub mod ephemeral;
pub mod frame;
pub mod idempotency;
pub mod impact;
pub mod negotiate;
pub mod pe;
pub mod pivot;
pub mod stage;
pub mod wire;

pub use cleanup::{build_manifest, write_manifest, Entry as CleanupEntry, Manifest as CleanupManifest};
pub use channel::{channel_for, Caps as ChannelCaps};
pub use wire::LocalWire;

/// One chain-of-custody record: one command the session ran, the artifacts it cites and
/// the link to the record before it. `prev` points at the index of the previous record
/// (or `None` at the chain head); `origin` is the activating finding id, so a record
/// stream never silently changes custody mid-chain.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    /// The stage id (`G-01`…`G-12`).
    pub stage: String,
    /// The command name within the stage (`identity`, `secrets`, …).
    pub name: String,
    /// The first line of the (redacted) output — the human-readable summary.
    pub detail: String,
    /// The unframed command text, when one was sent.
    pub command: Option<String>,
    /// The safety class declared.
    pub pe: String,
    /// The CAS hash of the framed command as sent.
    pub sent: Option<String>,
    /// The CAS hash of the raw response as received.
    pub received: Option<String>,
    /// The execution verdict, when the stage computed one: `Proved`, `Failed`,
    /// `Inconclusive`. Absent when the stage proved nothing.
    pub proof: Option<String>,
    /// The index of the previous record in this stream, `None` at the head.
    pub prev: Option<usize>,
    /// The activating finding id — the custody origin.
    pub origin: String,
}

/// One reversible action the session recorded for the cleanup manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Undo {
    /// The stage that made the change.
    pub stage: String,
    /// The command name within the stage.
    pub name: String,
    /// The path or artifact touched.
    pub path: String,
    /// The action class: `create`, `append` or `state`.
    pub action: String,
    /// The command text that reverts it, empty when irreversible.
    pub undo: String,
    /// False when the change cannot be reverted.
    pub reversible: bool,
}

/// The ladder rungs (PART 5): each rung admits the stages up to its cut. Conservative
/// choice, recorded: P0 touches the host not at all (negotiation only); every later rung
/// *adds* stages, never replaces — a climb never loses the records below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostRung {
    /// Negotiate caps only.
    P0,
    /// Identity, host class, file listing.
    P1,
    /// Processes, network sockets.
    P2,
    /// Environment secrets, user table.
    P3,
    /// Cloud runtime, pivot reach.
    P4,
    /// Bounded DNS-exfil path (needs a declared domain).
    P5,
    /// Cleanup manifest.
    P6,
    /// Impact derivation.
    P7,
}

impl PostRung {
    /// Every rung, in order.
    pub const ALL: [PostRung; 8] = [PostRung::P0, PostRung::P1, PostRung::P2, PostRung::P3, PostRung::P4, PostRung::P5, PostRung::P6, PostRung::P7];

    /// The slug, for logs and CLI.
    #[must_use]
    pub fn slug(&self) -> &'static str {
        match self {
            Self::P0 => "P0",
            Self::P1 => "P1",
            Self::P2 => "P2",
            Self::P3 => "P3",
            Self::P4 => "P4",
            Self::P5 => "P5",
            Self::P6 => "P6",
            Self::P7 => "P7",
        }
    }

    /// How many leading stages the rung runs: `stage::STAGE_ORDER[..n]`.
    #[must_use]
    pub const fn stages(self) -> usize {
        match self {
            Self::P0 => 0,
            Self::P1 => 3,
            Self::P2 => 5,
            Self::P3 => 7,
            Self::P4 => 9,
            Self::P5 => 10,
            Self::P6 => 11,
            Self::P7 => 12,
        }
    }

    /// Parses `P0`..`P7` case-insensitively.
    pub fn parse(text: &str) -> Result<Self> {
        let lower = text.to_lowercase();
        Self::ALL
            .iter()
            .copied()
            .find(|r| r.slug().eq_ignore_ascii_case(&lower))
            .ok_or_else(|| Error::Policy { what: "post rung".into(), blast: text.to_string(), ceiling: "P0..P7".into() })
    }
}

/// The operator's knobs for one post session.
#[derive(Debug, Clone)]
pub struct PostOptions {
    /// The PE ceiling in force (PART 3 §3.1).
    pub ceiling: PeClass,
    /// `--allow-write`: lifts the ceiling to PE2.
    pub allow_write: bool,
    /// `--allow-direct-egress`: lifts the ceiling to PE3.
    pub allow_direct_egress: bool,
    /// `--allow-arbitrary`: lifts the ceiling to PE4 and admits unlisted verbs.
    pub allow_arbitrary: bool,
    /// The command budget for the session.
    pub commands: u32,
    /// The domain the operator declared for bounded DNS exfil; `None` keeps G-10 idle.
    pub dns_domain: Option<String>,
}

impl Default for PostOptions {
    /// The conservative defaults: PE1 ceiling, default budget, no exfil domain.
    fn default() -> Self {
        Self { ceiling: PeClass::Pe1, allow_write: false, allow_direct_egress: false, allow_arbitrary: false, commands: DEFAULT_COMMAND_BUDGET, dns_domain: None }
    }
}

/// One live session over one channel: the records it writes, the undos it names and the
/// capabilities it proved.
pub struct Session {
    /// The stacked channel (PE gate → budget → framer → idempotency → audit → wire).
    pub channel: Arc<tokio::sync::Mutex<Box<dyn Channel>>>,
    /// The capabilities negotiation proved.
    pub caps: Caps,
    /// The host class, classified by G-02.
    pub ephemeral: Ephemeral,
    /// The shared command budget.
    pub budget: Arc<PostBudget>,
    /// The evidence CAS.
    pub cas: Arc<Cas>,
    /// The evidence root: `post.json`, `cleanup.*`, `post-audit.jsonl` live here.
    pub evidence_root: PathBuf,
    /// The shared audit recorder.
    pub recorder: Arc<RecorderState>,
    /// The activating finding id — every record's custody origin.
    pub finding_id: String,
    /// The declared DNS-exfil domain, if any.
    pub dns_domain: Option<String>,
    /// The chain-of-custody records, in order.
    pub records: Vec<Record>,
    /// The reversible actions, for the cleanup manifest.
    pub undos: Vec<Undo>,
}

impl Session {
    /// Runs one command through the stack and records it: the tag makes the command
    /// idempotent, so a retried stage replays the original wire instead of re-sending.
    /// Idempotent replays resolve their audit entry by tag, so the record cites the
    /// wire it originally used.
    pub async fn run_command(&mut self, stage: &str, name: &str, text: &str, pe: PeClass) -> Result<crate::harbor_post::channel::ExecResult> {
        let tag = crate::harbor_post::idempotency::tag_for(stage, name);
        let cmd = Command { text: text.to_string(), pe, tag: Some(tag.clone()) };
        let res = self.channel.lock().await.exec(&cmd).await?;
        let entry = self.recorder.find(&tag);
        let detail = res.stdout.lines().next().unwrap_or("").chars().take(200).collect::<String>();
        let prev = if self.records.is_empty() { None } else { Some(self.records.len() - 1) };
        self.records.push(Record {
            stage: stage.to_string(),
            name: name.to_string(),
            detail,
            command: Some(text.to_string()),
            pe: pe.slug().to_string(),
            sent: entry.as_ref().map(|e| e.sent.clone()),
            received: entry.as_ref().map(|e| e.received.clone()),
            proof: None,
            prev,
            origin: self.finding_id.clone(),
        });
        Ok(res)
    }

    /// Records one reversible action for the cleanup manifest.
    pub fn note_undo(&mut self, stage: &str, name: &str, path: &str, action: &str, undo: &str, reversible: bool) {
        self.undos.push(Undo { stage: stage.to_string(), name: name.to_string(), path: path.to_string(), action: action.to_string(), undo: undo.to_string(), reversible });
    }

    /// Sets the execution verdict on the most recent record.
    pub fn set_last_proof(&mut self, proof: ExecutionProof) {
        if let Some(r) = self.records.last_mut() {
            r.proof = Some(format!("{proof:?}"));
        }
    }
}

/// A validated activation: the finding carries a primitive and a dialect the harness
/// knows. [`Activation::bind`] completes it over the raw wire.
pub struct Activation {
    /// The activating finding.
    pub finding: Finding,
    /// The harbor scope path the finding belongs to.
    pub scope_path: PathBuf,
    /// The evidence root artifacts are written under.
    pub evidence_root: PathBuf,
    /// The operator's knobs.
    pub opts: PostOptions,
}

impl Activation {
    /// Fail-closed validation: a finding without a primitive, or with an unknown
    /// dialect, refuses to activate.
    fn new(finding: Finding, scope_path: PathBuf, evidence_root: PathBuf, opts: PostOptions) -> Result<Self> {
        let prim = finding.primitive.as_ref().ok_or_else(|| Error::Evidence(format!("finding `{}` declares no execution primitive — post mode refuses to activate", finding.id)))?;
        Dialect::parse(prim.dialect())?;
        Ok(Self { finding, scope_path, evidence_root, opts })
    }

    /// Binds the activation over one raw primitive wire and builds the stacked channel.
    pub fn bind(self, wire: Arc<dyn crate::harbor_post::channel::Primitive>) -> Result<PostMode> {
        let prim = self.finding.primitive.as_ref().ok_or_else(|| Error::Evidence("finding declares no execution primitive".into()))?;
        let inner = channel::channel_for(prim, wire)?;
        let cas = Arc::new(Cas::open(self.evidence_root.join("cas"))?);
        let budget = Arc::new(PostBudget::new(self.opts.commands));
        let cfg = channel::StackConfig { ceiling: self.opts.ceiling, allow_arbitrary: self.opts.allow_arbitrary, audit: channel::audit_path(&self.evidence_root), cas: Arc::clone(&cas) };
        let (stacked, recorder) = channel::stack(inner, &cfg, Arc::clone(&budget));
        let channel: Arc<tokio::sync::Mutex<Box<dyn Channel>>> = Arc::new(tokio::sync::Mutex::new(stacked));
        Ok(PostMode { finding: self.finding, scope_path: self.scope_path, evidence_root: self.evidence_root, opts: self.opts, cas, budget, channel, recorder })
    }
}

/// The bound post mode: the channel stack is built; [`PostMode::session`] negotiates and
/// climbs.
pub struct PostMode {
    /// The activating finding.
    pub finding: Finding,
    /// The harbor scope path.
    pub scope_path: PathBuf,
    /// The evidence root.
    pub evidence_root: PathBuf,
    /// The operator's knobs.
    pub opts: PostOptions,
    /// The evidence CAS.
    pub cas: Arc<Cas>,
    /// The shared command budget.
    pub budget: Arc<PostBudget>,
    /// The stacked channel (negotiation takes `&mut`; the lock serialises it).
    pub channel: Arc<tokio::sync::Mutex<Box<dyn Channel>>>,
    /// The shared audit recorder.
    pub recorder: Arc<RecorderState>,
}

/// The report one climb produced: the stages run, the records, the impact statements and
/// the cleanup manifest.
#[derive(Debug, Clone, Serialize)]
pub struct ClimbReport {
    /// The rung climbed.
    pub rung: PostRung,
    /// The stage ids that ran, in order.
    pub stages: Vec<String>,
    /// Commands issued against the host.
    pub commands_used: u32,
    /// The chain-of-custody records.
    pub records: Vec<Record>,
    /// The number of records the chain walk verified.
    pub verified: usize,
    /// The derived impact statements.
    pub impacts: Vec<impact::ImpactStatement>,
    /// The cleanup manifest.
    pub manifest: cleanup::Manifest,
}

impl PostMode {
    /// Negotiates the channel and returns a fresh session. Fails closed when the echo
    /// probe fails: a channel that cannot echo is down.
    pub async fn session(&mut self) -> Result<Session> {
        let caps = self.channel.lock().await.negotiate().await?;
        Ok(Session {
            channel: Arc::clone(&self.channel),
            caps,
            ephemeral: Ephemeral::Bare,
            budget: Arc::clone(&self.budget),
            cas: Arc::clone(&self.cas),
            evidence_root: self.evidence_root.clone(),
            recorder: Arc::clone(&self.recorder),
            finding_id: self.finding.id.clone(),
            dns_domain: self.opts.dns_domain.clone(),
            records: Vec::new(),
            undos: Vec::new(),
        })
    }

    /// Climbs `rung`: negotiates, runs the rung's stages, writes the cleanup manifest and
    /// `post.json`, derives the impact statements and verifies the chain.
    pub async fn climb(&mut self, rung: PostRung) -> Result<ClimbReport> {
        let mut s = self.session().await?;
        let n = rung.stages();
        stage::run_all(&mut s, n).await?;

        let manifest = cleanup::build_manifest(&s.finding_id, s.ephemeral, &s.records, &s.undos);
        cleanup::write_manifest(&self.evidence_root, &manifest)?;

        let json = serde_json::to_string_pretty(&s.records).map_err(|e| Error::Data { name: "post".into(), reason: e.to_string() })?;
        std::fs::write(self.evidence_root.join("post.json"), json).map_err(Error::Io)?;

        let impacts = impact::derive_impact(&s.records, &s.caps, s.ephemeral);
        let stages: Vec<String> = s.records.iter().map(|r| r.stage.clone()).collect();
        let verified = verify_chain(&s.records, &self.finding.id)?;

        Ok(ClimbReport { rung, stages: dedup(&stages), commands_used: self.budget.used(), records: s.records, impacts, manifest, verified })
    }
}

/// Walks the chain from the last record back to the head, checking custody: every
/// record's `origin` is `finding_id` and every `prev` strictly descends. Returns the
/// number of records walked.
pub fn verify_chain(records: &[Record], finding_id: &str) -> Result<usize> {
    if records.is_empty() {
        return Ok(0);
    }
    let mut idx = records.len() - 1;
    let mut count = 0usize;
    loop {
        let r = &records[idx];
        if r.origin != finding_id {
            return Err(Error::Evidence(format!("record {idx} has origin `{}`, expected `{finding_id}`", r.origin)));
        }
        count += 1;
        match r.prev {
            Some(p) if p < idx => idx = p,
            Some(p) => return Err(Error::Evidence(format!("record {idx} points at prev {p}, which does not descend"))),
            None => break,
        }
    }
    Ok(count)
}

/// Collapses consecutive equal stage ids in the climb report.
fn dedup(v: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for x in v {
        if out.last().is_none_or(|l| l != x) {
            out.push(x.clone());
        }
    }
    out
}

/// The findings file under an evidence root.
#[must_use]
pub fn findings_path(root: &Path) -> PathBuf {
    root.join("findings.json")
}

/// Writes `findings.json` under `root`: the activating corpus PostMode resolves against.
pub fn save_findings(root: &Path, findings: &[Finding]) -> Result<()> {
    std::fs::create_dir_all(root).map_err(Error::Io)?;
    let json = serde_json::to_string_pretty(findings).map_err(|e| Error::Data { name: "findings".into(), reason: e.to_string() })?;
    std::fs::write(findings_path(root), json).map_err(Error::Io)?;
    Ok(())
}

/// Reads `findings.json` under `root`. A missing or unreadable file is an error, not an
/// empty corpus: activation resolves against what the operator declared.
pub fn load_findings(root: &Path) -> Result<Vec<Finding>> {
    let path = findings_path(root);
    let text = std::fs::read_to_string(&path).map_err(|e| Error::unresolved(format!("{}: {e}", path.display())))?;
    serde_json::from_str(&text).map_err(|e| Error::Data { name: "findings".into(), reason: e.to_string() })
}

/// Activates post mode on a confirmed finding: the finding is resolved from
/// `<evidence_root>/findings.json` (fail-closed), its primitive validated, and the
/// activation returned for [`Activation::bind`].
pub fn activate(finding_id: &str, scope_path: &Path, evidence_root: &Path, opts: PostOptions) -> Result<Activation> {
    let findings = load_findings(evidence_root)?;
    let finding = findings.iter().find(|f| f.id == finding_id).cloned().ok_or_else(|| Error::unresolved(format!("finding `{finding_id}` not in {}", findings_path(evidence_root).display())))?;
    Activation::new(finding, scope_path.to_path_buf(), evidence_root.to_path_buf(), opts)
}

/// Activates post mode directly on a finding object, without the corpus round-trip.
pub fn activate_with(finding: Finding, scope_path: &Path, evidence_root: &Path, opts: PostOptions) -> Result<Activation> {
    Activation::new(finding, scope_path.to_path_buf(), evidence_root.to_path_buf(), opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(stage: &str, prev: Option<usize>, origin: &str) -> Record {
        Record { stage: stage.into(), name: "n".into(), detail: String::new(), command: None, pe: "PE1".into(), sent: None, received: None, proof: None, prev, origin: origin.into() }
    }

    #[test]
    fn chain_walks_back_to_head() {
        let records = vec![rec("G-01", None, "f1"), rec("G-02", Some(0), "f1"), rec("G-03", Some(1), "f1")];
        assert_eq!(verify_chain(&records, "f1").unwrap(), 3);
    }

    #[test]
    fn foreign_origin_breaks_the_chain() {
        let records = vec![rec("G-01", None, "f1"), rec("G-02", Some(0), "f2")];
        assert!(verify_chain(&records, "f1").is_err());
    }

    #[test]
    fn forward_prev_breaks_the_chain() {
        let records = vec![rec("G-01", None, "f1"), rec("G-02", Some(0), "f1"), rec("G-03", Some(9), "f1")];
        assert!(verify_chain(&records, "f1").is_err());
    }

    #[test]
    fn activation_without_primitive_fails_closed() {
        let f = Finding { id: "f1".into(), ..Finding::default() };
        let a = activate_with(f, Path::new("/tmp/scope"), Path::new("/tmp/evidence"), PostOptions::default());
        assert!(a.is_err());
    }

    #[test]
    fn rung_ladder_is_cumulative() {
        assert_eq!(PostRung::P0.stages(), 0);
        assert!(PostRung::P1.stages() < PostRung::P2.stages());
        assert_eq!(PostRung::P7.stages(), 12);
    }
}