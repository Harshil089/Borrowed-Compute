//! The category registry: 44 categories, each with its own payload data file under
//! `data/<slug>.toml` and its own module under `src/categories/<slug>.rs`.
//!
//! A category is a closed entry in the registry: slug, job kind, default blast class and
//! the probes it fires. Probes live in TOML so payload data is reviewable without
//! recompiling; the [`category!`] macro generates the Rust side and embeds the data with
//! `include_str!`, so a missing file is a build error, not a runtime surprise. Parsing
//! cross-checks the file's declared slug/kind/blast against the registry entry — a
//! mismatched data file fails fast with a data error.
//!
//! Every category also carries the six-part matrix body (PART 4): surface, primitives,
//! oracle, FP control, escalation and evidence, in the `[category]` block of its data
//! file. [`Category::parts`] parses and validates all six; none may be empty.
//! [`MATRIX`] records how the C-01..C-44 matrix maps onto the registry slugs.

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

/// The six-part matrix body of a category (PART 4): the six aspects every entry carries,
/// all parsed from the `[category]` block of its payload data.
#[derive(Debug, Clone)]
pub struct Parts {
    /// What the entry touches on the target.
    pub surface: String,
    /// The probes and payloads it fires.
    pub primitives: String,
    /// How a hit is decided.
    pub oracle: String,
    /// The clean-control run that separates signal from noise.
    pub fp_control: String,
    /// Where a confirmed hit escalates, under the blast ceiling.
    pub escalation: String,
    /// The artifacts a finding cites.
    pub evidence: String,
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

    /// The six-part matrix body, parsed and validated from the payload data. A missing or
    /// empty part is a data error, never a silent default.
    fn parts(&self) -> Result<Parts> {
        parse_parts(self.slug(), self.data())
    }

    /// The surface the entry covers. Empty when the data fails to parse; prefer
    /// [`parts`](Category::parts) where the error matters.
    fn surface(&self) -> String {
        self.parts().map(|p| p.surface).unwrap_or_default()
    }
    /// The primitives the entry fires.
    fn primitives(&self) -> String {
        self.parts().map(|p| p.primitives).unwrap_or_default()
    }
    /// How the entry decides a hit.
    fn oracle(&self) -> String {
        self.parts().map(|p| p.oracle).unwrap_or_default()
    }
    /// The false-positive control the entry carries.
    fn fp_control(&self) -> String {
        self.parts().map(|p| p.fp_control).unwrap_or_default()
    }
    /// Where a confirmed hit escalates.
    fn escalation(&self) -> String {
        self.parts().map(|p| p.escalation).unwrap_or_default()
    }
    /// The evidence a finding cites.
    fn evidence(&self) -> String {
        self.parts().map(|p| p.evidence).unwrap_or_default()
    }
}

/// The PART 4 matrix: the C-number, title and registry slugs of every matrix entry.
/// Entries map onto the 44 registry slugs; a slug may carry more than one entry where its
/// surface overlaps, and an entry may span several slugs.
pub const MATRIX: [(&str, &str, &str); 44] = [
    ("C-01", "Asset discovery", "dns_rebind, ajp_probe, fcgi_probe"),
    ("C-02", "Certificates & CT", "tls_config"),
    ("C-03", "Subdomain takeover", "dns_rebind"),
    ("C-04", "Vhost & SNI axes", "tls_config"),
    ("C-05", "Content & path discovery", "dir_listing, exposed_admin, exposed_env, exposed_git, info_leak_debug, info_leak_error"),
    ("C-06", "Parameter mining", "sqli, nosql_injection"),
    ("C-07", "JavaScript analysis", "xss_reflected"),
    ("C-08", "Source maps", "exposed_git"),
    ("C-09", "Injection & DOM", "xss_reflected, xss_stored"),
    ("C-10", "Cross-origin messaging", "ws_origin"),
    ("C-11", "Prototype pollution", "nosql_injection"),
    ("C-12", "CSP & type trust", "csp_weak, header_missing"),
    ("C-13", "CORS", "cors_misconfig"),
    ("C-14", "CSRF & state hygiene", "method_tampering"),
    ("C-15", "Clickjacking & frames", "clickjacking, header_missing"),
    ("C-16", "XS-leaks", "clickjacking"),
    ("C-17", "Auth flows", "auth_bypass"),
    ("C-18", "Passkeys & WebAuthn", "auth_bypass"),
    ("C-19", "OAuth & SSO", "auth_bypass"),
    ("C-20", "SAML", "jwt_alg_confusion"),
    ("C-21", "JWT", "jwt_none, jwt_alg_confusion"),
    ("C-22", "Session management", "session_fixation, cookie_flags"),
    ("C-23", "IDOR & BFLA", "idor, bfla"),
    ("C-24", "SQL & query injection", "sqli"),
    ("C-25", "NoSQL", "nosql_injection"),
    ("C-26", "LDAP & XPath", "sqli"),
    ("C-27", "Template injection", "ssti"),
    ("C-28", "Command injection", "cmd_injection"),
    ("C-29", "Deserialization", "xxe"),
    ("C-30", "XXE", "xxe"),
    ("C-31", "SSRF", "ssrf"),
    ("C-32", "Open redirect", "open_redirect, redirect_chain"),
    ("C-33", "Traversal & LFI", "path_traversal"),
    ("C-34", "Uploads", "upload_ext"),
    ("C-35", "Desync", "desync_sync, h2_desync, h3_alpn"),
    ("C-36", "Cache poisoning", "cache_poison"),
    ("C-37", "Host header & header injection", "crlf_injection"),
    ("C-38", "Parameter pollution", "nosql_injection"),
    ("C-39", "WebSockets", "ws_origin"),
    ("C-40", "Races", "race_condition"),
    ("C-41", "Business logic", "race_condition"),
    ("C-42", "Rate limits", "rate_limit"),
    ("C-43", "GraphQL & reflection", "graphql_introspection, grpc_reflection"),
    ("C-44", "AI & MCP", "ssti"),
];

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

pub mod sqli;
pub mod ssti;
pub mod cmd_injection;
pub mod nosql_injection;
pub mod crlf_injection;
pub mod path_traversal;
pub mod xxe;
pub mod xss_reflected;
pub mod xss_stored;
pub mod jwt_none;
pub mod jwt_alg_confusion;
pub mod session_fixation;
pub mod auth_bypass;
pub mod idor;
pub mod bfla;
pub mod method_tampering;
pub mod exposed_admin;
pub mod exposed_env;
pub mod exposed_git;
pub mod dir_listing;
pub mod header_missing;
pub mod csp_weak;
pub mod cors_misconfig;
pub mod clickjacking;
pub mod cookie_flags;
pub mod open_redirect;
pub mod redirect_chain;
pub mod ssrf;
pub mod info_leak_error;
pub mod info_leak_debug;
pub mod race_condition;
pub mod rate_limit;
pub mod cache_poison;
pub mod desync_sync;
pub mod h2_desync;
pub mod graphql_introspection;
pub mod grpc_reflection;
pub mod ws_origin;
pub mod upload_ext;
pub mod h3_alpn;
pub mod ajp_probe;
pub mod fcgi_probe;
pub mod dns_rebind;
pub mod tls_config;

// -- registry ---------------------------------------------------------------------

/// Every registered category, in registry order.
pub fn all() -> Vec<Box<dyn Category>> {
    vec![
        Box::new(sqli::Sqli),
        Box::new(ssti::Ssti),
        Box::new(cmd_injection::CmdInjection),
        Box::new(nosql_injection::NosqlInjection),
        Box::new(crlf_injection::CrlfInjection),
        Box::new(path_traversal::PathTraversal),
        Box::new(xxe::Xxe),
        Box::new(xss_reflected::XssReflected),
        Box::new(xss_stored::XssStored),
        Box::new(jwt_none::JwtNone),
        Box::new(jwt_alg_confusion::JwtAlgConfusion),
        Box::new(session_fixation::SessionFixation),
        Box::new(auth_bypass::AuthBypass),
        Box::new(idor::Idor),
        Box::new(bfla::Bfla),
        Box::new(method_tampering::MethodTampering),
        Box::new(exposed_admin::ExposedAdmin),
        Box::new(exposed_env::ExposedEnv),
        Box::new(exposed_git::ExposedGit),
        Box::new(dir_listing::DirListing),
        Box::new(header_missing::HeaderMissing),
        Box::new(csp_weak::CspWeak),
        Box::new(cors_misconfig::CorsMisconfig),
        Box::new(clickjacking::Clickjacking),
        Box::new(cookie_flags::CookieFlags),
        Box::new(open_redirect::OpenRedirect),
        Box::new(redirect_chain::RedirectChain),
        Box::new(ssrf::Ssrf),
        Box::new(info_leak_error::InfoLeakError),
        Box::new(info_leak_debug::InfoLeakDebug),
        Box::new(race_condition::RaceCondition),
        Box::new(rate_limit::RateLimit),
        Box::new(cache_poison::CachePoison),
        Box::new(desync_sync::DesyncSync),
        Box::new(h2_desync::H2Desync),
        Box::new(graphql_introspection::GraphqlIntrospection),
        Box::new(grpc_reflection::GrpcReflection),
        Box::new(ws_origin::WsOrigin),
        Box::new(upload_ext::UploadExt),
        Box::new(h3_alpn::H3Alpn),
        Box::new(ajp_probe::AjpProbe),
        Box::new(fcgi_probe::FcgiProbe),
        Box::new(dns_rebind::DnsRebind),
        Box::new(tls_config::TlsConfig),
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

/// Parses the six-part matrix body from one category's payload data. A missing or empty
/// part is a data error, never a silent default.
pub(crate) fn parse_parts(slug: &str, data: &str) -> Result<Parts> {
    let file: CategoryFile = toml::from_str(data).map_err(|e| Error::data(slug, e.to_string()))?;
    let m = &file.category;
    let parts = [
        ("surface", &m.surface),
        ("primitives", &m.primitives),
        ("oracle", &m.oracle),
        ("fp_control", &m.fp_control),
        ("escalation", &m.escalation),
        ("evidence", &m.evidence),
    ];
    for (name, value) in parts {
        if value.is_empty() {
            return Err(Error::data(slug, format!("category data declares no {name}")));
        }
    }
    Ok(Parts {
        surface: m.surface.clone(),
        primitives: m.primitives.clone(),
        oracle: m.oracle.clone(),
        fp_control: m.fp_control.clone(),
        escalation: m.escalation.clone(),
        evidence: m.evidence.clone(),
    })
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
    /// The oracles evaluated against the response; baseline and control probes carry none.
    #[serde(default)]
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
    /// The six-part matrix body; each part must be present and non-empty.
    #[serde(default)]
    surface: String,
    /// The primitives part of the matrix body.
    #[serde(default)]
    primitives: String,
    /// The oracle part of the matrix body.
    #[serde(default)]
    oracle: String,
    /// The FP-control part of the matrix body.
    #[serde(default)]
    fp_control: String,
    /// The escalation part of the matrix body.
    #[serde(default)]
    escalation: String,
    /// The evidence part of the matrix body.
    #[serde(default)]
    evidence: String,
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
                // Baseline and control probes carry no oracles; their role is their work.
                if probe.role == Role::Normal {
                    assert!(!probe.oracles.is_empty(), "{} probe {} has no oracles", cat.slug(), probe.name);
                }
            }
        }
    }

    #[test]
    fn every_category_carries_the_six_part_body() {
        for cat in all() {
            let parts = cat.parts().unwrap_or_else(|e| panic!("{}: {e}", cat.slug()));
            for (name, value) in [
                ("surface", &parts.surface),
                ("primitives", &parts.primitives),
                ("oracle", &parts.oracle),
                ("fp_control", &parts.fp_control),
                ("escalation", &parts.escalation),
                ("evidence", &parts.evidence),
            ] {
                assert!(!value.is_empty(), "{} declares no {name}", cat.slug());
            }
        }
    }

    #[test]
    fn every_category_carries_a_control_probe() {
        for cat in all() {
            let probes = cat.probes().unwrap_or_else(|e| panic!("{}: {e}", cat.slug()));
            assert!(probes.iter().any(|p| p.role == Role::Control), "{} has no control probe", cat.slug());
        }
    }

    #[test]
    fn matrix_covers_all_forty_four_entries_and_every_slug() {
        assert_eq!(MATRIX.len(), 44);
        for (i, (c, _, _)) in MATRIX.iter().enumerate() {
            assert_eq!(*c, format!("C-{:02}", i + 1), "matrix entry {i} is {c}");
        }
        let mapped: std::collections::HashSet<&str> = MATRIX.iter().flat_map(|(_, _, slugs)| slugs.split(", ")).collect();
        let slugs: std::collections::HashSet<&str> = all().iter().map(|c| c.slug()).collect();
        for slug in &mapped {
            assert!(slugs.contains(slug), "matrix maps to unregistered slug {slug}");
        }
        for slug in &slugs {
            assert!(mapped.contains(slug), "slug {slug} is not mapped in the matrix");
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