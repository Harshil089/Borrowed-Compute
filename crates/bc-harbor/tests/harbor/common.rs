//! Shared helpers for the per-category gates under `tests/harbor/`.
//!
//! Every category gets its own test file: the six-part body must parse complete, and the
//! HTTP categories must fire against the seeded fixture while staying quiet against the
//! control router. The four non-HTTP categories (AJP, FastCGI, DNS rebinding, TLS) swap
//! the fixture pass for a data-invariant pass: their control probe carries no oracles, so
//! a control run can never confirm.

use std::sync::Arc;

use bc_harbor::cas::Cas;
use bc_harbor::categories;
use bc_harbor::exec::{self, Exec};
use bc_harbor::job::{AssetRef, Budget, Job};

#[path = "../fixture/mod.rs"]
pub mod fixture;

/// A scratch evidence store for one category run.
pub fn scratch() -> (tempfile::TempDir, Exec) {
    let dir = tempfile::tempdir().expect("tempdir");
    let cas = Arc::new(Cas::open(dir.path()).expect("cas"));
    let exec = Exec { cas, cassettes_dir: dir.path().join("cassettes"), profile: "chrome".to_string(), redact: true };
    (dir, exec)
}

/// Runs one category's probes against the fixture on `port`.
pub async fn run_category(slug: &str, port: u16, exec: &Exec) -> exec::JobRun {
    let cat = categories::by_slug(slug).expect("registered category");
    let probes = cat.probes().expect("payload data");
    let job = Job::plan(
        cat.kind(),
        slug,
        &AssetRef::new("http", "127.0.0.1", port),
        ciborium::Value::Null,
        vec![],
        Budget::default(),
        cat.blast(),
        (2020, 2026),
        None,
    );
    let transport = fixture::FixtureTransport { port };
    exec::run_job(&transport, &job, &probes, exec).await.expect("run")
}

/// The category carries the six-part matrix body, every part non-empty.
pub fn six_parts_complete(slug: &str) {
    let cat = categories::by_slug(slug).expect("registered category");
    let parts = cat.parts().unwrap_or_else(|e| panic!("{slug} six-part body: {e}"));
    for (name, value) in [
        ("surface", &parts.surface),
        ("primitives", &parts.primitives),
        ("oracle", &parts.oracle),
        ("fp_control", &parts.fp_control),
        ("escalation", &parts.escalation),
        ("evidence", &parts.evidence),
    ] {
        assert!(!value.is_empty(), "{slug} declares no {name}");
    }
}

/// The category fires against the seeded fixture and stays quiet against the control
/// router. A category that fires on control carries a false positive; one that never
/// fires has drifted from its payload data.
pub async fn fires_and_quiet(slug: &str) {
    let seed_port = fixture::serve(fixture::seeded_router()).await;
    let control_port = fixture::serve(fixture::control_router()).await;
    let (_dir, exec) = scratch();
    let seeded = run_category(slug, seed_port, &exec).await;
    let control = run_category(slug, control_port, &exec).await;
    assert!(!seeded.confirmations.is_empty(), "{slug} does not fire on the seeded fixture");
    assert!(control.confirmations.is_empty(), "{slug} fires on the control router: {:?}", control.confirmations);
}

/// The category's data carries exactly one control probe, and it carries no oracles:
/// the control run records evidence, never confirms.
pub fn control_probe_invariant(slug: &str) {
    let cat = categories::by_slug(slug).expect("registered category");
    let probes = cat.probes().expect("payload data");
    let controls: Vec<_> = probes.iter().filter(|p| p.role == bc_harbor::categories::Role::Control).collect();
    assert_eq!(controls.len(), 1, "{slug} carries {} control probes", controls.len());
    assert!(controls[0].oracles.is_empty(), "{slug} control probe carries oracles");
}