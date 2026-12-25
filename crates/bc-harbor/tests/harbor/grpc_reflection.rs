//! The per-category gate for the `grpc_reflection` category: the six-part matrix body parses
//! complete, the probes fire against the seeded fixture and stay quiet against control.

mod common;

#[test]
fn six_part_body_is_complete() {
    common::six_parts_complete("grpc_reflection");
}

#[tokio::test]
async fn fires_on_seed_and_stays_quiet_on_control() {
    common::fires_and_quiet("grpc_reflection").await;
}
