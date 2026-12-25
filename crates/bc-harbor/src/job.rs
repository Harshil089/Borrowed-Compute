//! The job model: immutable records, closed enum of kinds, content-hash dedupe.
//!
//! Jobs are data, not RPC calls: `id`, `kind`, `asset`, canonical `params`, the oracle
//! set, the budget, the blast class and the era. The `dedupe_key`
//! (blake3 of kind, asset fingerprint and canonical CBOR params) collapses duplicate work
//! across tasks and across runs: re-enqueueing a `done` key returns the stored result at
//! zero request cost ([`crate::scheduler::Scheduler::enqueue`]).

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::oracle::OracleSpec;
use crate::policy::Blast;

/// The closed enum of job kinds. Adding a kind is a migration, not a plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    /// Resolve a name and compare against the declared scope.
    DnsResolve,
    /// Walk NS records for a zone's delegated subdomains.
    DnsZonewalk,
    /// Poll certificate transparency for issued certificates.
    CtPoll,
    /// Expand the asset's ASN into address space.
    AsnExpand,
    /// Probe the TLS endpoint: versions, suites, SANs, chain.
    TlsProbe,
    /// Probe virtual hosts on the same address.
    VhostProbe,
    /// Discover paths from robots, sitemaps and wordlists.
    PathDiscover,
    /// Mine parameters from forms, links and JavaScript.
    ParamMine,
    /// Fetch and collect JavaScript bundles.
    JsFetch,
    /// Parse collected JavaScript for routes, keys and sinks.
    JsAst,
    /// Recover `//# sourceMappingURL` maps.
    SourcemapRecover,
    /// Diff security-relevant headers across responses.
    HeaderDiff,
    /// The full method matrix against one resource.
    MethodMatrix,
    /// Negotiate the protocol: h1, h2, h3, ws.
    ProtoNegotiate,
    /// Two requests on one connection, compared where their responses land.
    DesyncProbe,
    /// Capture and replay an authenticated request.
    AuthCapture,
    /// Forge tokens: alg confusion, key juggling, empty signature.
    TokenForge,
    /// The object-level ACL matrix: each resource against each identity.
    AclMatrix,
    /// Injection probes: SQL, XSS, XXE, SSTI, command, NoSQL, CRLF.
    InjectProbe,
    /// Server-side request forgery, redirect-to-internal chains.
    SsrfProbe,
    /// Upload handling probes.
    UploadProbe,
    /// Race conditions: parallel requests against one state.
    RaceProbe,
    /// Logic probes: price walks, coupon reuse, step skipping.
    LogicProbe,
    /// GraphQL introspection and field abuse.
    GraphqlScan,
    /// Prompt and tool abuse against an LLM endpoint.
    LlmProbe,
    /// Probe an MCP server's tool list and schemas.
    McpProbe,
    /// A candidate exploit, built from findings.
    Exploit,
    /// Replay a finding's evidence DAG and re-derive its verdict.
    Verify,
    /// Assemble the report from verified findings.
    Report,
}

impl JobKind {
    /// Every kind, for the registry and reporting.
    pub const ALL: [JobKind; 28] = [
        JobKind::DnsResolve,
        JobKind::DnsZonewalk,
        JobKind::CtPoll,
        JobKind::AsnExpand,
        JobKind::TlsProbe,
        JobKind::VhostProbe,
        JobKind::PathDiscover,
        JobKind::ParamMine,
        JobKind::JsFetch,
        JobKind::JsAst,
        JobKind::SourcemapRecover,
        JobKind::HeaderDiff,
        JobKind::MethodMatrix,
        JobKind::ProtoNegotiate,
        JobKind::DesyncProbe,
        JobKind::AuthCapture,
        JobKind::TokenForge,
        JobKind::AclMatrix,
        JobKind::InjectProbe,
        JobKind::SsrfProbe,
        JobKind::UploadProbe,
        JobKind::RaceProbe,
        JobKind::LogicProbe,
        JobKind::GraphqlScan,
        JobKind::LlmProbe,
        JobKind::McpProbe,
        JobKind::Exploit,
        JobKind::Verify,
    ];

    /// The snake_case slug used in dedupe keys and logs. `Report` is handled by the
    /// reporter itself and never enqueued as a job, so it stays out of `ALL`.
    pub fn slug(&self) -> &'static str {
        match self {
            Self::DnsResolve => "dns_resolve",
            Self::DnsZonewalk => "dns_zonewalk",
            Self::CtPoll => "ct_poll",
            Self::AsnExpand => "asn_expand",
            Self::TlsProbe => "tls_probe",
            Self::VhostProbe => "vhost_probe",
            Self::PathDiscover => "path_discover",
            Self::ParamMine => "param_mine",
            Self::JsFetch => "js_fetch",
            Self::JsAst => "js_ast",
            Self::SourcemapRecover => "sourcemap_recover",
            Self::HeaderDiff => "header_diff",
            Self::MethodMatrix => "method_matrix",
            Self::ProtoNegotiate => "proto_negotiate",
            Self::DesyncProbe => "desync_probe",
            Self::AuthCapture => "auth_capture",
            Self::TokenForge => "token_forge",
            Self::AclMatrix => "acl_matrix",
            Self::InjectProbe => "inject_probe",
            Self::SsrfProbe => "ssrf_probe",
            Self::UploadProbe => "upload_probe",
            Self::RaceProbe => "race_probe",
            Self::LogicProbe => "logic_probe",
            Self::GraphqlScan => "graphql_scan",
            Self::LlmProbe => "llm_probe",
            Self::McpProbe => "mcp_probe",
            Self::Exploit => "exploit",
            Self::Verify => "verify",
            Self::Report => "report",
        }
    }
}

/// A request budget: the most requests, bytes and wall time a job may spend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    /// Requests this job may issue.
    pub reqs: u64,
    /// Response bytes this job may read.
    pub bytes: u64,
    /// Wall milliseconds this job may run.
    pub wall_ms: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Self { reqs: 200, bytes: 64 * 1024 * 1024, wall_ms: 120_000 }
    }
}

/// One asset under test: scheme, host, port, and the fingerprint used in dedupe keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetRef {
    /// `http`, `https`, `dns`, `fcgi`, `ajp`, `ws` or `h2`.
    pub scheme: String,
    /// Host name or literal address.
    pub host: String,
    /// Port; 0 means "the scheme's default".
    pub port: u16,
    /// blake3 hex of the canonical `scheme://host:port`, for logs and dedupe keys.
    pub fingerprint: String,
}

impl AssetRef {
    /// Builds an asset reference and computes its fingerprint.
    pub fn new(scheme: impl Into<String>, host: impl Into<String>, port: u16) -> Self {
        let scheme = scheme.into();
        let host = host.into();
        let effective = if port == 0 {
            if scheme == "https" { 443 } else { 80 }
        } else {
            port
        };
        Self {
            fingerprint: fingerprint(&scheme, &host, effective),
            scheme,
            host,
            port,
        }
    }

    /// The base URL the HTTP transports dial.
    pub fn base(&self) -> String {
        let port = if self.port == 0 {
            if self.scheme == "https" { 443 } else { 80 }
        } else {
            self.port
        };
        let default = (self.scheme == "http" && port == 80) || (self.scheme == "https" && port == 443);
        if default { format!("{}://{}", self.scheme, self.host) } else { format!("{}://{}:{}", self.scheme, self.host, port) }
    }
}

/// blake3 of the canonical `scheme://host:port`.
pub fn fingerprint(scheme: &str, host: &str, port: u16) -> String {
    let canonical = format!("{scheme}://{host}:{port}");
    let digest = blake3::hash(canonical.as_bytes());
    digest.to_hex().to_string()
}

/// Schema validation for a category's parameters. Implemented by every `Params` type so
/// `Job::validate` can refuse malformed payloads before dispatch.
pub trait Schema {
    /// Validates; `Err` names what is wrong.
    fn validate(&self) -> Result<()>;
}

/// An immutable job record.
#[derive(Debug, Clone)]
pub struct Job {
    /// ULID string, generated at plan time.
    pub id: String,
    /// The closed kind enum.
    pub kind: JobKind,
    /// The owning category's slug (`categories::Category::SLUG`).
    pub category: String,
    /// The asset under test.
    pub asset: AssetRef,
    /// Canonical CBOR parameters, validated against the category's schema.
    pub params: ciborium::Value,
    /// The oracle set the executor evaluates against the evidence.
    pub oracle: Vec<OracleSpec>,
    /// The most this job may spend.
    pub budget: Budget,
    /// Blast class; checked against the policy table before dispatch.
    pub blast: Blast,
    /// The era window `(from, to)` this payload set targets.
    pub era: (u16, u16),
    /// Attempts made so far; retries reuse the pinned fingerprint profile.
    pub attempts: u8,
    /// blake3 of kind, asset fingerprint and canonical params.
    pub dedupe_key: String,
    /// The job that spawned this one, for the task graph's fan-in.
    pub parent: Option<String>,
}

impl Job {
    /// Plans one job from its parts, computing id and dedupe key.
    pub fn plan(
        kind: JobKind,
        category: impl Into<String>,
        asset: &AssetRef,
        params: ciborium::Value,
        oracle: Vec<OracleSpec>,
        budget: Budget,
        blast: Blast,
        era: (u16, u16),
        parent: Option<String>,
    ) -> Self {
        let dedupe_key = dedupe_key(kind, asset, &params);
        Self {
            id: ulid::Ulid::new().to_string(),
            kind,
            category: category.into(),
            asset: asset.clone(),
            params,
            oracle,
            budget,
            blast,
            era,
            attempts: 0,
            dedupe_key,
            parent,
        }
    }

    /// Recomputes the dedupe key and checks the params are valid CBOR. Oracle specs
    /// are validated here too (PART 5 §5.2): a delta family refuses absent refs or
    /// fewer than three samples before the job is ever enqueued.
    pub fn validate(&self) -> Result<()> {
        let expected = dedupe_key(self.kind, &self.asset, &self.params);
        if expected != self.dedupe_key {
            return Err(Error::Job(format!("dedupe key does not match params (expected {expected})")));
        }
        if self.category.is_empty() {
            return Err(Error::Job("empty category".into()));
        }
        self.oracle.iter().try_for_each(OracleSpec::validate)?;
        Ok(())
    }
}

/// blake3 of `kind ‖ asset.fingerprint ‖ canonical(params)`.
pub fn dedupe_key(kind: JobKind, asset: &AssetRef, params: &ciborium::Value) -> String {
    let mut buf = Vec::new();
    buf.extend_from_slice(kind.slug().as_bytes());
    buf.push(0);
    buf.extend_from_slice(asset.fingerprint.as_bytes());
    buf.push(0);
    // ciborium encodes a Value deterministically, so equal params hash equal.
    ciborium::into_writer(params, &mut buf).expect("Value encodes to CBOR");
    blake3::hash(&buf).to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_have_unique_slugs() {
        let slugs: std::collections::HashSet<&str> = JobKind::ALL.iter().map(|k| k.slug()).collect();
        assert_eq!(slugs.len(), JobKind::ALL.len());
    }

    #[test]
    fn dedupe_is_stable_and_params_sensitive() {
        let asset = AssetRef::new("http", "example.com", 8080);
        let p1 = ciborium::Value::Text("a".into());
        let p2 = ciborium::Value::Text("b".into());
        let k1 = dedupe_key(JobKind::InjectProbe, &asset, &p1);
        assert_eq!(k1, dedupe_key(JobKind::InjectProbe, &asset, &p1));
        assert_ne!(k1, dedupe_key(JobKind::InjectProbe, &asset, &p2));
        assert_ne!(k1, dedupe_key(JobKind::SsrfProbe, &asset, &p1));
    }

    #[test]
    fn asset_base_omits_default_ports() {
        assert_eq!(AssetRef::new("https", "a.com", 0).base(), "https://a.com");
        assert_eq!(AssetRef::new("http", "a.com", 8080).base(), "http://a.com:8080");
    }

    #[test]
    fn job_validate_catches_tampering() {
        let asset = AssetRef::new("http", "a.com", 80);
        let mut job = Job::plan(
            JobKind::TlsProbe,
            "tls",
            &asset,
            ciborium::Value::Text("x".into()),
            vec![],
            Budget::default(),
            Blast::R0,
            (2020, 2026),
            None,
        );
        assert!(job.validate().is_ok());
        job.params = ciborium::Value::Text("tampered".into());
        assert!(job.validate().is_err());
    }
}