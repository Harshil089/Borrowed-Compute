//! HARBOR TOOLS integration tests: the public surface only. Registration
//! determinism and duplicate-id failure, the typed absence contract (version
//! range, checksum ± allow-unpinned, missing flag), the cancelled-run partial
//! ingest, the `Confidence::External` single-variant cap, the degradation-doc
//! completeness matrix, the sandbox degradation record and the bounded fuzz.
//!
//! The fake tools are shell scripts invoked by absolute path — the prober's
//! `resolve` accepts a slash-bearing binary, so no test mutates `PATH` and the
//! suite stays parallel-safe. Windows `CreateProcess` cannot execute a
//! `#!/bin/sh` script, so the tests whose assertions depend on a fake actually
//! running are `cfg(unix)`; the manifest-builder, duplicate-id, doc-coverage
//! and path-escaping tests are platform-neutral and run everywhere.

#![cfg(feature = "harbor-tools")]

use std::path::{Path, PathBuf};

use bc_harbor::harbor::tools::{
    AbsentReason, bwrap_available, register, run_with, Cap, Confidence, Job, Manifest, Observation, RegisterOptions, Sink,
};

// The fakes are POSIX `#!/bin/sh` scripts (below): Windows `CreateProcess`
// cannot execute them, so every import used only by a spawn-dependent test is
// gated with it.
#[cfg(unix)]
use std::collections::BTreeMap;
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use bc_harbor::harbor::tools::{probe_manifest, Capabilities, NullSink, ProbeOptions, ProbedOr};

/// Writes a `#!/bin/sh` script into `dir` and returns its path. On Windows the
/// file exists but cannot run — the spawn-dependent tests are `cfg(unix)`.
fn fake_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write fake tool");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod fake tool");
    }
    path
}

/// A minimal manifest over `binary`, parsed through the real validator.
fn manifest(binary: &str, id: &str, range: &str) -> Manifest {
    Manifest::parse(&format!(
        "id = {id:?}\nbinary = {binary:?}\nversion_range = {range:?}\nlicence = \"MIT\"\noutput_format = \"jsonl\"\nprobe = [{binary:?}, \"-V\"]\n"
    ))
    .expect("test manifest parses")
}

/// A manifest that also declares capability slugs.
fn manifest_with_caps(binary: &str, id: &str, range: &str, caps: &[&str]) -> Manifest {
    let caps = caps.iter().map(|c| format!("{c:?}")).collect::<Vec<_>>().join(", ");
    Manifest::parse(&format!(
        "id = {id:?}\nbinary = {binary:?}\nversion_range = {range:?}\nlicence = \"MIT\"\noutput_format = \"jsonl\"\ncaps = [{caps}]\nprobe = [{binary:?}, \"-V\"]\n"
    ))
    .expect("caps manifest parses")
}

/// Windows temp paths carry backslashes: a raw `probe = ["{binary}"]`
/// interpolation would emit invalid TOML escapes (`\U...`) and every generated
/// manifest would fail to parse on a Windows runner. The builders Debug-quote
/// the binary; the TOML parser is platform-neutral, so this pins the escaping
/// on any host.
#[test]
fn manifest_escapes_windows_paths() {
    let win = r"C:\Users\RUNNER~1\AppData\Local\Temp\.tmpAbCd1234\nmap";
    let m = manifest(win, "winpath", ">=1.0");
    assert_eq!(m.binary, win);
    assert_eq!(m.probe, vec![win.to_string(), "-V".to_string()]);
    let c = manifest_with_caps(win, "wincaps", ">=1.0", &["port_scan"]);
    assert_eq!(c.probe[0], win);
}

/// The `blake3:<hex>` pin of a written file.
#[cfg(unix)]
fn pin_of(path: &Path) -> String {
    format!("blake3:{}", blake3::hash(&std::fs::read(path).expect("read fake tool")))
}

/// A sink that keeps every observation.
struct Collect(Vec<Observation>);

#[async_trait::async_trait]
impl Sink for Collect {
    async fn emit(&mut self, observation: Observation) -> bc_harbor::error::Result<()> {
        self.0.push(observation);
        Ok(())
    }
}

/// 1. Registration is deterministic: 100 rotations of the manifest order yield the
/// same ids, capabilities and absences every time.
#[cfg(unix)]
#[tokio::test]
async fn registration_is_deterministic_under_shuffling() {
    let dir = tempfile::tempdir().unwrap();
    let a = fake_script(dir.path(), "tool-a", "echo \"tool-a 1.0.0\"");
    let b = fake_script(dir.path(), "tool-b", "echo \"tool-b 2.0.0\"");
    let base = vec![
        manifest_with_caps(&a.display().to_string(), "aaa", ">=1.0", &["subdomain_enum"]),
        manifest_with_caps(&b.display().to_string(), "bbb", ">=2.0", &["http_probe"]),
        manifest("/no/such/binary-xyz", "ccc", ">=1.0"),
    ];
    let first = register(&RegisterOptions { allow_unpinned: false, manifests: Some(base.clone()) }).await.unwrap();
    let snapshot = |r: &bc_harbor::harbor::tools::Registry| {
        (r.ids().map(str::to_string).collect::<Vec<_>>(), format!("{:?}", r.capabilities()), r.absent().keys().cloned().collect::<Vec<_>>())
    };
    let want = snapshot(&first);
    for i in 0..100u32 {
        let rotated: Vec<Manifest> = base.iter().cycle().skip(i as usize).take(base.len()).cloned().collect();
        let reg = register(&RegisterOptions { allow_unpinned: false, manifests: Some(rotated) }).await.unwrap();
        assert_eq!(snapshot(&reg), want, "rotation {i} diverged");
    }
    // The two fakes are present, the missing binary is a typed NotFound and stays
    // out of the present set.
    assert_eq!(first.ids().collect::<Vec<_>>(), vec!["aaa", "bbb"]);
    assert!(first.capabilities() == Capabilities::new().with(Cap::SubdomainEnum).with(Cap::HttpProbe));
    assert!(matches!(first.absent().get("ccc"), Some(AbsentReason::NotFound { .. })));
}

/// 2. A hand-built manifest set with a duplicate id fails instead of shadowing.
#[tokio::test]
async fn duplicate_id_fails_registration() {
    let dir = tempfile::tempdir().unwrap();
    let a = fake_script(dir.path(), "tool-a", "echo \"tool-a 1.0.0\"");
    let m1 = manifest(&a.display().to_string(), "same", ">=1.0");
    let m2 = manifest(&a.display().to_string(), "same", ">=1.0");
    let err = register(&RegisterOptions { allow_unpinned: false, manifests: Some(vec![m1, m2]) }).await.unwrap_err();
    assert!(err.to_string().contains("duplicate"), "unexpected error: {err}");
}

/// The duplicate-id check is presence-independent: a duplicated id fails even when
/// the first copy probes absent. This is the Windows fixture case — the `#!`-shebang
/// fakes cannot be launched by CreateProcess (os error 193), so the probe fails on
/// every host, yet the hand-built duplicate must still fail registration.
#[tokio::test]
async fn duplicate_id_fails_even_when_absent() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("definitely-not-here");
    let m1 = manifest(&missing.display().to_string(), "same", ">=1.0");
    let m2 = manifest(&missing.display().to_string(), "same", ">=1.0");
    let err = register(&RegisterOptions { allow_unpinned: false, manifests: Some(vec![m1, m2]) }).await.unwrap_err();
    assert!(err.to_string().contains("duplicate"), "unexpected error: {err}");
}

/// 3. A version outside the manifest's range is a typed absence, never an error.
#[cfg(unix)]
#[tokio::test]
async fn version_out_of_range_is_typed_absence() {
    let dir = tempfile::tempdir().unwrap();
    let script = fake_script(dir.path(), "old-tool", "echo \"old-tool 1.2.3\"");
    let m = manifest(&script.display().to_string(), "old", ">=2.0,<3");
    match probe_manifest(&m, &ProbeOptions::default()).await {
        ProbedOr::Absent(AbsentReason::VersionOutOfRange { found, range }) => {
            assert_eq!(found, "1.2.3");
            assert_eq!(range, ">=2.0,<3");
        }
        other => panic!("expected VersionOutOfRange, got {other:?}"),
    }
}

/// 4. The checksum contract: correct pin present, wrong pin absent, and
/// `--allow-unpinned` downgrades the mismatch to a recorded warning.
#[cfg(unix)]
#[tokio::test]
async fn checksum_pin_mismatch_and_allow_unpinned() {
    let dir = tempfile::tempdir().unwrap();
    let script = fake_script(dir.path(), "pinned", "echo \"pinned 3.0.0\"");
    let binary = script.display().to_string();

    // A correct pin: present.
    let mut m = manifest(&binary, "pinned", ">=1.0");
    m.checksum = Some(pin_of(&script));
    assert!(probe_manifest(&m, &ProbeOptions::default()).await.covers());

    // A wrong pin: absent without allow-unpinned.
    m.checksum = Some("blake3:0000000000000000000000000000000000000000000000000000000000000000".into());
    match probe_manifest(&m, &ProbeOptions::default()).await {
        ProbedOr::Absent(AbsentReason::ChecksumMismatch { .. }) => {}
        other => panic!("expected ChecksumMismatch, got {other:?}"),
    }

    // The same manifest with allow-unpinned: present, warning recorded.
    let probed = probe_manifest(&m, &ProbeOptions { allow_unpinned: true, ..ProbeOptions::default() }).await;
    let p = probed.probed().expect("allow-unpinned keeps the tool present");
    assert_eq!(p.warnings.len(), 1);
    assert!(p.warnings[0].contains("checksum mismatch"));
}

/// 5. A cancelled run is killed and its partial output is still ingested.
#[cfg(unix)]
#[tokio::test]
async fn killed_run_ingests_partial_output() {
    let dir = tempfile::tempdir().unwrap();
    // The child writes a ready marker into its cwd — the run's sandbox dir,
    // the one path bubblewrap leaves writable — so the cancel cannot race
    // ahead of the first write even when the child starts under a real
    // namespace (slow hosts included).
    let script = fake_script(
        dir.path(),
        "slow-nuclei",
        "echo '{\"type\":\"host\",\"url\":\"http://x/1\"}'\ntouch ready\nsleep 5\necho '{\"type\":\"host\",\"url\":\"http://x/2\"}'",
    );
    let m = manifest(&script.display().to_string(), "slow", ">=1.0");
    let mut job = Job::new("http://x");
    job.timeout = Some(30);
    let cancel: Arc<AtomicBool> = job.cancel.clone();
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        loop {
            let mut seen = false;
            if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
                for e in entries.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with("bc-tools-") && e.path().join("ready").exists() {
                        seen = true;
                        break;
                    }
                }
            }
            if seen || start.elapsed() > std::time::Duration::from_secs(15) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        cancel.store(true, Ordering::SeqCst);
    });
    let mut sink = Collect(Vec::new());
    let outcome = run_with(&m, &script.display().to_string(), &job, &mut sink).await.unwrap();
    assert!(outcome.partial, "the cancelled run must be recorded partial");
    assert!(!outcome.ok);
    assert!(outcome.records >= 1, "the pre-cancel line must be ingested");
    assert!(sink.0.iter().all(|o| o.confidence == Confidence::External));
    assert!(sink.0.iter().all(|o| o.target == "http://x"));
}

/// 6. A flag the manifest maps but `--help` does not carry is a typed absence:
/// an upstream rename never becomes a silent zero-result run.
#[cfg(unix)]
#[tokio::test]
async fn missing_flag_is_typed_absence() {
    let dir = tempfile::tempdir().unwrap();
    let script = fake_script(dir.path(), "drifted", "case \"$1\" in\n  -V) echo \"drifted 2.0.0\" ;;\n  --help) echo \"Usage: drifted [-v]\" ;;\nesac");
    let mut m = manifest(&script.display().to_string(), "drifted", ">=1.0");
    m.arg_map = {
        let mut map = BTreeMap::new();
        map.insert("target".to_string(), vec!["-u".to_string(), "{target}".to_string()]);
        map
    };
    match probe_manifest(&m, &ProbeOptions::default()).await {
        ProbedOr::Absent(AbsentReason::MissingFlag { flag }) => assert_eq!(flag, "-u"),
        other => panic!("expected MissingFlag, got {other:?}"),
    }
}

/// 7. `Confidence` is a single variant: the match below compiles only while
/// `External` is the only constructor, and observations carry it unconditionally.
#[test]
fn confidence_is_external_only() {
    let c = Confidence::External;
    let label = match c {
        Confidence::External => "external",
    };
    assert_eq!(label, c.to_string());
    let obs = Observation::new("t", "kind", "target", "blake3:x");
    assert_eq!(obs.confidence, Confidence::External);
    // Read-only by construction: there is no setter, only this projection.
    let project: fn(&Observation) -> Confidence = |o| o.confidence;
    assert_eq!(project(&obs), Confidence::External);
}

/// 8. The degradation doc has exactly one row per capability: the completeness
/// matrix (`docs/harbor_tools/degradation.md`) fails when a cap goes undocumented.
#[test]
fn degradation_doc_covers_every_cap() {
    const DOC: &str = include_str!("../../../docs/harbor_tools/degradation.md");
    let rows: Vec<&str> = DOC.lines().filter(|l| l.starts_with("| `")).collect();
    assert_eq!(rows.len(), Cap::ALL.len(), "one row per capability, no extras");
    for cap in Cap::ALL {
        assert!(DOC.contains(&format!("| `{}` ", cap.slug())), "missing degradation row for {}", cap.slug());
    }
}

/// 9. The sandbox degradation record: the outcome's `sandboxed` flag and the
/// `Registered` record agree, and a host without bwrap records `false` — the
/// run still happened, the degradation is visible, never silent.
#[cfg(unix)]
#[tokio::test]
async fn sandbox_degradation_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let script = fake_script(
        dir.path(),
        "plain",
        "case \"$1\" in\n  -V) echo \"plain 1.0.0\" ;;\n  *) echo '{\"type\":\"host\",\"url\":\"http://x/1\"}' ;;\nesac",
    );
    let m = manifest(&script.display().to_string(), "plain", ">=1.0");
    let reg = register(&RegisterOptions { allow_unpinned: false, manifests: Some(vec![m.clone()]) }).await.unwrap();
    let mut job = Job::new("http://x");
    job.timeout = Some(30);
    let outcome = run_with(&m, &script.display().to_string(), &job, &mut NullSink).await.unwrap();
    assert_eq!(outcome.sandboxed, reg.bwrap());
    let registered = reg.registered();
    assert_eq!(registered.bwrap, reg.bwrap());
    assert_eq!(registered.tools, vec!["plain".to_string()]);
    if !reg.bwrap() {
        // The degraded path this repo's CI runs: temp dir + scrubbed env + rlimits.
        assert!(!outcome.sandboxed);
    }
    assert!(outcome.ok);
    assert_eq!(outcome.records, 1);
}

/// 10. The bwrap-wrapped path, exercised on every host: the child's output
/// survives the wrap and `sandboxed` is true. When the host has no bwrap, this
/// re-execs the test binary with the fixture bwrap (`tests/bin/bwrap`) first on
/// PATH, so the wrapped branch — availability probe, argv wrap, spawn, the
/// `sandboxed` flag, output parsing — runs everywhere; only a kernel that can
/// create namespaces exercises the real binary (a container under seccomp
/// cannot). The degraded branch stays covered by test 9.
#[tokio::test]
async fn wrapped_run_survives_bwrap_when_present() {
    if !bwrap_available() {
        if std::env::var_os("HARBOR_FIXTURE_BWRAP").is_some() {
            // We are inside the re-exec: the fixture was first on PATH, so the
            // probe must have succeeded — a silent pass here would hide a
            // broken fixture.
            panic!("the fixture bwrap on PATH did not answer the availability probe");
        }
        reexec_with_fixture_bwrap();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let script = fake_script(dir.path(), "wrapped", "echo '{\"type\":\"host\",\"url\":\"http://x/1\"}'");
    let m = manifest(&script.display().to_string(), "wrapped", ">=1.0");
    let mut job = Job::new("http://x");
    job.timeout = Some(30);
    let mut sink = Collect(Vec::new());
    let outcome = run_with(&m, &script.display().to_string(), &job, &mut sink).await.unwrap();
    assert!(outcome.sandboxed, "bwrap is present; the run must report the wrap");
    assert!(outcome.ok, "the wrapped child must complete");
    assert_eq!(outcome.records, 1, "the wrapped child's output parses as usual");
}

/// Re-execs this test binary with the fixture bwrap first on PATH and runs only
/// this test inside it; the marker env stops any recursion. No-op where the
/// fixture cannot run (non-unix hosts, missing file): the degraded branch stands.
#[cfg(unix)]
fn reexec_with_fixture_bwrap() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/bin");
    if !fixture.join("bwrap").exists() || std::env::var_os("HARBOR_FIXTURE_BWRAP").is_some() {
        return;
    }
    let path = format!("{}:{}", fixture.display(), std::env::var("PATH").unwrap_or_default());
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "--test-threads=1", "wrapped_run_survives_bwrap_when_present"])
        .env("PATH", path)
        .env("HARBOR_FIXTURE_BWRAP", "1")
        .env("RUST_TEST_NOCAPTURE", "1")
        .output()
        .expect("re-exec with the fixture bwrap");
    assert!(
        out.status.success(),
        "the wrapped branch failed under the fixture bwrap:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[cfg(not(unix))]
fn reexec_with_fixture_bwrap() {}

/// 11. The gate end-to-end: `HarborMode::activate` registers the full catalog on
/// its own thread. Registration degrades but never fails the gate: activation
/// succeeds and every manifest is present or typed-absent.
#[test]
fn gate_activation_registers_the_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let scope = dir.path().join("scope.toml");
    std::fs::write(&scope, "include = [\"app.example.com\"]\n").unwrap();
    let mode = bc_harbor::gate::HarborMode::activate(&scope, &dir.path().join("ev")).expect("activation");
    assert_eq!(mode.status(), bc_harbor::gate::Status::Active);
    let tools = mode.tools();
    let total = tools.ids().count() + tools.absent().len();
    assert_eq!(total, bc_harbor::harbor::tools::catalog().len(), "every manifest is present or typed-absent");
    // The embedded catalog always parses: a BadManifest absence is a bug, not a
    // host condition.
    assert!(
        tools.absent().values().all(|r| !matches!(r, AbsentReason::BadManifest { .. })),
        "the embedded catalog parses everywhere"
    );
    // The gate records the host's sandbox truth, never an aspiration.
    assert_eq!(tools.bwrap(), bwrap_available());
}

/// 12. Bounded fuzz: hostile bytes through every parser format, no panic, no
/// unbounded growth. `HARBOR_FUZZ_SECONDS` raises the budget (60 for the full
/// sweep); the default keeps CI fast.
#[test]
fn fuzz_parsers_are_total() {
    use bc_harbor::harbor::tools::parse::parse_for;
    let seconds: u64 = std::env::var("HARBOR_FUZZ_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(2);
    let formats = ["jsonl", "lines", "nuclei", "httpx", "ffuf", "arjun", "trufflehog", "sqlmap", "unknown"];
    let manifests: Vec<Manifest> = formats
        .iter()
        .map(|f| {
            Manifest::parse(&format!(
                "id = \"fz\"\nbinary = \"/bin/true\"\nversion_range = \">=0.0\"\nlicence = \"MIT\"\noutput_format = {f:?}\nprobe = [\"/bin/true\", \"-V\"]\n"
            ))
            .expect("fuzz manifest parses")
        })
        .collect();
    let start = std::time::Instant::now();
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut rounds = 0u64;
    while start.elapsed().as_secs() < seconds {
        rounds += 1;
        let len = (seed % 8192) as usize;
        let mut bytes = vec![0u8; len];
        for b in &mut bytes {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            *b = (seed >> 33) as u8;
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        for m in &manifests {
            let (obs, _skipped, capped) = parse_for(m, &text, "target", "blake3:fuzz");
            assert!(obs.len() <= 50_000, "record cap breached for format {}", m.output_format);
            assert!(obs.iter().all(|o| o.confidence == Confidence::External));
            assert!(obs.iter().all(|o| o.target == "target"));
            if m.output_format == "unknown" {
                assert!(obs.is_empty(), "unknown formats yield nothing, never a guess");
            }
            assert!(!capped || obs.len() <= 50_000);
        }
    }
    assert!(rounds >= 1);
}