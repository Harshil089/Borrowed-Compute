//! HARBOR POST integration tests: the public surface only — dialect fixtures, the
//! framing verdict, the PE gate, activation fail-closed rules, the cleanup manifest,
//! the chain walk, the 64 KiB blind round-trip and one end-to-end climb over the
//! reference local wire.

#![cfg(feature = "harbor-post")]

use bc_harbor::finding::{Finding, Primitive};
use bc_harbor::harbor_post::channel::Dialect;
use bc_harbor::harbor_post::frame;
use bc_harbor::harbor_post::pe::{self, PeClass};
use bc_harbor::harbor_post::{self, PostOptions, PostRung, Record};

#[test]
fn dialect_quote_fixtures_are_byte_exact() {
    use bc_harbor::harbor_post::dialect;
    // Bash: single quotes, embedded `'` closes/escapes/reopens.
    assert_eq!(dialect::bash::quote("a"), "'a'");
    assert_eq!(dialect::bash::quote("a'b"), r"'a'\''b'");
    assert_eq!(dialect::bash::quote(""), "''");
    assert_eq!(dialect::bash::quote("$(id)"), "'$(id)'");
    // POSIX sh shares the bash rule.
    assert_eq!(dialect::sh::quote("a'b"), r"'a'\''b'");
    // PowerShell: single quotes, embedded `'` doubled.
    assert_eq!(dialect::powershell::quote("a'b"), "'a''b'");
    assert_eq!(dialect::powershell::quote("$env:x"), "'$env:x'");
    // Python: double quotes with C-style escapes.
    assert_eq!(dialect::python::quote("a"), "\"a\"");
    assert_eq!(dialect::python::quote("a\"b"), "\"a\\\"b\"");
    assert_eq!(dialect::python::quote("a\\b"), "\"a\\\\b\"");
    assert_eq!(dialect::python::quote("a\nb"), "\"a\\nb\"");
    // cmd.exe: the fixture tables live per module; the dispatcher agrees with it.
    assert_eq!(dialect::quote(Dialect::Cmd, "a"), dialect::cmd::quote("a"));
}

#[test]
fn wrap_carries_both_markers_for_every_dialect() {
    for d in Dialect::ALL {
        let w = d.wrap("id", "ab12cd34ef56");
        assert!(w.contains("HPRBab12cd34ef56"), "{d}: begin marker missing");
        assert!(w.contains("HPREab12cd34ef56"), "{d}: end marker missing");
    }
}

#[test]
fn echo_identical_is_inconclusive() {
    assert_eq!(frame::execution_proof("id", "id"), frame::ExecutionProof::Inconclusive);
    assert_eq!(frame::execution_proof("", "id"), frame::ExecutionProof::Failed);
    assert_eq!(frame::execution_proof("uid=0(root)", "id"), frame::ExecutionProof::Proved);
}

#[test]
fn pe2_refused_at_default_ceiling() {
    // The canonical acceptance check: PE2 at the default (PE1) ceiling refuses.
    assert!(pe::admits("tee /tmp/x", PeClass::Pe2, PeClass::Pe1, false).is_err());
    // Under a PE2 ceiling a write verb passes; an unlisted verb needs --allow-arbitrary.
    assert!(pe::admits("tee /tmp/x", PeClass::Pe2, PeClass::Pe2, false).is_ok());
    assert!(pe::admits("nc host 4444", PeClass::Pe2, PeClass::Pe2, false).is_err());
    assert!(pe::admits("nc host 4444", PeClass::Pe2, PeClass::Pe2, true).is_ok());
    // Never-by-default verbs refuse without arbitrary, even at PE4.
    assert!(pe::admits("rm /tmp/x", PeClass::Pe4, PeClass::Pe4, false).is_err());
    assert!(pe::admits("rm /tmp/x", PeClass::Pe4, PeClass::Pe4, true).is_ok());
}

#[test]
fn activation_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    // A finding without a primitive refuses.
    let f = Finding { id: "f1".into(), ..Finding::default() };
    assert!(harbor_post::activate_with(f, &dir.path().join("scope.toml"), dir.path(), PostOptions::default()).is_err());
    // A finding with an unknown dialect refuses.
    let f = Finding { id: "f2".into(), primitive: Some(Primitive::CmdInject { injection_point: "/x".into(), dialect: "brainfuck".into() }), ..Finding::default() };
    assert!(harbor_post::activate_with(f, &dir.path().join("scope.toml"), dir.path(), PostOptions::default()).is_err());
    // A known dialect activates.
    let f = Finding { id: "f3".into(), primitive: Some(Primitive::CmdInject { injection_point: "/x".into(), dialect: "bash".into() }), ..Finding::default() };
    assert!(harbor_post::activate_with(f, &dir.path().join("scope.toml"), dir.path(), PostOptions::default()).is_ok());
}

#[test]
fn cleanup_manifest_read_only_session_says_so() {
    let m = harbor_post::build_manifest("f1", bc_harbor::harbor_post::ephemeral::Ephemeral::Container, &[], &[]);
    assert!(m.entries.is_empty());
    assert!(m.note.contains("read-only"));
}

#[test]
fn chain_walks_back_to_the_head() {
    let rec = |stage: &str, prev: Option<usize>, origin: &str| Record { stage: stage.into(), name: "n".into(), detail: String::new(), command: None, pe: "PE1".into(), sent: None, received: None, proof: None, prev, origin: origin.into() };
    let ok = vec![rec("G-01", None, "f1"), rec("G-02", Some(0), "f1"), rec("G-03", Some(1), "f1")];
    assert_eq!(harbor_post::verify_chain(&ok, "f1").unwrap(), 3);
    let foreign = vec![rec("G-01", None, "f1"), rec("G-02", Some(0), "f2")];
    assert!(harbor_post::verify_chain(&foreign, "f1").is_err());
    let forward = vec![rec("G-01", None, "f1"), rec("G-02", Some(9), "f1")];
    assert!(harbor_post::verify_chain(&forward, "f1").is_err());
}

#[test]
fn blind_round_trip_64k_survives_dns_labels() {
    let payload: Vec<u8> = (0..65_536u32).map(|i| (i % 251) as u8).collect();
    let labels = harbor_post::impact::dns_labels(&payload, "hpr.example", usize::MAX);
    assert_eq!(labels.len(), 65_536usize.div_ceil(30));
    assert!(labels.iter().all(|l| l.split('.').next().unwrap().len() <= 63));
    let back = harbor_post::impact::dns_reassemble(&labels).unwrap();
    assert_eq!(back, payload);
}

#[tokio::test]
async fn end_to_end_climb_over_the_local_wire() {
    let dir = tempfile::tempdir().unwrap();
    let evidence = dir.path().join("evidence");
    std::fs::create_dir_all(&evidence).unwrap();

    let f = Finding { id: "f1".into(), category: "cmd_injection".into(), asset_fingerprint: "fp".into(), primitive: Some(Primitive::CmdInject { injection_point: "/cgi-bin/x".into(), dialect: "bash".into() }), ..Finding::default() };
    harbor_post::save_findings(&evidence, std::slice::from_ref(&f)).unwrap();

    let activation = harbor_post::activate("f1", &dir.path().join("scope.toml"), &evidence, PostOptions::default()).unwrap();
    let mut mode = activation.bind(std::sync::Arc::new(harbor_post::LocalWire)).unwrap();
    let report = mode.climb(PostRung::P1).await.unwrap();

    // Records exist, the chain verifies, and the artifacts landed under the evidence root.
    assert!(!report.records.is_empty());
    assert_eq!(report.verified, report.records.len());
    assert!(evidence.join("post.json").exists());
    assert!(evidence.join("cleanup.json").exists());
    assert!(evidence.join("cleanup.md").exists());
    assert!(evidence.join("post-audit.jsonl").exists());
    // The ladder is cumulative: P1 runs the first three stages only.
    assert!(report.stages.iter().all(|s| ["G-01", "G-02", "G-03"].contains(&s.as_str())));
}