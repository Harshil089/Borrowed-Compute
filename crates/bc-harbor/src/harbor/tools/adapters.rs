//! The adapter catalog (§4): one [`BinaryAdapter`] per manifest, built from the
//! embedded TOML. The manifests are the flag-drift surface; a rename is a manifest
//! edit plus the probe's `--help` scan, never a code change (§0.5.3).
//!
//! Layout note: the spec's tree lists one file per tool; the catalog keeps every
//! tool in its manifest and this single module, because the per-tool "adapter" is
//! exactly `(manifest, parser)` — splitting 33 near-identical files would add
//! surface without information. `docs/harbor_tools/adding-a-tool.md` documents the
//! flow either way.

use async_trait::async_trait;

use crate::error::{Error, Result};

use super::manifest::Manifest;
use super::probe::{probe_manifest, resolve, ProbedOr, ProbeOptions};
use super::run::{run_with, Job, ToolOutcome};
use super::{Sink, ToolAdapter};

/// The generic adapter: a manifest plus the shared probe/run behaviour.
#[derive(Debug, Clone)]
pub struct BinaryAdapter {
    manifest: Manifest,
}

impl BinaryAdapter {
    /// Builds one adapter from a parsed manifest.
    pub fn new(manifest: Manifest) -> Self {
        Self { manifest }
    }
}

#[async_trait]
impl ToolAdapter for BinaryAdapter {
    fn id(&self) -> &str {
        &self.manifest.id
    }

    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    async fn probe(&self, opts: &ProbeOptions) -> ProbedOr {
        probe_manifest(&self.manifest, opts).await
    }

    async fn run(&self, job: &Job, sink: &mut dyn Sink) -> Result<ToolOutcome> {
        // Re-resolve at run time: a tool can vanish between registration and use,
        // and the job then fails typed rather than the registry stale-mapping it.
        let path = resolve(&self.manifest.binary).ok_or_else(|| Error::data("tool", format!("{}: binary vanished from PATH", self.id())))?;
        run_with(&self.manifest, &path.display().to_string(), job, sink).await
    }
}

/// Builds one binary adapter from a manifest (used by `register`).
pub fn binary(manifest: Manifest) -> BinaryAdapter {
    BinaryAdapter::new(manifest)
}

macro_rules! manifest {
    ($name:literal) => {
        Manifest::parse(include_str!(concat!("manifests/", $name, ".toml"))).unwrap_or_else(|e| panic!("catalog manifest {}: {e}", $name))
    };
}

/// The embedded catalog, in the order PART 4 lists it: recon, content, templates,
/// injection, JavaScript, parameters and GraphQL, deserialization, network and AD,
/// cloud and containers, wordlists. Registration is deterministic in this order.
pub fn catalog() -> Vec<BinaryAdapter> {
    [
        // 4.1 Recon.
        manifest!("subfinder"),
        manifest!("amass"),
        manifest!("dnsx"),
        manifest!("httpx"),
        manifest!("naabu"),
        // 4.2 Content.
        manifest!("ffuf"),
        manifest!("feroxbuster"),
        manifest!("kiterunner"),
        // 4.3 Templates.
        manifest!("nuclei"),
        // 4.4 Injection.
        manifest!("sqlmap"),
        manifest!("commix"),
        manifest!("sstimap"),
        // 4.5 JavaScript.
        manifest!("jsluice"),
        manifest!("sourcemapper"),
        manifest!("trufflehog"),
        // 4.6 Parameters and GraphQL.
        manifest!("arjun"),
        manifest!("clairvoyance"),
        // 4.7 Deserialization.
        manifest!("ysoserial"),
        manifest!("phpggc"),
        // 4.8 Network and AD (post-ex).
        manifest!("nmap"),
        manifest!("getnpusers"),
        manifest!("getuserspns"),
        manifest!("secretsdump"),
        manifest!("certipy"),
        manifest!("netexec"),
        manifest!("ldapsearch"),
        // 4.9 Cloud and container.
        manifest!("aws"),
        manifest!("az"),
        manifest!("gcloud"),
        manifest!("enumerate_iam"),
        manifest!("kubectl"),
        manifest!("kubeletctl"),
        // 4.10 Wordlists.
        manifest!("seclists"),
    ]
    .into_iter()
    .map(BinaryAdapter::new)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_parses_and_is_unique() {
        let catalog = catalog();
        let mut ids: Vec<&str> = catalog.iter().map(|a| a.id()).collect();
        let len = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), len, "duplicate ids in the catalog");
    }

    #[test]
    fn catalog_covers_every_cap() {
        let catalog = catalog();
        let caps: Vec<super::super::Cap> = catalog.iter().flat_map(|a| a.manifest().caps.iter().copied()).collect();
        for cap in crate::harbor::tools::Cap::ALL {
            assert!(caps.contains(&cap), "no catalog tool provides {:?}", cap);
        }
    }
}