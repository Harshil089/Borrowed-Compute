//! The `harbor.toml` config (PART 9): the committed shape lives in `harbor.example.toml`
//! at the repo root; the operator's `harbor.toml` is git-ignored. Parsing is strict — a
//! malformed file, a missing `scope`, or an unknown blast ceiling is an error, never a
//! default that widens reach.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::policy::Blast;

/// The parsed config.
#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    /// The scope file the activation reads (fail-closed: it must exist and parse).
    pub scope: PathBuf,
    /// The evidence root: CAS, cassettes, HALTED file, report.
    pub evidence: PathBuf,
    /// Optional `--blast-ceiling` equivalent: `R0`..`R4`. Only lowers.
    #[serde(default)]
    pub blast_ceiling: Option<String>,
    /// Extra read-only hosts, merged with the scope file's `read_only` list.
    #[serde(default)]
    pub read_only: Vec<String>,
    /// Explicit out-of-scope opt-in (PART 8): logged and noted, never silent.
    #[serde(default)]
    pub allow_out_of_scope: bool,
    /// The registered tool set (HARBOR TOOLS): recorded at activation, never read
    /// from the file — registration belongs to the run, not the config. `None` when
    /// the feature is off or activation has not recorded it yet.
    #[cfg(feature = "harbor-tools")]
    #[serde(skip)]
    pub tools: Option<crate::harbor::tools::Registered>,
    /// Requests per second per host; default 5.
    #[serde(default = "default_rps")]
    pub rps: u32,
    /// Concurrent requests per host; default 10.
    #[serde(default = "default_concurrent")]
    pub concurrent: u32,
    /// Response bytes per day per host; default 200 MB.
    #[serde(default = "default_bytes_day")]
    pub bytes_per_day: u64,
    /// Requests per run; default 250k.
    #[serde(default = "default_reqs")]
    pub requests_per_run: u64,
}

fn default_rps() -> u32 {
    5
}
fn default_concurrent() -> u32 {
    10
}
fn default_bytes_day() -> u64 {
    200 * 1024 * 1024
}
fn default_reqs() -> u64 {
    250_000
}

impl Config {
    /// Loads and parses a `harbor.toml` file.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path).map_err(|e| Error::data("harbor.toml", format!("{}: {e}", path.display())))?;
        Self::parse(&raw)
    }

    /// Parses config text (strict: unknown blast ceilings and malformed tables error).
    pub fn parse(raw: &str) -> Result<Self> {
        toml::from_str(raw).map_err(|e| Error::data("harbor.toml", e.to_string()))
    }

    /// The blast ceiling as a [`Blast`], when set. An unknown string is an error.
    pub fn blast(&self) -> Result<Option<Blast>> {
        match self.blast_ceiling.as_deref() {
            None => Ok(None),
            Some(s) => {
                let blast = match s {
                    "R0" => Blast::R0,
                    "R1" => Blast::R1,
                    "R2" => Blast::R2,
                    "R3" => Blast::R3,
                    "R4" => Blast::R4,
                    _ => return Err(Error::data("harbor.toml", format!("unknown blast ceiling {s:?}"))),
                };
                Ok(Some(blast))
            }
        }
    }

    /// Validates the config: the scope path must be set (activation fails closed on a
    /// missing file, but an empty string in the config is caught here first).
    pub fn validate(&self) -> Result<()> {
        if self.scope.as_os_str().is_empty() {
            return Err(Error::data("harbor.toml", "scope path is empty"));
        }
        if self.blast_ceiling.as_deref().is_some_and(|s| s.is_empty()) {
            return Err(Error::data("harbor.toml", "blast ceiling is empty"));
        }
        self.blast()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"
scope = "scope.toml"
evidence = "evidence"
blast_ceiling = "R2"
read_only = ["pay.example.com"]
allow_out_of_scope = false
rps = 5
concurrent = 10
bytes_per_day = 209715200
requests_per_run = 250000
"#;

    #[test]
    fn example_shape_parses_with_defaults() {
        let cfg = Config::parse(EXAMPLE).unwrap();
        cfg.validate().unwrap();
        assert_eq!(cfg.scope, PathBuf::from("scope.toml"));
        assert_eq!(cfg.blast().unwrap(), Some(Blast::R2));
        assert_eq!(cfg.read_only, vec!["pay.example.com".to_string()]);
        assert!(!cfg.allow_out_of_scope);
        // Minimal config: only scope and evidence; everything else defaults.
        let min = Config::parse("scope = \"s.toml\"\nevidence = \"ev\"\n").unwrap();
        min.validate().unwrap();
        assert_eq!(min.blast().unwrap(), None);
        assert_eq!((min.rps, min.concurrent, min.bytes_per_day, min.requests_per_run), (5, 10, 200 * 1024 * 1024, 250_000));
    }

    #[test]
    fn malformed_and_unknown_values_error() {
        assert!(Config::parse("scope = [oops").is_err(), "malformed toml");
        let bad = Config::parse("scope = \"s.toml\"\nevidence = \"ev\"\nblast_ceiling = \"R9\"\n").unwrap();
        assert!(bad.blast().is_err(), "unknown ceiling errors");
        assert!(bad.validate().is_err());
        let empty = Config::parse("scope = \"\"\nevidence = \"ev\"\n").unwrap();
        assert!(empty.validate().is_err(), "empty scope path");
    }

    #[test]
    fn load_reads_the_example_file() {
        // The committed example at the repo root parses (CI and local runs alike).
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../harbor.example.toml");
        if root.exists() {
            let cfg = Config::load(&root).unwrap();
            cfg.validate().unwrap();
        }
    }

    /// The `tools` field rides the config from activation, never the file: parsing
    /// leaves it `None`, a `tools` key in the file is ignored rather than an error,
    /// and the run records the summary afterwards (HARBOR TOOLS).
    #[cfg(feature = "harbor-tools")]
    #[test]
    fn tools_rides_the_config_not_the_file() {
        let mut cfg = Config::parse(EXAMPLE).unwrap();
        assert!(cfg.tools.is_none(), "parsing never reads the tools field");
        let with_key = Config::parse("scope = \"s.toml\"\nevidence = \"ev\"\ntools = { tools = [\"nuclei\"], bwrap = true }\n").unwrap();
        assert!(with_key.tools.is_none(), "a tools key in the file is ignored, not an error");
        cfg.tools = Some(crate::harbor::tools::Registered {
            capabilities: crate::harbor::tools::Capabilities::new(),
            absent: std::collections::BTreeMap::new(),
            tools: vec!["nuclei".to_string()],
            bwrap: false,
        });
        assert_eq!(cfg.tools.as_ref().map(|t| t.tools.len()), Some(1), "the run records its summary");
    }
}