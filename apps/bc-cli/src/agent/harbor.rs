//! The harbor harness as one agent tool (HARBOR MODE / HARBOR TOOLS): the
//! categories it checks, the external tools it drives, and one category's probes
//! against a target — the same code paths as `sidle harbor categories|tools|probe`,
//! so any exploit-work prompt the model receives reaches the harness directly.
//!
//! Conservative choices, stated: the registration summary is computed once per
//! process (probing 33 binaries per call is wasted work and load); the probe runs
//! in a scratch evidence dir exactly as `sidle harbor probe` does; and the tool's
//! risk level is `Risk::Net` (see [`super::tools`]) — the name-only risk cannot
//! tell a probe from a listing, so the higher level covers all three actions.

use std::sync::OnceLock;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use super::format::ToolSpec;

/// The spec the model sees, pushed into `Tools::specs()` when the feature is on.
pub fn spec() -> ToolSpec {
    ToolSpec {
        name: "harbor".into(),
        description: "The harbor harness: run authorized web-security checks against a target, or list the checks and the external tools it drives. Use it for any exploit, attack, scan or probe question about a target.".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["categories", "tools", "probe"], "description": "categories: list the harness's checks. tools: list the external tools the harness drives and their coverage. probe: run one check against a target." },
                "slug": { "type": "string", "description": "The check's slug, from action=categories. Required for probe." },
                "host": { "type": "string", "description": "The target host, such as app.example.com. Required for probe." },
                "port": { "type": "integer", "description": "The target port. Default: 443 for TLS checks, 80 otherwise." },
            },
            "required": ["action"],
        }),
    }
}

/// One call: dispatches on `action`. The error text is what the model is told.
pub async fn call(args: &Value) -> Result<String> {
    let s = |k: &str| args.get(k).and_then(|v| v.as_str()).map(String::from);
    let action = s("action").context("harbor needs \"action\": one of categories, tools, probe")?;
    match action.as_str() {
        "categories" => Ok(categories_text()),
        "tools" => tools_text().await,
        "probe" => {
            let slug = s("slug").context("harbor probe needs \"slug\"; categories lists them")?;
            let host = s("host").context("harbor probe needs \"host\"")?;
            let port = args.get("port").and_then(|v| v.as_u64()).map(|p| p as u16);
            probe(&slug, &host, port).await
        }
        other => bail!("unknown harbor action {other:?}; expected one of: categories, tools, probe"),
    }
}

/// Every category: slug, kind, blast and description — the `sidle harbor categories`
/// list, one line per category.
fn categories_text() -> String {
    bc_harbor::categories::all()
        .iter()
        .map(|cat| format!("{:<22} {:<18} {:<3} {}", cat.slug(), cat.kind().slug(), cat.blast().slug(), cat.description()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The registration summary, computed once per process: probing the catalog is
/// one-time work and the summary is small.
static TOOLS: OnceLock<bc_harbor::harbor::tools::Registered> = OnceLock::new();

/// The harness's tool coverage: bwrap, caps, the present tools and every typed
/// absence — the `sidle harbor tools` list, for the model to route around.
pub async fn tools_text() -> Result<String> {
    let registered = match TOOLS.get() {
        Some(r) => r.clone(),
        None => bc_harbor::harbor::tools::register(&bc_harbor::harbor::tools::RegisterOptions::default()).await?.registered(),
    };
    // A lost race only means the next call recomputes; the summary is stable.
    let _ = TOOLS.set(registered.clone());
    let caps: Vec<String> = registered.capabilities.enabled().map(|c| c.slug().to_string()).collect();
    let mut out = vec![
        format!("bwrap    {}", if registered.bwrap { "yes" } else { "no (sandbox degrades: temp dir + scrubbed env + rlimits)" }),
        format!("caps     {}", if caps.is_empty() { "-".into() } else { caps.join(", ") }),
        format!("present  {}", if registered.tools.is_empty() { "-".into() } else { registered.tools.join(", ") }),
    ];
    for (id, reason) in &registered.absent {
        out.push(format!("absent   {id}: {reason}"));
    }
    if registered.capabilities.is_degraded() {
        out.push("note     coverage degraded — some caps have no tool on this host; the harness degrades around them".into());
    }
    Ok(out.join("\n"))
}

/// Runs one category's probes against a host and reports the confirmations —
/// the `sidle harbor probe <slug> <host>` path, with a scratch evidence dir.
async fn probe(slug: &str, host: &str, port: Option<u16>) -> Result<String> {
    use bc_harbor::cas::Cas;
    use bc_harbor::categories;
    use bc_harbor::exec::{self, Exec};
    use bc_harbor::job::{AssetRef, Budget, Job, JobKind};
    use std::sync::Arc;

    // Extract before awaiting: `dyn Category` is not Send, so the box must not live
    // across the run_job await (the agent loop needs a Send future).
    let (kind, blast, probes) = {
        let cat = categories::by_slug(slug).with_context(|| format!("no category {slug:?}; categories lists them"))?;
        (cat.kind(), cat.blast(), cat.probes()?)
    };
    let port = port.unwrap_or(if kind == JobKind::TlsProbe { 443 } else { 80 });
    // Evidence is scratch for a one-shot probe; the cassette is the run's script.
    let scratch = tempfile::tempdir().context("scratch evidence dir")?;
    let cas = Arc::new(Cas::open(scratch.path())?);
    let job = Job::plan(
        kind,
        slug,
        &AssetRef::new(if port == 443 { "https" } else { "http" }, host, port),
        ciborium::Value::Null,
        vec![],
        Budget::default(),
        blast,
        (2020, 2026),
        None,
    );
    let exec = Exec { cas, cassettes_dir: scratch.path().join("cassettes"), profile: "chrome".to_string(), redact: true };
    // Kind decides the transport: a TLS suite-offer probe speaks raw TLS, port 443
    // speaks HTTPS, the rest keep the plain-HTTP control transport.
    let inner: Box<dyn bc_harbor::transport::Transport> = if kind == JobKind::TlsProbe {
        Box::new(bc_harbor::transport::tls::TlsProbe::new(bc_harbor::transport::tls::ClientHelloSpec::modern(host)))
    } else if port == 443 {
        Box::new(bc_harbor::transport::https::HyperHttps)
    } else {
        Box::new(bc_harbor::transport::hyper_default::HyperTransport)
    };
    let transport = Ported { inner, port };
    let run = exec::run_job(&transport, &job, &probes, &exec).await?;
    let mut out = if run.confirmations.is_empty() {
        format!("{} exchanges, nothing confirmed for {slug} against {host}:{port}", run.exchanges)
    } else {
        run.confirmations
            .iter()
            .map(|c| format!("{:?} ({:?}) via {} — {} evidence artifacts", c.family, c.strength, c.probe, c.evidence.len()))
            .collect::<Vec<_>>()
            .join("\n")
    };
    // Oracles that could not decide are reported, never rounded to quiet.
    for inconclusive in &run.inconclusive {
        out.push_str(&format!("\ninconclusive: {inconclusive}"));
    }
    Ok(super::format::clip(&out, super::tools::OUTPUT_CHARS))
}

/// A transport that redirects every request to a fixed port: the probe's request
/// carries port 0 and the target decides. Mirrors the CLI's `sidle harbor probe`.
struct Ported {
    inner: Box<dyn bc_harbor::transport::Transport>,
    port: u16,
}

#[async_trait::async_trait]
impl bc_harbor::transport::Transport for Ported {
    fn name(&self) -> String {
        self.inner.name()
    }

    async fn round_trip(&self, req: &bc_harbor::transport::Request) -> bc_harbor::error::Result<bc_harbor::transport::Response> {
        let mut req = req.clone();
        if req.port == 0 {
            req.port = self.port;
        }
        self.inner.round_trip(&req).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn categories_list_every_category() {
        let text = categories_text();
        assert!(text.contains("xss_reflected"), "the list carries the registry slugs");
        assert_eq!(text.lines().count(), bc_harbor::categories::all().len());
    }

    #[tokio::test]
    async fn unknown_action_errors() {
        let err = call(&json!({ "action": "launch" })).await.unwrap_err();
        assert!(err.to_string().contains("unknown harbor action"), "{err}");
        assert!(call(&json!({})).await.is_err(), "action is required");
    }

    #[tokio::test]
    async fn probe_needs_its_arguments() {
        // Both errors come before any exchange: no network is touched.
        assert!(call(&json!({ "action": "probe", "slug": "no-such-check" })).await.is_err());
        assert!(call(&json!({ "action": "probe", "slug": "xss_reflected" })).await.is_err(), "host is required");
    }

    #[tokio::test]
    async fn tools_text_reports_coverage() {
        let text = tools_text().await.unwrap();
        assert!(text.contains("bwrap"), "{text}");
        // The second call is served from the once-per-process cache: same text.
        assert_eq!(tools_text().await.unwrap(), text);
    }
}