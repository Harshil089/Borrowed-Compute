//! PART 5 §5.7 — the oracle selftest: four cassettes, each a canned exchange script
//! replayed through the real executor, checking that the oracles land where the spec
//! says: positive fires, negative stays quiet, marginal holds under tolerance, noise
//! comes back `Inconclusive` (never rounded to quiet).
//!
//! The transport is scripted: every response is canned, `wall_ms` included, so the
//! timing families are exercised without a live target.

use std::collections::VecDeque;
use std::sync::Mutex;

use async_trait::async_trait;
use tempfile::TempDir;

use bc_harbor::categories::{Probe, Role};
use bc_harbor::error::Result;
use bc_harbor::exec::{self, Exec};
use bc_harbor::job::{AssetRef, Budget, Job, JobKind};
use bc_harbor::oracle::{Family, OracleSpec, Signal, Strength};
use bc_harbor::policy::Blast;
use bc_harbor::transport::{self, Request};

/// A canned transport: pops the next response per request, repeating the last one once
/// the queue drains (the timing repeats ask for the same exchange again).
struct Scripted {
    responses: Mutex<VecDeque<transport::Response>>,
}

#[async_trait]
impl transport::Transport for Scripted {
    fn name(&self) -> String {
        "scripted".to_string()
    }

    async fn round_trip(&self, _req: &Request) -> Result<transport::Response> {
        let mut q = self.responses.lock().unwrap();
        let resp = if q.len() > 1 { q.pop_front().unwrap() } else { q.front().unwrap().clone() };
        Ok(resp)
    }
}

/// One canned response with an explicit wall time.
fn canned(status: u16, body: &str, wall_ms: u64) -> transport::Response {
    transport::Response { status, headers: vec![("server".into(), "fixture".into())], body: body.as_bytes().to_vec(), wall_ms }
}

/// A baseline probe: three identical exchanges are the minimum the delta families ask
/// for (PART 5 §5.2), so every cassette carries three.
fn baseline_oracles() -> Vec<Probe> {
    (0..3).map(|i| Probe { name: format!("baseline-{i}"), method: "GET".into(), path: "/x".into(), role: Role::Baseline, headers: vec![], body: String::new(), oracles: vec![] }).collect()
}

fn normal_probe(oracles: Vec<OracleSpec>) -> Probe {
    Probe { name: "mutated".into(), method: "GET".into(), path: "/x?m=1".into(), role: Role::Normal, headers: vec![], body: String::new(), oracles }
}

fn delta_spec(family: Family) -> OracleSpec {
    OracleSpec::new(family, Strength::Weak, Signal::Absent, format!("{family:?}")).with_refs("baseline-0", "control-0").with_samples(5)
}

/// Runs one cassette: the scripted transport plus the probes, through the real executor.
async fn run_cassette(responses: Vec<transport::Response>, probes: Vec<Probe>, dir: &TempDir) -> exec::JobRun {
    let cas = std::sync::Arc::new(bc_harbor::cas::Cas::open(dir.path()).unwrap());
    let exec = Exec { cas, cassettes_dir: dir.path().join("cassettes"), profile: "chrome".to_string(), redact: true };
    let job = Job::plan(
        JobKind::InjectProbe,
        "selftest",
        &AssetRef::new("http", "127.0.0.1", 80),
        ciborium::Value::Null,
        vec![],
        Budget::default(),
        Blast::R0,
        (2020, 2026),
        None,
    );
    let transport = Scripted { responses: Mutex::new(responses.into()) };
    bc_harbor::exec::run_job(&transport, &job, &probes, &exec).await.unwrap()
}

fn fired(run: &exec::JobRun) -> Vec<Family> {
    run.confirmations.iter().map(|c| c.family).collect()
}

/// The positive cassette: a status move and a seeded body both fire.
#[tokio::test]
async fn positive_cassette_fires() {
    let dir = tempfile::tempdir().unwrap();
    let mut probes = baseline_oracles();
    probes.push(normal_probe(vec![
        delta_spec(Family::StatusDelta),
        OracleSpec::new(Family::ContentSignature, Strength::Medium, Signal::BodyContains { needle: "seeded".into() }, "seeded body"),
    ]));
    let responses = vec![canned(200, "ok", 5); 3].into_iter().chain(std::iter::once(canned(500, "seeded-error", 7))).collect();
    let run = run_cassette(responses, probes, &dir).await;
    let f = fired(&run);
    assert!(f.contains(&Family::StatusDelta), "status delta fired");
    assert!(f.contains(&Family::ContentSignature), "content signature fired");
    assert!(run.inconclusive.is_empty());
}

/// The negative cassette: the mutated response matches the baseline; nothing fires.
#[tokio::test]
async fn negative_cassette_quiet() {
    let dir = tempfile::tempdir().unwrap();
    let mut probes = baseline_oracles();
    probes.push(normal_probe(vec![
        delta_spec(Family::StatusDelta),
        delta_spec(Family::LengthDelta),
    ]));
    let responses = vec![canned(200, "ok", 5); 4];
    let run = run_cassette(responses, probes, &dir).await;
    assert!(run.confirmations.is_empty(), "quiet cassette fired {:?}", fired(&run));
    assert!(run.inconclusive.is_empty());
}

/// The marginal cassette: the length moves inside the default 5% tolerance, so the
/// length delta holds quiet.
#[tokio::test]
async fn marginal_cassette_holds_under_tolerance() {
    let dir = tempfile::tempdir().unwrap();
    let mut probes = baseline_oracles();
    probes.push(normal_probe(vec![delta_spec(Family::LengthDelta)]));
    let baseline_body = "a".repeat(1000);
    let mut responses: Vec<transport::Response> = (0..3).map(|_| canned(200, &baseline_body, 5)).collect();
    responses.push(canned(200, &"b".repeat(1020), 5));
    let run = run_cassette(responses, probes.clone(), &dir).await;
    assert!(!fired(&run).contains(&Family::LengthDelta), "2% move fired under a 5% tolerance");
    // Beyond the tolerance it fires: the same probe against a clearly longer body.
    let responses: Vec<transport::Response> = (0..3).map(|_| canned(200, &baseline_body, 5)).chain(std::iter::once(canned(200, &"b".repeat(1200), 5))).collect();
    let run = run_cassette(responses, probes, &dir).await;
    assert!(fired(&run).contains(&Family::LengthDelta), "20% move stayed quiet");
}

/// The noise cassette: two baselines cannot decide a timing delta — `Inconclusive`,
/// never quiet (PART 5 §5.3).
#[tokio::test]
async fn noise_cassette_is_inconclusive() {
    let dir = tempfile::tempdir().unwrap();
    let mut probes = baseline_oracles();
    // Drop to two baselines on purpose.
    probes.truncate(2);
    probes.push(normal_probe(vec![delta_spec(Family::TimingDelta)]));
    let responses = vec![canned(200, "ok", 10), canned(200, "ok", 10), canned(200, "ok", 40)];
    let run = run_cassette(responses, probes, &dir).await;
    assert!(run.confirmations.is_empty());
    assert_eq!(run.inconclusive.len(), 1, "timing delta with two baselines is inconclusive");
    assert!(run.inconclusive[0].contains("TimingDelta"));
}