//! The per-category gate for the `tls_config` category: the six-part matrix body parses
//! complete, and the control probe carries no oracles — a control run records evidence,
//! never confirms. The category fires on a socket-level fixture, covered in `nonhttp.rs`.

mod common;

#[test]
fn six_part_body_is_complete() {
    common::six_parts_complete("tls_config");
}

#[test]
fn control_probe_carries_no_oracles() {
    common::control_probe_invariant("tls_config");
}
