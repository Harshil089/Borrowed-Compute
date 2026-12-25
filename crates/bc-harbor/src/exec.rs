//! The executor: runs a job's probes through the transport stack, evaluates the oracles
//! against the evidence, stores redacted artifacts in the CAS, writes the cassette, and
//! collects the confirmations a [`Finding`] is built from.
//!
//! Roles order the run: baseline probes are recorded first (the responses a diff oracle
//! compares against), control probes mark the clean run, and normal probes' oracles are
//! evaluated. One confirmation per fired family — the first probe that fires a family
//! represents it — so a finding never double-counts one signal.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use crate::cassettes::{Cassette, Entry};
use crate::cas::{redact, Cas, EvidenceKind};
use crate::categories::{Probe, Role};
use crate::error::Result;
use crate::finding::{Confirmation, Finding, Hash};
use crate::job::Job;
use crate::oracle::{delta_verdict, evaluate, timing_verdict, Evidence, Family, Verdict};
use crate::transport::{Request, Transport};

/// What a run needs beyond the job and the probes.
#[derive(Debug, Clone)]
pub struct Exec {
    /// The evidence store; artifacts land redacted.
    pub cas: Arc<Cas>,
    /// Where the job's cassette is written.
    pub cassettes_dir: PathBuf,
    /// The pinned fingerprint profile name, recorded in every cassette entry.
    pub profile: String,
    /// Redact secrets before they land in the CAS and the cassette (PART 5); the CLI's
    /// `--no-redact` turns it off.
    pub redact: bool,
}

/// The outcome of one job run.
#[derive(Debug)]
pub struct JobRun {
    /// One confirmation per fired family, in fire order.
    pub confirmations: Vec<Confirmation>,
    /// Baseline artifact hashes (request, response per baseline probe).
    pub baseline: Vec<Hash>,
    /// Control artifact hashes.
    pub control: Vec<Hash>,
    /// Exchanges recorded in the cassette.
    pub exchanges: usize,
    /// Oracles that could not decide (PART 5 §5.3): `family/probe` labels. Never
    /// rounded to quiet; the scheduler re-queues, three attempts, then inconclusive.
    pub inconclusive: Vec<String>,
}

/// Redacts `text` when the exec is redacting; otherwise passes it through.
fn redacted(exec: &Exec, text: &str) -> String {
    if exec.redact { redact(text) } else { text.to_string() }
}

/// Runs every probe in order through `transport`, recording evidence as it goes.
pub async fn run_job(transport: &dyn Transport, job: &Job, probes: &[Probe], exec: &Exec) -> Result<JobRun> {
    let mut cassette = Cassette { job: job.id.clone(), entries: Vec::new() };
    let mut baseline: Vec<Hash> = Vec::new();
    let mut control: Vec<Hash> = Vec::new();
    let mut baseline_evs: Vec<Evidence> = Vec::new();
    let mut confirmations: Vec<Confirmation> = Vec::new();
    let mut inconclusive: Vec<String> = Vec::new();
    let mut fired_families: HashSet<Family> = HashSet::new();

    for probe in probes {
        let mut req = probe.to_request(&job.asset.host);
        // The asset carries the scoped port; 0 means "the transport's default"
        // (80 for HTTP, 53 for DNS, 8009/9000 for AJP/FastCGI, 443 for TLS).
        req.port = job.asset.port;
        let req_text = request_text(&req);
        let resp = transport.round_trip(&req).await?;
        let resp_text = resp.to_http_text();

        // Evidence into the CAS, redacted before it lands unless the exec says not to;
        // the cassette carries the same text, so a replay never re-leaks what the CAS holds.
        let req_red = redacted(exec, &req_text);
        let resp_red = redacted(exec, &resp_text);
        let req_hash = exec.cas.store(EvidenceKind::Request, req_red.as_bytes())?;
        let resp_hash = exec.cas.store(EvidenceKind::Response, resp_red.as_bytes())?;
        cassette.entries.push(Entry { profile: exec.profile.clone(), request: req_red, response: resp_red, wall_ms: resp.wall_ms });

        let ev = Evidence { status: resp.status, headers: resp.headers.clone(), body: resp.body.clone(), wall_ms: resp.wall_ms };

        match probe.role {
            Role::Baseline => {
                baseline.push(req_hash);
                baseline.push(resp_hash);
                baseline_evs.push(ev);
                continue;
            }
            Role::Control => {
                control.push(req_hash);
                control.push(resp_hash);
                continue;
            }
            Role::Normal => {}
        }

        // Evaluate every oracle; the first probe that fires a family represents it, so
        // later probes never double-count a family. Delta families evaluate against the
        // recorded baselines (PART 5 §5.2–5.3); timing families repeat the request to
        // build the full series (§5.4), kept in the cassette.
        for spec in probe.oracles.iter() {
            let verdict = if spec.family.is_delta() {
                if spec.family == Family::TimingDelta {
                    let n = usize::try_from(spec.samples.max(5)).unwrap_or(5);
                    let mut series = vec![ev.wall_ms];
                    for _ in 1..n {
                        let extra = transport.round_trip(&req).await?;
                        let extra_req = redacted(exec, &request_text(&req));
                        let extra_resp = redacted(exec, &extra.to_http_text());
                        exec.cas.store(EvidenceKind::Request, extra_req.as_bytes())?;
                        exec.cas.store(EvidenceKind::Response, extra_resp.as_bytes())?;
                        cassette.entries.push(Entry { profile: exec.profile.clone(), request: extra_req, response: extra_resp, wall_ms: extra.wall_ms });
                        series.push(extra.wall_ms);
                    }
                    let bseries: Vec<u64> = baseline_evs.iter().map(|b| b.wall_ms).collect();
                    timing_verdict(&series, &bseries, spec.significance)
                } else {
                    delta_verdict(spec, &ev, &baseline_evs)
                }
            } else if spec.family == Family::Diff {
                // A diff fires when the response differs from every recorded baseline.
                if baseline_evs.is_empty() {
                    Verdict::Inconclusive
                } else if baseline_evs.iter().all(|b| b.status != ev.status || b.body != ev.body) {
                    Verdict::Fired
                } else {
                    Verdict::Quiet
                }
            } else if evaluate(spec, &ev)? {
                Verdict::Fired
            } else {
                Verdict::Quiet
            };

            match verdict {
                Verdict::Fired => {
                    if fired_families.insert(spec.family) {
                        confirmations.push(Confirmation {
                            family: spec.family,
                            strength: spec.strength,
                            probe: probe.name.clone(),
                            evidence: vec![req_hash.clone(), resp_hash.clone()],
                        });
                    }
                }
                Verdict::Quiet => {}
                Verdict::Inconclusive => inconclusive.push(format!("{:?}/{}", spec.family, probe.name)),
            }
        }
    }

    cassette.write(&exec.cassettes_dir)?;
    Ok(JobRun { confirmations, baseline, control, exchanges: cassette.entries.len(), inconclusive })
}

/// Builds the validated [`Finding`] from a run's confirmations and artifacts.
pub fn finding(category: &str, asset_fingerprint: &str, run: &JobRun) -> Result<Finding> {
    Finding::new(category, asset_fingerprint, run.confirmations.clone(), run.baseline.clone(), run.control.clone())
}

/// The request as raw HTTP text, for redaction and the cassette.
pub fn request_text(req: &Request) -> String {
    let mut out = format!("{} {} HTTP/1.1\r\nHost: {}\r\n", req.method, req.path, req.host_header());
    for (name, value) in &req.headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(&String::from_utf8_lossy(&req.body));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::categories;
    use crate::job::{AssetRef, Budget, Job, JobKind};
    use crate::oracle::{OracleSpec, Signal, Strength};
    use crate::policy::Blast;
    use crate::transport::ReplayTransport;

    fn job() -> Job {
        Job::plan(
            JobKind::InjectProbe,
            "sqli",
            &AssetRef::new("http", "fixture", 8080),
            ciborium::Value::Text("p".into()),
            vec![],
            Budget::default(),
            Blast::R0,
            (2020, 2026),
            None,
        )
    }

    fn exec(cas: &Arc<Cas>) -> Exec {
        Exec { cas: cas.clone(), cassettes_dir: cas.root().join("cassettes"), profile: "chrome".into(), redact: true }
    }

    #[tokio::test]
    async fn sqli_run_confirms_and_records() {
        let cas = Arc::new(Cas::open(tempfile::tempdir().unwrap().path()).unwrap());
        let probes = categories::by_slug("sqli").unwrap().probes().unwrap();
        // Every probe hits the seeded error echo.
        let hit = "HTTP/1.1 500 ERR\r\nContent-Type: text/plain\r\n\r\nseeded-sql-error: syntax";
        let transport = ReplayTransport::new((0..probes.len()).map(|i| (format!("GET /{i}"), hit.into())).collect::<Vec<_>>());
        let j = job();
        let run = run_job(&transport, &j, &probes, &exec(&cas)).await.unwrap();
        // One confirmation per fired family: injection (strong) + information_disclosure.
        assert_eq!(run.confirmations.len(), 2);
        assert!(run.confirmations.iter().any(|c| c.family == Family::Injection && c.strength == Strength::Strong));
        assert_eq!(run.exchanges, probes.len());
        // The cassette landed and replays byte-exact.
        let cassette = Cassette::read(&cas.root().join("cassettes"), &j.id).unwrap();
        assert_eq!(cassette.entries.len(), probes.len());
        assert!(cassette.entries[0].request.contains("HTTP/1.1"));
    }

    #[tokio::test]
    async fn miss_yields_no_confirmations() {
        let cas = Arc::new(Cas::open(tempfile::tempdir().unwrap().path()).unwrap());
        let probes = categories::by_slug("sqli").unwrap().probes().unwrap();
        let clean = "HTTP/1.1 200 OK\r\n\r\nok";
        let transport = ReplayTransport::new((0..probes.len()).map(|i| (format!("GET /{i}"), clean.into())).collect::<Vec<_>>());
        let run = run_job(&transport, &job(), &probes, &exec(&cas)).await.unwrap();
        assert!(run.confirmations.is_empty());
    }

    #[tokio::test]
    async fn diff_family_needs_baseline_and_control() {
        let cas = Arc::new(Cas::open(tempfile::tempdir().unwrap().path()).unwrap());
        let probe = |name: &str, role: Role| Probe {
            name: name.into(),
            method: "GET".into(),
            path: "/x".into(),
            role,
            headers: vec![],
            body: String::new(),
            oracles: vec![
                OracleSpec::new(Family::Diff, Strength::Strong, Signal::Absent, "differs"),
                OracleSpec::new(Family::Configuration, Strength::Weak, Signal::StatusEq { code: 200 }, "ok"),
            ],
        };
        let probes = vec![
            probe("baseline", Role::Baseline),
            probe("control", Role::Control),
            probe("normal", Role::Normal),
        ];
        let transport = ReplayTransport::new(vec![
            ("GET /a".into(), "HTTP/1.1 200 OK\r\n\r\nbaseline-body".into()),
            ("GET /b".into(), "HTTP/1.1 200 OK\r\n\r\ncontrol-body".into()),
            ("GET /c".into(), "HTTP/1.1 200 OK\r\n\r\nchanged-body".into()),
        ]);
        let run = run_job(&transport, &job(), &probes, &exec(&cas)).await.unwrap();
        assert_eq!(run.baseline.len(), 2);
        assert_eq!(run.control.len(), 2);
        // The diff fired (response differs from the baseline) plus the configuration hit.
        assert!(run.confirmations.iter().any(|c| c.family == Family::Diff));
        // And the finding validates with both artifact sets present.
        let f = finding("hdr", "fp", &run).unwrap();
        assert!(f.validate().is_ok());
    }

    #[tokio::test]
    async fn secret_headers_are_redacted_before_the_cas() {
        let cas = Arc::new(Cas::open(tempfile::tempdir().unwrap().path()).unwrap());
        let probes = categories::by_slug("jwt_none").unwrap().probes().unwrap();
        let transport = ReplayTransport::new((0..probes.len()).map(|i| {
            (format!("GET /{i}"), "HTTP/1.1 200 OK\r\n\r\nseeded-jwt-accepted".into())
        }).collect::<Vec<_>>());
        let j = job();
        let run = run_job(&transport, &j, &probes, &exec(&cas)).await.unwrap();
        assert_eq!(run.confirmations.len(), 1);
        // The recorded request keeps the bearer scheme but not the token.
        let cassette = Cassette::read(&cas.root().join("cassettes"), &j.id).unwrap();
        assert!(cassette.entries[0].request.contains("Bearer <redacted>"));
        assert!(!cassette.entries[0].request.contains("seeded-none-jwt"));
    }
}