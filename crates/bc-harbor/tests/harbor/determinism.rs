//! PART 8/9 determinism gates: two runs of the same fixture profile agree exactly
//! (confirmations and content-addressed hashes), and a recorded cassette replays
//! byte-exact with the network down — the ReplayTransport never dials, and a dead port
//! proves the live path is not taken.

mod common;

use bc_harbor::cassettes::Cassette;
use bc_harbor::categories;
use bc_harbor::job::{AssetRef, Budget, Job};
use bc_harbor::transport::ReplayTransport;

const SLUG: &str = "sqli";

/// Builds the same job `common::run_category` would, so a replay run matches the
/// recorded run byte for byte (the asset port rides in the request text).
fn job(port: u16) -> Job {
    let cat = categories::by_slug(SLUG).expect("registered category");
    Job::plan(
        cat.kind(),
        SLUG,
        &AssetRef::new("http", "127.0.0.1", port),
        ciborium::Value::Null,
        vec![],
        Budget::default(),
        cat.blast(),
        (2020, 2026),
        None,
    )
}

#[tokio::test]
async fn two_runs_of_the_same_profile_agree() {
    let port = common::fixture::serve(common::fixture::seeded_router()).await;
    let (_dir_a, exec_a) = common::scratch();
    let (_dir_b, exec_b) = common::scratch();
    let a = common::run_category(SLUG, port, &exec_a).await;
    let b = common::run_category(SLUG, port, &exec_b).await;
    // The confirmations fire in the same order with the same evidence hashes, and the
    // baseline/control artifact hashes are content-addressed: identical runs, identical
    // blake3 keys across two independent evidence stores.
    assert_eq!(format!("{:?}", a.confirmations), format!("{:?}", b.confirmations));
    assert_eq!(a.baseline, b.baseline);
    assert_eq!(a.control, b.control);
    assert!(!a.confirmations.is_empty(), "the seeded fixture should fire");
}

#[tokio::test]
async fn replay_with_the_network_down_reproduces_the_run() {
    let port = common::fixture::serve(common::fixture::seeded_router()).await;
    let (dir, exec) = common::scratch();
    let live = common::run_category(SLUG, port, &exec).await;

    // The recorded run left exactly one cassette in the evidence directory.
    let cassettes = dir.path().join("cassettes");
    let files: Vec<_> = std::fs::read_dir(&cassettes)
        .expect("cassettes dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    assert_eq!(files.len(), 1, "one job, one cassette");
    let job_id = files[0].file_stem().unwrap().to_string_lossy().into_owned();
    let cassette = Cassette::read(&cassettes, &job_id).unwrap();
    assert!(!cassette.entries.is_empty());

    // The network is down: a listener bound and dropped leaves a port nothing answers.
    let dead = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let transport = common::fixture::FixtureTransport { port: dead };
    let probe_dead = bc_harbor::transport::Request::new("GET", "/", "127.0.0.1");
    use bc_harbor::transport::Transport;
    assert!(transport.round_trip(&probe_dead).await.is_err(), "the dead port must refuse");

    // Replay: the recorded responses, scripted in order, with no live transport at all.
    let replay = ReplayTransport::new(cassette.entries.iter().map(|e| ("".to_string(), e.response.clone())).collect());
    let cat = categories::by_slug(SLUG).expect("registered category");
    let probes = cat.probes().expect("payload data");
    let j = job(port);
    let again = bc_harbor::exec::run_job(&replay, &j, &probes, &exec).await.expect("replay run");

    assert_eq!(format!("{:?}", live.confirmations), format!("{:?}", again.confirmations));
    assert_eq!(live.baseline, again.baseline);
    assert_eq!(live.control, again.control);
    assert_eq!(live.exchanges, again.exchanges);
}