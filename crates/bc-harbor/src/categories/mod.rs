//! The category registry: 44 categories, each with its own payload data file under
//! `data/<slug>.toml`.
//!
//! A category is a closed entry in the registry: slug, job kind, default blast class and
//! the probes it fires. Probes live in TOML so payload data is reviewable without
//! recompiling; the [`category!`] macro generates the Rust side and embeds the data with
//! `include_str!`, so a missing file is a build error, not a runtime surprise. Parsing
//! cross-checks the file's declared slug/kind/blast against the registry entry — a
//! mismatched data file fails fast with a data error.

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::job::JobKind;
use crate::oracle::OracleSpec;
use crate::policy::Blast;
use crate::transport::Request;

/// When a probe runs relative to the job's normal probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// A normal probe: its oracles are evaluated and can confirm.
    #[default]
    Normal,
    /// A baseline probe: the response is recorded as the baseline a diff oracle compares
    /// against. Its own oracles are not evaluated.
    Baseline,
    /// A control probe: the clean control run. Required alongside baselines whenever a
    /// [`Family::Diff`](crate::oracle::Family::Diff) confirmation is produced.
    Control,
}

/// One probe: a request plus the oracles that decide its hits.
#[derive(Debug, Clone)]
pub struct Probe {
    /// The probe's name, unique within its category.
    pub name: String,
    /// Upper-case method token.
    pub method: String,
    /// Path including query, starting with `/`.
    pub path: String,
    /// When this probe runs.
    pub role: Role,
    /// Extra request headers, in order.
    pub headers: Vec<(String, String)>,
    /// Body text; empty means no body.
    pub body: String,
    /// The oracles evaluated against the response.
    pub oracles: Vec<OracleSpec>,
}

impl Probe {
    /// Builds the wire request for `host`.
    pub fn to_request(&self, host: &str) -> Request {
        let mut req = Request::new(self.method.clone(), self.path.clone(), host);
        for (name, value) in &self.headers {
            req = req.with_header(name.clone(), value.clone());
        }
        if !self.body.is_empty() {
            req.body = self.body.as_bytes().to_vec();
        }
        req
    }
}

/// One registered category.
///
/// The accessors are methods rather than associated consts so the trait stays dyn
/// compatible: the registry hands out `Box<dyn Category>` and iterates without generics.
pub trait Category {
    /// The slug, unique across the registry.
    fn slug(&self) -> &'static str;
    /// The job kind its jobs are planned under.
    fn kind(&self) -> JobKind;
    /// The default blast class; the policy ceiling may only lower it.
    fn blast(&self) -> Blast;
    /// One-line description for the report.
    fn description(&self) -> &'static str;
    /// The embedded payload data (TOML).
    fn data(&self) -> &'static str;

    /// Parses the category's payload data into probes. Data errors (bad TOML, a slug or
    /// kind mismatch) are errors, never silent empties.
    fn probes(&self) -> Result<Vec<Probe>> {
        parse(self.slug(), self.kind().slug(), self.blast().slug(), self.data())
    }
}

/// Generates one category type from its registry entry, embedding `data/<slug>.toml`.
macro_rules! category {
    ($ty:ident, $slug:literal, $kind:expr, $blast:expr, $desc:literal) => {
        #[doc = concat!("The `", $slug, "` category: ", $desc)]
        #[derive(Debug, Default)]
        pub struct $ty;

        impl Category for $ty {
            fn slug(&self) -> &'static str {
                $slug
            }
            fn kind(&self) -> JobKind {
                $kind
            }
            fn blast(&self) -> Blast {
                $blast
            }
            fn description(&self) -> &'static str {
                $desc
            }
            fn data(&self) -> &'static str {
                include_str!(concat!("data/", $slug, ".toml"))
            }
        }
    };
}

category!(Sqli, "sqli", JobKind::InjectProbe, Blast::R0, "SQL injection probes against query parameters");
category!(Ssti, "ssti", JobKind::InjectProbe, Blast::R0, "Server-side template injection");
category!(CmdInjection, "cmd_injection", JobKind::InjectProbe, Blast::R0, "OS command injection in parameters");
category!(NosqlInjection, "nosql_injection", JobKind::InjectProbe, Blast::R0, "NoSQL operator injection");
category!(CrlfInjection, "crlf_injection", JobKind::InjectProbe, Blast::R0, "CRLF header injection in reflected parameters");
category!(PathTraversal, "path_traversal", JobKind::InjectProbe, Blast::R0, "Path traversal and local file read");
category!(Xxe, "xxe", JobKind::InjectProbe, Blast::R0, "XML external entity injection");
category!(XssReflected, "xss_reflected", JobKind::InjectProbe, Blast::R0, "Reflected markup injection");
category!(XssStored, "xss_stored", JobKind::InjectProbe, Blast::R0, "Stored markup injection through a write endpoint");
category!(JwtNone, "jwt_none", JobKind::AuthCapture, Blast::R0, "Unsigned JWT acceptance (alg=none)");
category!(JwtAlgConfusion, "jwt_alg_confusion", JobKind::AuthCapture, Blast::R0, "JWT algorithm confusion");
category!(SessionFixation, "session_fixation", JobKind::AuthCapture, Blast::R1, "Session cookie handed before authentication");
category!(AuthBypass, "auth_bypass", JobKind::AuthCapture, Blast::R1, "Protected resources reachable without credentials");
category!(Idor, "idor", JobKind::AclMatrix, Blast::R0, "Object-level access control: other users' resources");
category!(Bfla, "bfla", JobKind::AclMatrix, Blast::R1, "Function-level access control: admin endpoints");
category!(MethodTampering, "method_tampering", JobKind::MethodMatrix, Blast::R1, "Write methods accepted where reads are required");
category!(ExposedAdmin, "exposed_admin", JobKind::PathDiscover, Blast::R0, "Admin panels reachable unauthenticated");
category!(ExposedEnv, "exposed_env", JobKind::PathDiscover, Blast::R0, "Environment files served from the web root");
category!(ExposedGit, "exposed_git", JobKind::PathDiscover, Blast::R0, "Git metadata served from the web root");
category!(DirListing, "dir_listing", JobKind::PathDiscover, Blast::R0, "Directory listings");
category!(HeaderMissing, "header_missing", JobKind::HeaderDiff, Blast::R0, "Security headers absent from responses");
category!(CspWeak, "csp_weak", JobKind::HeaderDiff, Blast::R0, "Content-Security-Policy permitting inline sources");
category!(CorsMisconfig, "cors_misconfig", JobKind::HeaderDiff, Blast::R0, "Cross-origin resource sharing too permissive");
category!(Clickjacking, "clickjacking", JobKind::HeaderDiff, Blast::R0, "Frames accepted without restriction");
category!(CookieFlags, "cookie_flags", JobKind::HeaderDiff, Blast::R0, "Session cookies missing HttpOnly or Secure");
category!(OpenRedirect, "open_redirect", JobKind::SsrfProbe, Blast::R0, "Redirects to attacker-chosen hosts");
category!(RedirectChain, "redirect_chain", JobKind::SsrfProbe, Blast::R0, "Redirect chains reaching internal hosts");
category!(Ssrf, "ssrf", JobKind::SsrfProbe, Blast::R0, "Server-side request forgery");
category!(InfoLeakError, "info_leak_error", JobKind::LogicProbe, Blast::R0, "Stack traces and internals on error pages");
category!(InfoLeakDebug, "info_leak_debug", JobKind::LogicProbe, Blast::R0, "Debug endpoints left enabled");
category!(RaceCondition, "race_condition", JobKind::RaceProbe, Blast::R1, "Parallel requests against one state");
category!(RateLimit, "rate_limit", JobKind::RaceProbe, Blast::R1, "Burst requests without throttling");
category!(CachePoison, "cache_poison", JobKind::LogicProbe, Blast::R0, "Cacheable responses keyed on attacker input");
category!(DesyncSync, "desync_sync", JobKind::DesyncProbe, Blast::R1, "HTTP/1 request desync between pipelined requests");
category!(H2Desync, "h2_desync", JobKind::DesyncProbe, Blast::R1, "HTTP/2 to HTTP/1 downgrade desync");
category!(GraphqlIntrospection, "graphql_introspection", JobKind::GraphqlScan, Blast::R0, "GraphQL introspection enabled");
category!(GrpcReflection, "grpc_reflection", JobKind::ProtoNegotiate, Blast::R0, "gRPC server reflection enabled");
category!(WsOrigin, "ws_origin", JobKind::ProtoNegotiate, Blast::R0, "WebSocket handshake without origin check");
category!(UploadExt, "upload_ext", JobKind::UploadProbe, Blast::R2, "Uploads accepted beyond the expected set");
category!(H3Alpn, "h3_alpn", JobKind::ProtoNegotiate, Blast::R0, "HTTP/3 advertised over Alt-Svc");
category!(AjpProbe, "ajp_probe", JobKind::ProtoNegotiate, Blast::R0, "AJP port answering on the scoped address");
category!(FcgiProbe, "fcgi_probe", JobKind::ProtoNegotiate, Blast::R0, "FastCGI port answering on the scoped address");
category!(DnsRebind, "dns_rebind", JobKind::DnsResolve, Blast::R0, "Names resolving into the scoped address space");
category!(TlsConfig, "tls_config", JobKind::TlsProbe, Blast::R0, "TLS versions and suites offered");

// -- registry ---------------------------------------------------------------------

/// Every registered category, in registry order.
pub fn all() -> Vec<Box<dyn Category>> {
    vec![
        Box::new(Sqli),
        Box::new(Ssti),
        Box::new(CmdInjection),
        Box::new(NosqlInjection),
        Box::new(CrlfInjection),
        Box::new(PathTraversal),
        Box::new(Xxe),
        Box::new(XssReflected),
        Box::new(XssStored),
        Box::new(JwtNone),
        Box::new(JwtAlgConfusion),
        Box::new(SessionFixation),
        Box::new(AuthBypass),
        Box::new(Idor),
        Box::new(Bfla),
        Box::new(MethodTampering),
        Box::new(ExposedAdmin),
        Box::new(ExposedEnv),
        Box::new(ExposedGit),
        Box::new(DirListing),
        Box::new(HeaderMissing),
        Box::new(CspWeak),
        Box::new(CorsMisconfig),
        Box::new(Clickjacking),
        Box::new(CookieFlags),
        Box::new(OpenRedirect),
        Box::new(RedirectChain),
        Box::new(Ssrf),
        Box::new(InfoLeakError),
        Box::new(InfoLeakDebug),
        Box::new(RaceCondition),
        Box::new(RateLimit),
        Box::new(CachePoison),
        Box::new(DesyncSync),
        Box::new(H2Desync),
        Box::new(GraphqlIntrospection),
        Box::new(GrpcReflection),
        Box::new(WsOrigin),
        Box::new(UploadExt),
        Box::new(H3Alpn),
        Box::new(AjpProbe),
        Box::new(FcgiProbe),
        Box::new(DnsRebind),
        Box::new(TlsConfig),
    ]
}

/// The category with this slug, if registered.
pub fn by_slug(slug: &str) -> Option<Box<dyn Category>> {
    all().into_iter().find(|c| c.slug() == slug)
}

/// Parses one category's payload data, cross-checking the declared slug, kind and blast
/// against the registry entry.
pub(crate) fn parse(slug: &str, kind: &str, blast: &str, data: &str) -> Result<Vec<Probe>> {
    let file: CategoryFile = toml::from_str(data).map_err(|e| Error::data(slug, e.to_string()))?;
    if file.category.slug != slug {
        return Err(Error::data(slug, format!("declared slug {:?} does not match registry", file.category.slug)));
    }
    if file.category.kind != kind {
        return Err(Error::data(slug, format!("declared kind {:?} does not match registry kind {kind:?}", file.category.kind)));
    }
    if file.category.blast != blast {
        return Err(Error::data(slug, format!("declared blast {:?} does not match registry blast {blast:?}", file.category.blast)));
    }
    if file.category.description.is_empty() {
        return Err(Error::data(slug, "data file declares no description".to_string()));
    }
    Ok(file.probes.into_iter().map(Probe::from).collect())
}

/// The parsed shape of one category's payload data.
#[derive(Debug, Deserialize)]
struct CategoryFile {
    /// The category meta block.
    category: Meta,
    /// The probes, in order.
    #[serde(default, rename = "probe")]
    probes: Vec<ProbeFile>,
}

/// One `[[probe]]` block as it lands from TOML.
#[derive(Debug, Deserialize)]
struct ProbeFile {
    /// The probe's name.
    name: String,
    /// Upper-case method token; GET when omitted.
    #[serde(default = "default_method")]
    method: String,
    /// Path including query.
    path: String,
    /// When the probe runs; normal when omitted.
    #[serde(default)]
    role: Role,
    /// Extra request headers.
    #[serde(default)]
    headers: Vec<(String, String)>,
    /// Body text.
    #[serde(default)]
    body: String,
    /// The oracles evaluated against the response.
    oracles: Vec<OracleSpec>,
}

impl From<ProbeFile> for Probe {
    fn from(f: ProbeFile) -> Self {
        Self {
            name: f.name,
            method: f.method.to_uppercase(),
            path: f.path,
            role: f.role,
            headers: f.headers,
            body: f.body,
            oracles: f.oracles,
        }
    }
}

/// The `[category]` block.
#[derive(Debug, Deserialize)]
struct Meta {
    /// The slug; cross-checked against the registry.
    slug: String,
    /// The job kind; cross-checked.
    kind: String,
    /// The default blast; cross-checked.
    blast: String,
    /// The description.
    #[serde(default)]
    description: String,
}

fn default_method() -> String {
    "GET".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_has_44_unique_slugs() {
        let cats = all();
        assert_eq!(cats.len(), 44);
        let slugs: std::collections::HashSet<&str> = cats.iter().map(|c| c.slug()).collect();
        assert_eq!(slugs.len(), 44);
    }

    #[test]
    fn every_category_parses_its_data() {
        for cat in all() {
            let probes = cat.probes().unwrap_or_else(|e| panic!("{}: {e}", cat.slug()));
            assert!(!probes.is_empty(), "{} has no probes", cat.slug());
            for probe in &probes {
                assert!(!probe.name.is_empty(), "{} probe unnamed", cat.slug());
                assert!(!probe.oracles.is_empty(), "{} probe {} has no oracles", cat.slug(), probe.name);
            }
        }
    }

    #[test]
    fn by_slug_finds_and_misses() {
        assert!(by_slug("sqli").is_some());
        assert!(by_slug("nope").is_none());
    }

    #[test]
    fn probe_builds_requests() {
        let cat = by_slug("sqli").unwrap();
        let probes = cat.probes().unwrap();
        let req = probes[0].to_request("app.example.com");
        assert_eq!(req.method, probes[0].method.to_uppercase());
        assert_eq!(req.host, "app.example.com");
    }
}