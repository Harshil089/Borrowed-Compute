//! The mutate pass: a recorded cassette replays byte-exact, a mutated one fails loudly,
//! and the mutated script flips the oracle verdict.
//!
//! The run is scripted through [`ReplayTransport`] (no network), so the cassette this test
//! records is the exact script: the seeded SQL error, once per probe. Mutating the recorded
//! responses — status line and needle — must (a) break byte-exact replay with a "diverged"
//! error when the environment no longer matches the record, and (b) leave the oracle quiet
//! when the mutated script is fed back through the runner. That is the regression net:
//! evidence that does not replay does not count.

use std::sync::Arc;

use bc_harbor::cas::Cas;
use bc_harbor::categories;
use bc_harbor::cassettes::Cassette;
use bc_harbor::exec::{self, Exec};
use bc_harbor::job::{AssetRef, Budget, Job};
use bc_harbor::transport::ReplayTransport;

const HIT: &str = "HTTP/1.1 500 ERR\r\nContent-Type: text/plain\r\n\r\nseeded-sql-error: syntax";
const CLEAN: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\nok";

fn scratch() -> (tempfile::TempDir, Exec) {
    let dir = tempfile::tempdir().expect("tempdir");
    let cas = Arc::new(Cas::open(dir.path()).expect("cas"));
    let exec = Exec { cas, cassettes_dir: dir.path().join("cassettes"), profile: "chrome".to_string(), redact: true };
    (dir, exec)
}

fn job(slug: &str) -> Job {
    Job::plan(
        categories::by_slug(slug).expect("registered").kind(),
        slug,
        &AssetRef::new("http", "fixture", 8080),
        ciborium::Value::Null,
        vec![],
        Budget::default(),
        categories::by_slug(slug).expect("registered").blast(),
        (2020, 2026),
        None,
    )
}

/// A replay script of `n` exchanges, every one answering `resp`. The runner consumes the
/// script one exchange per probe, so the script must cover the category's full probe list.
fn script(n: usize, resp: &str) -> Vec<(String, String)> {
    (0..n).map(|i| (format!("GET /{i}"), resp.to_string())).collect()
}

#[tokio::test]
async fn recorded_cassette_replays_byte_exact() {
    let probes = categories::by_slug("sqli").expect("registered").probes().expect("payload data");
    let (_dir, exec) = scratch();
    let job = job("sqli");

    let transport = ReplayTransport::new(script(probes.len(), HIT));
    let run = exec::run_job(&transport, &job, &probes, &exec).await.expect("run");
    assert!(!run.confirmations.is_empty(), "the seeded SQL error should confirm");

    let cassette = Cassette::read(&exec.cassettes_dir, &job.id).expect("read back the cassette");
    assert_eq!(cassette.entries.len(), run.exchanges);
    cassette
        .replay(|_i, entry| std::future::ready(Ok(entry.response.clone())))
        .await
        .expect("byte-exact replay");
}

#[tokio::test]
async fn mutated_response_fails_replay_loudly() {
    let probes = categories::by_slug("sqli").expect("registered").probes().expect("payload data");
    let (_dir, exec) = scratch();
    let job = job("sqli");

    let transport = ReplayTransport::new(script(probes.len(), HIT));
    exec::run_job(&transport, &job, &probes, &exec).await.expect("run");

    let cassette = Cassette::read(&exec.cassettes_dir, &job.id).expect("read back the cassette");
    // The environment now answers clean: the record and reality diverge at entry 0.
    let err = cassette
        .replay(|_i, _entry| std::future::ready(Ok(CLEAN.to_string())))
        .await
        .expect_err("a mutated environment must fail replay");
    assert!(err.to_string().contains("diverged"), "unexpected error: {err}");
}

#[tokio::test]
async fn mutated_script_flips_the_verdict() {
    let probes = categories::by_slug("sqli").expect("registered").probes().expect("payload data");
    let (_dir, exec) = scratch();
    let job = job("sqli");

    let transport = ReplayTransport::new(script(probes.len(), HIT));
    let run = exec::run_job(&transport, &job, &probes, &exec).await.expect("run");
    assert!(!run.confirmations.is_empty());

    let cassette = Cassette::read(&exec.cassettes_dir, &job.id).expect("read back the cassette");
    // Mutate the record: the error status becomes clean, and so does the needle.
    let mut mutated = cassette.clone();
    for entry in &mut mutated.entries {
        entry.response = entry
            .response
            .replacen("HTTP/1.1 500 ", "HTTP/1.1 200 ", 1)
            .replace("seeded-sql-error", "ok");
    }
    // Byte-exact replay of the mutated record still passes: it is internally consistent.
    mutated
        .replay(|_i, entry| std::future::ready(Ok(entry.response.clone())))
        .await
        .expect("mutated cassette replays");

    // The mutated script, fed through the runner, confirms nothing.
    let transport = ReplayTransport::new(
        mutated
            .entries
            .iter()
            .enumerate()
            .map(|(i, entry)| (format!("GET /{i}"), entry.response.clone()))
            .collect::<Vec<_>>(),
    );
    let run = exec::run_job(&transport, &job, &probes, &exec).await.expect("run");
    assert!(run.confirmations.is_empty(), "the mutated script must not confirm: {:?}", run.confirmations);
}