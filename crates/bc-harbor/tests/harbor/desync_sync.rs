//! The per-category gate for the `desync_sync` category: the six-part matrix body parses
//! complete, the probes fire against the seeded fixture and stay quiet against control,
//! and the engine's four smuggling preludes each run against the honest fixture stack
//! without shifting the stream (PART 8).

mod common;

#[test]
fn six_part_body_is_complete() {
    common::six_parts_complete("desync_sync");
}

#[tokio::test]
async fn fires_on_seed_and_stays_quiet_on_control() {
    common::fires_and_quiet("desync_sync").await;
}

/// The four prelude variants the front-end stack must tolerate: each produces distinct
/// pipeline bytes, and the honest fixture (axum/hyper on loopback) never lets the canary
/// cross a request boundary for any of them. A variant that desyncs the honest stack is
/// either an engine bug or a fixture regression.
#[tokio::test]
async fn four_variants_stay_quiet_on_the_honest_fixture() {
    use bc_harbor::transport::desync::{Engine, Mode, Prelude};

    let port = common::fixture::serve(common::fixture::seeded_router()).await;
    let mut seen = std::collections::HashSet::new();
    for prelude in [Prelude::Crlf, Prelude::BogusMethod, Prelude::IncompleteHeader, Prelude::ClMismatch] {
        let mut engine = Engine::new("harbor-canary-9f2e", "canary.example");
        engine.prelude = prelude;
        engine.mode = Mode::H1;
        // Distinct preludes: the four variants must not collapse into one byte string.
        assert!(seen.insert(engine.prelude_bytes()), "duplicate prelude for {prelude:?}");
        let v = engine.detect("127.0.0.1", port, "/desync").await.expect("detect against the fixture");
        assert!(!v.desynced(), "{prelude:?} desynced the honest fixture: conn1: {}", v.conn1_text);
        assert!(!v.conn2_text.contains("harbor-canary-9f2e"), "{prelude:?} leaked two-hop: {}", v.conn2_text);
    }
}