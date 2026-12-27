//! The TOML [`Manifest`]: the pinning and flag-drift surface (PART 2.3). `arg_map`
//! is the only place a tool's flags live, so an upstream rename is a manifest edit
//! and the probe's `--help` scan catches it before it becomes a silent zero-result
//! run (PART 0 §0.5.3).

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::error::{Error, Result};

use super::Cap;

/// One tool's manifest.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Manifest {
    /// The tool id: unique across the catalog.
    pub id: String,
    /// The binary name, resolved against `PATH` at probe time.
    pub binary: String,
    /// A semver range (`>=3.1,<4`); no `latest` (PART 0 §0.4).
    pub version_range: String,
    /// The pinned `blake3:<hex>` of the binary. `None` records the computed checksum
    /// at registration instead (first pin); a `Some` that mismatches is absent
    /// unless `--allow-unpinned`.
    #[serde(default)]
    pub checksum: Option<String>,
    /// The licence, recorded on the manifest as required (§0.4).
    pub licence: String,
    /// The output format the parser keys on: `jsonl`, `lines`, `httpx`, `nuclei`,
    /// `ffuf`, `sqlmap`, `arjun`, `trufflehog`, `mcp`.
    pub output_format: String,
    /// The caps the tool provides when present.
    #[serde(default)]
    pub caps: Vec<Cap>,
    /// The flag map: role name → argv pieces, `{target}`-style placeholders allowed.
    #[serde(default)]
    pub arg_map: BTreeMap<String, Vec<String>>,
    /// The rate-limit flag, fed from the budget bucket (§2.5).
    #[serde(default)]
    pub rate_flag: Option<Vec<String>>,
    /// The concurrency flag.
    #[serde(default)]
    pub concurrency_flag: Option<Vec<String>>,
    /// The timeout flag.
    #[serde(default)]
    pub timeout_flag: Option<Vec<String>>,
    /// The probe argv: run it, parse a version from its output (§2.4).
    pub probe: Vec<String>,
    /// True when per-run startup dominates and the tool keeps its internal
    /// concurrency; false when the harness forces `-c 1` and parallelizes itself
    /// (§2.5). The manifest declares which.
    #[serde(default)]
    pub owns_parallelism: bool,
    /// `Some("mcp")` for MCP-transport tools (PART 7).
    #[serde(default)]
    pub transport: Option<String>,
    /// MCP tools: server tool name → cap slug. Local binaries leave this empty.
    #[serde(default)]
    pub mcp_caps: BTreeMap<String, String>,
}

impl Manifest {
    /// Parses one manifest from TOML text, validating caps and the version range.
    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Self = toml::from_str(text).map_err(|e| Error::data("manifest", e.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Checks the invariants: non-empty id and binary, a parsable version range,
    /// known caps and a `probe` argv.
    fn validate(&self) -> Result<()> {
        if self.id.is_empty() {
            return Err(Error::data("manifest", "empty id"));
        }
        if self.binary.is_empty() {
            return Err(Error::data("manifest", format!("{}: empty binary", self.id)));
        }
        self.version_req()?;
        if self.probe.is_empty() {
            return Err(Error::data("manifest", format!("{}: empty probe argv", self.id)));
        }
        Ok(())
    }

    /// The parsed [`semver::VersionReq`] of `version_range`.
    pub fn version_req(&self) -> Result<semver::VersionReq> {
        semver::VersionReq::parse(&self.version_range).map_err(|e| Error::data("manifest", format!("{}: {e}", self.id)))
    }

    /// Every literal flag token (`-…`, `--…`) across `arg_map`, the rate,
    /// concurrency and timeout flags: the set the `--help` scan must find (§2.4).
    pub fn flags(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .arg_map
            .values()
            .flatten()
            .chain(self.rate_flag.iter().flatten())
            .chain(self.concurrency_flag.iter().flatten())
            .chain(self.timeout_flag.iter().flatten())
            .filter(|piece| piece.starts_with('-') && !piece.starts_with('{'))
            .cloned()
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Expands one `arg_map` entry's pieces, substituting `{key}` placeholders from
    /// `values`. Pieces without placeholders pass through untouched.
    pub fn expand(&self, role: &str, values: &BTreeMap<String, String>) -> Vec<String> {
        self.arg_map
            .get(role)
            .map(|pieces| {
                pieces
                    .iter()
                    .map(|piece| {
                        let mut out = piece.clone();
                        for (key, value) in values {
                            out = out.replace(&format!("{{{key}}}"), value);
                        }
                        out
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}