//! HARBOR TOOLS: the connector layer over third-party binaries (nuclei, subfinder,
//! httpx, ffuf, sqlmap, …). Each tool is described by a pinned TOML [`Manifest`],
//! probed once at registration, run inside a temp-dir sandbox and normalised through
//! bounded, defensive parsers into [`Observation`] records.
//!
//! Contract (PART 0):
//! - Tool output is untrusted; parsers are total and bounded, never `eval` or shell.
//! - Every [`Observation`] carries [`Confidence::External`]; the single-variant type
//!   makes promotion into the strong-oracle slot impossible at compile time (§0.2).
//! - A missing or drifted tool is a typed [`AbsentReason`], never an error: the plan
//!   routes around it (§0.5.4).
//! - Tools get a temp dir, a scoped `Vec<OsString>` argv and a deadline; they never
//!   touch the CAS, the DB or the scope (§0.3).

pub mod adapters;
pub mod mcp;
pub mod parse;

mod manifest;
mod probe;
mod run;
mod sandbox;

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub use manifest::Manifest;
pub use probe::{caps_of, probe_manifest, Probed, ProbedOr, ProbeOptions};
pub use run::{run_with, Job, NullSink, ToolOutcome};
pub use sandbox::{apply_egress, bwrap_available, Egress};

/// One externally provided capability: the unit the degradation matrix is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cap {
    /// Subdomain enumeration (subfinder, amass).
    SubdomainEnum,
    /// Bulk DNS resolution (dnsx).
    DnsResolve,
    /// HTTP probing and technology capture (httpx).
    HttpProbe,
    /// Content and path discovery (ffuf, feroxbuster, kiterunner).
    ContentDiscover,
    /// Template-driven scanning (nuclei).
    TemplateScan,
    /// Parameter discovery (arjun).
    ParamDiscover,
    /// JavaScript analysis: URLs, paths, secrets (jsluice, sourcemapper).
    JsExtract,
    /// Secret scanning (trufflehog).
    SecretScan,
    /// GraphQL schema and type enumeration (clairvoyance).
    GraphqlEnum,
    /// SQL injection probing (sqlmap).
    SqliProbe,
    /// Deserialization gadget generation (ysoserial, phpggc).
    DeserGadget,
    /// SMB enumeration (netexec).
    SmbEnum,
    /// Active Directory enumeration (impacket family, certipy, ldapsearch).
    AdEnum,
    /// Cloud enumeration (aws, az, gcloud, enumerate-iam).
    CloudEnum,
    /// Kubernetes enumeration (kubectl, kubeletctl).
    K8sEnum,
    /// Port scanning (naabu, nmap).
    PortScan,
}

impl Cap {
    /// Every cap, in catalog order. The degradation matrix has exactly one row per
    /// entry here; the completeness test fails if a row goes missing.
    pub const ALL: [Cap; 16] = [
        Cap::SubdomainEnum,
        Cap::DnsResolve,
        Cap::HttpProbe,
        Cap::ContentDiscover,
        Cap::TemplateScan,
        Cap::ParamDiscover,
        Cap::JsExtract,
        Cap::SecretScan,
        Cap::GraphqlEnum,
        Cap::SqliProbe,
        Cap::DeserGadget,
        Cap::SmbEnum,
        Cap::AdEnum,
        Cap::CloudEnum,
        Cap::K8sEnum,
        Cap::PortScan,
    ];

    /// The slug used in manifests and the degradation doc.
    pub fn slug(self) -> &'static str {
        match self {
            Self::SubdomainEnum => "subdomain_enum",
            Self::DnsResolve => "dns_resolve",
            Self::HttpProbe => "http_probe",
            Self::ContentDiscover => "content_discover",
            Self::TemplateScan => "template_scan",
            Self::ParamDiscover => "param_discover",
            Self::JsExtract => "js_extract",
            Self::SecretScan => "secret_scan",
            Self::GraphqlEnum => "graphql_enum",
            Self::SqliProbe => "sqli_probe",
            Self::DeserGadget => "deser_gadget",
            Self::SmbEnum => "smb_enum",
            Self::AdEnum => "ad_enum",
            Self::CloudEnum => "cloud_enum",
            Self::K8sEnum => "k8s_enum",
            Self::PortScan => "port_scan",
        }
    }

    /// The bit for this cap in the bitset.
    const fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// The resolved capability set: which caps at least one present tool provides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Capabilities(u32);

impl Capabilities {
    /// The empty set: every cap absent.
    pub fn new() -> Self {
        Self::default()
    }

    /// Turns one cap on.
    pub fn with(mut self, cap: Cap) -> Self {
        self.0 |= cap.bit();
        self
    }

    /// True when the cap is provided.
    pub fn has(&self, cap: Cap) -> bool {
        self.0 & cap.bit() != 0
    }

    /// The caps in the set, catalog order.
    pub fn enabled(&self) -> impl Iterator<Item = Cap> + '_ {
        Cap::ALL.into_iter().filter(|c| self.has(*c))
    }

    /// The caps *not* in the set, catalog order: the degraded surface.
    pub fn disabled(&self) -> impl Iterator<Item = Cap> + '_ {
        Cap::ALL.into_iter().filter(|c| !self.has(*c))
    }

    /// True when three or more caps are absent: the run report prints its
    /// **coverage degraded** banner (PART 6).
    pub fn is_degraded(&self) -> bool {
        Cap::ALL.iter().filter(|c| !self.has(**c)).count() >= 3
    }
}

/// How much a record's claim is worth. The single variant is deliberate: adapter
/// output is always [`Confidence::External`], so no adapter can construct a stronger
/// claim and the gate can type-enforce the cap at medium (PART 0 §0.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Confidence {
    /// Produced by an external tool; untrusted until internally confirmed.
    External,
}

impl std::fmt::Display for Confidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::External => f.write_str("external"),
        }
    }
}

/// One normalized record a tool's output yielded: tool, what was seen, on which
/// target, in flat string fields. Fields are `String`-valued by construction: there
/// is no nested value for hostile input to hide depth in.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Observation {
    /// The tool id that produced it (manifest id).
    pub tool: String,
    /// What was seen: `host`, `port`, `path`, `finding`, `secret`, …
    pub kind: String,
    /// The target the record belongs to.
    pub target: String,
    /// Flat, bounded key/value fields parsed out of the record.
    pub fields: BTreeMap<String, String>,
    /// Always [`Confidence::External`]; the type forbids more.
    pub confidence: Confidence,
    /// Content hash (`blake3:<hex>`) of the raw transcript this record was parsed
    /// from: the provenance link back to the bytes the tool printed.
    pub raw_ref: String,
    /// `Some("mcp")` when the tool ran over MCP transport: weaker provenance, so it
    /// is marked on every observation (PART 7).
    pub transport: Option<String>,
}

impl Observation {
    /// A new observation. `confidence` is fixed here; there is no setter.
    pub fn new(tool: impl Into<String>, kind: impl Into<String>, target: impl Into<String>, raw_ref: impl Into<String>) -> Self {
        Self {
            tool: tool.into(),
            kind: kind.into(),
            target: target.into(),
            fields: BTreeMap::new(),
            confidence: Confidence::External,
            raw_ref: raw_ref.into(),
            transport: None,
        }
    }

    /// Adds one bounded field.
    pub fn with_field(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.fields.insert(key.into(), value.into());
        self
    }

    /// Adds a field only when the value is present: parsers skip rather than
    /// invent empty ones.
    pub fn with_optional_field(mut self, key: impl Into<String>, value: Option<String>) -> Self {
        if let Some(value) = value {
            self.fields.insert(key.into(), value);
        }
        self
    }

    /// Marks the observation as MCP-sourced (PART 7).
    pub fn with_mcp_transport(mut self) -> Self {
        self.transport = Some("mcp".into());
        self
    }
}

/// Why a tool is absent, typed. Absence is a capability the plan routes around, not
/// an error (PART 0 §0.5.4, PART 2.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AbsentReason {
    /// The binary was not found on `PATH`.
    NotFound {
        /// The binary name the manifest names.
        binary: String,
    },
    /// The probed version fell outside the manifest's range.
    VersionOutOfRange {
        /// The version string the tool reported.
        found: String,
        /// The manifest's range.
        range: String,
    },
    /// The resolved binary's checksum did not match the pinned one.
    ChecksumMismatch {
        /// The computed `blake3:<hex>` of the resolved binary.
        found: String,
        /// The pinned value from the manifest.
        expected: String,
    },
    /// A flag the manifest maps does not appear in the tool's `--help`: an upstream
    /// rename would otherwise produce silent zero-result runs.
    MissingFlag {
        /// The flag that went missing.
        flag: String,
    },
    /// The probe argv failed to run or produced no parsable version.
    ProbeFailed {
        /// What happened, bounded.
        detail: String,
    },
    /// The manifest itself failed to parse or validate.
    BadManifest {
        /// What was wrong, bounded.
        detail: String,
    },
    /// An MCP server rotated its session id mid-run (PART 7).
    RotatedSession {
        /// What happened, bounded.
        detail: String,
    },
}

impl std::fmt::Display for AbsentReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound { binary } => write!(f, "{binary} not found on PATH"),
            Self::VersionOutOfRange { found, range } => write!(f, "version {found} outside {range}"),
            Self::ChecksumMismatch { found, .. } => write!(f, "checksum mismatch (found {found})"),
            Self::MissingFlag { flag } => write!(f, "flag {flag} missing from --help"),
            Self::ProbeFailed { detail } => write!(f, "probe failed: {detail}"),
            Self::BadManifest { detail } => write!(f, "bad manifest: {detail}"),
            Self::RotatedSession { detail } => write!(f, "session rotated: {detail}"),
        }
    }
}

/// Receives normalized [`Observation`]s as they stream. Batch tools emit once at the
/// end of the run; streaming tools emit incrementally; both share the trait (§2.1).
#[async_trait]
pub trait Sink: Send {
    /// Accepts one observation. Implementations decide persistence; the layer only
    /// hashes, normalizes and writes on the tool's behalf (§0.3).
    async fn emit(&mut self, observation: Observation) -> crate::error::Result<()>;
}

/// One adapter: a manifest plus the behaviours to probe and run it.
#[async_trait]
pub trait ToolAdapter: Send + Sync {
    /// The tool id (the manifest `id`).
    fn id(&self) -> &str;

    /// The manifest: the only place the tool's flags live.
    fn manifest(&self) -> &Manifest;

    /// Probes the tool: version range, checksum, `--help` flag scan. Any failure is
    /// [`ProbedOr::Absent`] with a typed reason — never an error (§2.4).
    async fn probe(&self, opts: &ProbeOptions) -> ProbedOr;

    /// Runs the tool for one job and streams normalized observations into `sink`.
    /// A cancelled or over-deadline run is killed and its partial output is still
    /// ingested (§2.6).
    async fn run(&self, job: &Job, sink: &mut dyn Sink) -> crate::error::Result<ToolOutcome>;
}

/// The cloneable summary `Tools::register()` leaves on the [`Config`](crate::config::Config).
#[derive(Debug, Clone, Serialize)]
pub struct Registered {
    /// The caps the present tools provide.
    pub capabilities: Capabilities,
    /// Every absent tool, by id, with its typed reason.
    pub absent: BTreeMap<String, AbsentReason>,
    /// The present tool ids, catalog order.
    pub tools: Vec<String>,
    /// Whether bubblewrap was found at probe time (PART 3 `// VERIFY:`).
    pub bwrap: bool,
}

/// The registered tool set: adapters in deterministic (catalog) order, the resolved
/// capabilities and the typed absence list. Registration order is deterministic;
/// duplicate ids fail.
pub struct Registry {
    adapters: Vec<Arc<dyn ToolAdapter>>,
    by_id: BTreeMap<String, usize>,
    capabilities: Capabilities,
    absent: BTreeMap<String, AbsentReason>,
    bwrap: bool,
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry")
            .field("ids", &self.by_id.keys().collect::<Vec<_>>())
            .field("capabilities", &self.capabilities)
            .field("absent", &self.absent)
            .field("bwrap", &self.bwrap)
            .finish()
    }
}

impl Registry {
    /// The resolved capability set: the filter the plan functions read (§1).
    pub fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    /// Every absent tool and why — the report's dedicated section (PART 6).
    pub fn absent(&self) -> &BTreeMap<String, AbsentReason> {
        &self.absent
    }

    /// The present tool ids, catalog order.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.by_id.keys().map(String::as_str)
    }

    /// One adapter by id.
    pub fn adapter(&self, id: &str) -> Option<&Arc<dyn ToolAdapter>> {
        self.by_id.get(id).map(|&i| &self.adapters[i])
    }

    /// True when bubblewrap was available at registration time (PART 3).
    pub fn bwrap(&self) -> bool {
        self.bwrap
    }

    /// The cloneable summary stored on the [`Config`](crate::config::Config).
    pub fn registered(&self) -> Registered {
        Registered {
            capabilities: self.capabilities,
            absent: self.absent.clone(),
            tools: self.by_id.keys().cloned().collect(),
            bwrap: self.bwrap,
        }
    }
}

/// Registration options: `--allow-unpinned` downgrades a checksum mismatch to a
/// warning (PART 8).
#[derive(Debug, Clone, Default)]
pub struct RegisterOptions {
    /// Accept an unpinned binary: checksum mismatch becomes a warning, not absence.
    pub allow_unpinned: bool,
    /// Override the manifest set (tests). `None` registers the embedded catalog.
    pub manifests: Option<Vec<Manifest>>,
}

/// `Tools::register()`: probes every manifest once and yields the [`Registry`].
/// Deterministic: adapters keep catalog order regardless of probe outcome, and the
/// duplicate-id check makes a hand-built set fail instead of shadowing — presence-
/// independent, so a duplicated id fails even when the first copy probes absent
/// (Windows cannot execute the `#!`-shebang test fixtures, and presence alone
/// must not gate the check).
pub async fn register(opts: &RegisterOptions) -> crate::error::Result<Registry> {
    let manifests = opts.manifests.clone().unwrap_or_else(|| catalog().iter().map(|a| a.manifest().clone()).collect());
    let mut adapters: Vec<Arc<dyn ToolAdapter>> = Vec::new();
    let mut by_id: BTreeMap<String, usize> = BTreeMap::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut capabilities = Capabilities::new();
    let mut absent: BTreeMap<String, AbsentReason> = BTreeMap::new();
    for manifest in &manifests {
        let id = manifest.id.clone();
        if !seen.insert(id.clone()) {
            return Err(crate::error::Error::data("harbor-tools", format!("duplicate tool id {id}")));
        }
        let adapter: Arc<dyn ToolAdapter> = if manifest.transport.as_deref() == Some("mcp") {
            Arc::new(mcp::McpTool::new(manifest.clone()))
        } else {
            Arc::new(adapters::binary(manifest.clone()))
        };
        let outcome = adapter.probe(&ProbeOptions::default_with(opts.allow_unpinned)).await;
        let present = matches!(outcome, ProbedOr::Present(_));
        match outcome {
            ProbedOr::Present(_) => {
                for cap in &manifest.caps {
                    capabilities = capabilities.with(*cap);
                }
            }
            ProbedOr::Absent(reason) => {
                absent.insert(id.clone(), reason);
            }
        }
        // Only present tools occupy the registry: `ids()` and `Registered::tools`
        // are the present set, absent tools stay reachable through `absent()`.
        if present {
            by_id.insert(id, adapters.len());
        }
        adapters.push(adapter);
    }
    Ok(Registry {
        adapters,
        by_id,
        capabilities,
        absent,
        bwrap: sandbox::bwrap_available(),
    })
}

/// The default registration: the embedded catalog, pinned checksums enforced. Owns a
/// small runtime for the 33 probes it spawns — call from sync code (CLI, gate
/// activation on its own thread), never from inside a running runtime; use
/// [`register`](super::register)`(...).await` there instead. A failed registration
/// degrades to an empty registry rather than panicking.
pub fn register_default() -> Registry {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime for tool probes");
    rt.block_on(register(&RegisterOptions::default())).unwrap_or_else(|e| {
        // Duplicate ids cannot happen in the embedded catalog; if a host overrides
        // the set and mis-builds it, degrade to an empty registry rather than panic.
        tracing::warn!(error = %e, "harbor-tools registration failed; all tools absent");
        Registry::empty()
    })
}

impl Registry {
    /// An empty registry: every cap absent. Used when registration itself fails so
    /// the harness degrades instead of breaking (the master contract).
    pub(crate) fn empty() -> Self {
        Self {
            adapters: Vec::new(),
            by_id: BTreeMap::new(),
            capabilities: Capabilities::new(),
            absent: BTreeMap::new(),
            bwrap: false,
        }
    }
}

pub use adapters::catalog;
pub use probe::ProbeError;