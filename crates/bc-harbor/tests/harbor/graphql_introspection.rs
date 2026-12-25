//! The per-category gate for the `graphql_introspection` category: the six-part matrix body parses
//! complete, the probes fire against the seeded fixture and stay quiet against control.

mod common;

#[test]
fn six_part_body_is_complete() {
    common::six_parts_complete("graphql_introspection");
}

#[tokio::test]
async fn fires_on_seed_and_stays_quiet_on_control() {
    common::fires_and_quiet("graphql_introspection").await;
}
