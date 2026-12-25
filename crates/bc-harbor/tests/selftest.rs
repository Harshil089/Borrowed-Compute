//! The harbor selftest: recall against the seeded fixture, precision against the control.
//!
//! Every HTTP category is run, unmodified, against two routers: the seeded router (one
//! bug per category, needles and status codes matching the payload data) and the control
//! router (clean body everywhere, hardened headers). Recall is the fraction of categories
//! that fire against the seed; precision is the fraction that stay quiet against control.
//! The gates (0.85 / 0.90) leave headroom for one or two fixtures that drift from their
//! payload data — a miss or a false positive is printed, not hidden.

mod fixture;

use std::sync::Arc;

use bc_harbor::cas::Cas;
use bc_harbor::categories;
use bc_harbor::exec::{self, Exec};
use bc_harbor::job::{AssetRef, Budget, Job};

/// The scratch evidence store shared by every category run in one test.
fn scratch() -> (tempfile::TempDir, Exec) {
    let dir = tempfile::tempdir().expect("tempdir");
    let cas = Arc::new(Cas::open(dir.path()).expect("cas"));
    let exec = Exec { cas, cassettes_dir: dir.path().join("cassettes"), profile: "chrome".to_string(), redact: true };
    (dir, exec)
}

/// Runs one category's probes against the fixture on `port`.
async fn run_category(slug: &str, port: u16, exec: &Exec) -> exec::JobRun {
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

#[tokio::test]
async fn seeded_categories_fire() {
    let port = fixture::serve(fixture::seeded_router()).await;
    let (_dir, exec) = scratch();
    let categories = fixture::http_categories();
    assert_eq!(categories.len(), 40, "the fixture seeds the 40 HTTP-path categories");

    let mut fired = 0;
    let mut misses = Vec::new();
    for slug in &categories {
        let run = run_category(slug, port, &exec).await;
        if run.confirmations.is_empty() {
            misses.push(slug.clone());
        } else {
            fired += 1;
        }
    }
    let recall = fired as f64 / categories.len() as f64;
    assert!(recall >= 0.85, "recall {recall:.3} below 0.85; misses: {misses:?}");
}

#[tokio::test]
async fn control_router_stays_quiet() {
    let port = fixture::serve(fixture::control_router()).await;
    let (_dir, exec) = scratch();

    let mut false_positives = Vec::new();
    for slug in &fixture::http_categories() {
        let run = run_category(slug, port, &exec).await;
        if !run.confirmations.is_empty() {
            false_positives.push(slug.clone());
        }
    }
    let precision = 1.0 - false_positives.len() as f64 / 40.0;
    assert!(precision >= 0.90, "precision {precision:.3} below 0.90; false positives: {false_positives:?}");
}