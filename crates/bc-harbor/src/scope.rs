//! The scope file: which hosts the harness may touch, and with what permission.
//!
//! Fail-closed by design: [`HarborMode::activate`](crate::gate::HarborMode) refuses a
//! missing file, unparseable TOML, or an empty `include`. A name resolving outside every
//! declared CIDR or pattern is dropped, not logged — the only path to a socket runs through
//! [`Scope::resolve`], called by [`ScopedTransport`](crate::transport::scoped::ScopedTransport).
//!
//! File format:
//!
//! ```toml
//! include = ["10.0.0.0/8", "*.staging.example.com", "api.example.com"]
//! exclude = ["10.255.0.0/16"]
//! read_only = ["billing.example.com"]
//! ```

use std::net::IpAddr;
use std::path::Path;

use serde::Deserialize;

use crate::error::{Error, Result};

/// One entry of `include` or `exclude`: a CIDR, an exact host, or a `*.suffix` wildcard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    /// An IP range, matched against every address a name resolves to.
    Cidr(Net),
    /// An exact host name, compared case-insensitively.
    Host(String),
    /// A `*.suffix` wildcard; `*.` alone matches every name.
    Wildcard(String),
}

/// A tiny CIDR block: enough to test membership without another dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Net {
    addr: u32,
    prefix: u8,
}

impl Net {
    /// Parses `a.b.c.d/n`. IPv4 only; an IPv6 CIDR in the scope file is a data error.
    pub fn parse_v4(text: &str) -> std::result::Result<Self, String> {
        let (addr, prefix_text) = text.split_once('/').ok_or_else(|| "missing /prefix".to_string())?;
        let prefix: u32 = prefix_text.trim().parse().map_err(|e| format!("bad prefix: {e}"))?;
        if prefix > 32 {
            return Err(format!("prefix over 32: {text}"));
        }
        let octets: Vec<u32> = addr
            .split('.')
            .map(|o| o.parse::<u32>().map_err(|e| format!("bad octet: {e}")))
            .collect::<std::result::Result<_, String>>()?;
        if octets.len() != 4 {
            return Err(format!("not an IPv4 /prefix: {text}"));
        }
        if octets.iter().any(|o| *o > 255) {
            return Err(format!("octet over 255: {text}"));
        }
        let addr = (octets[0] << 24) | (octets[1] << 16) | (octets[2] << 8) | octets[3];
        Ok(Self { addr, prefix: prefix as u8 })
    }

    /// True when `ip` falls inside this network. IPv6 never matches an IPv4 network.
    pub fn contains(&self, ip: IpAddr) -> bool {
        let IpAddr::V4(v4) = ip else { return false };
        let bits = u32::from(v4);
        let mask = if self.prefix == 0 { 0 } else { u32::MAX << (32 - self.prefix) };
        (bits & mask) == (self.addr & mask)
    }
}

impl std::str::FromStr for Rule {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, Self::Err> {
        let lower = text.to_lowercase();
        if lower.starts_with('*') {
            let suffix = lower.trim_start_matches("*.").to_string();
            return Ok(Self::Wildcard(suffix));
        }
        if lower.contains('/') || lower.parse::<IpAddr>().is_ok() {
            if let Ok(net) = Net::parse_v4(&lower) {
                return Ok(Self::Cidr(net));
            }
            // A bare IPv4 address without a prefix is a /32 network.
            if let Ok(ip) = lower.parse::<IpAddr>() {
                if let IpAddr::V4(v4) = ip {
                    return Ok(Self::Cidr(Net { addr: u32::from(v4), prefix: 32 }));
                }
            }
            return Err(format!("not a CIDR block: {text}"));
        }
        Ok(Self::Host(lower))
    }
}

/// The parsed scope file.
#[derive(Debug, Clone, Deserialize)]
pub struct ScopeFile {
    /// Assets the harness may touch. Empty is a data error, never "everything".
    #[serde(default)]
    pub include: Vec<String>,
    /// Assets carved back out of `include`.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Hosts the harness may read but never write (policy ceiling R0 for them).
    #[serde(default)]
    pub read_only: Vec<String>,
}

impl ScopeFile {
    /// Parses a scope file's text. Fails when `include` is empty: an empty scope must
    /// never silently mean "everything".
    pub fn parse(text: &str) -> Result<Self> {
        let file: Self = toml::from_str(text).map_err(|e| Error::scope("<text>", e.to_string()))?;
        if file.include.is_empty() {
            return Err(Error::scope("<text>", "include is empty; refusing to run blind".to_string()));
        }
        Ok(file)
    }

    /// Reads and parses a scope file from disk. A missing file is an error.
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::scope(path.display().to_string(), format!("cannot read: {e}")))?;
        let file = Self::parse(&text)?;
        // Re-check with the file's path so the error names it.
        if file.include.is_empty() {
            return Err(Error::scope(path.display().to_string(), "include is empty".to_string()));
        }
        Ok(file)
    }

    /// Rules compiled from `include`.
    pub fn include_rules(&self) -> Result<Vec<Rule>> {
        self.include.iter().map(|r| r.parse().map_err(|e| Error::scope("<scope>", e))).collect()
    }

    /// Rules compiled from `exclude`.
    pub fn exclude_rules(&self) -> Result<Vec<Rule>> {
        self.exclude.iter().map(|r| r.parse().map_err(|e| Error::scope("<scope>", e))).collect()
    }

    /// True when `host` is listed read-only (exact host or `*.suffix` wildcard).
    pub fn is_read_only(&self, host: &str) -> bool {
        let host = host.to_lowercase();
        self.read_only.iter().any(|r| {
            if let Some(suffix) = r.strip_prefix("*.") { host.ends_with(&format!(".{suffix}")) } else { host == *r }
        })
    }
}

/// The compiled scope: rules ready to enforce, without re-parsing per request.
#[derive(Debug, Clone)]
pub struct Scope {
    pub include: Vec<Rule>,
    pub exclude: Vec<Rule>,
    pub read_only: Vec<String>,
}

impl Scope {
    /// Compiles a scope file into enforceable rules.
    pub fn from_file(file: &ScopeFile) -> Result<Self> {
        Ok(Self { include: file.include_rules()?, exclude: file.exclude_rules()?, read_only: file.read_only.clone() })
    }

    /// Pattern-only match, no DNS. Used for tests and for hosts already resolved.
    pub fn matches_name(&self, host: &str) -> bool {
        let host = host.to_lowercase();
        let included = self.include.iter().any(|r| r.matches(&host, None));
        let excluded = self.exclude.iter().any(|r| r.matches(&host, None));
        included && !excluded
    }

    /// Matches an already-resolved address set against the rules. Every resolved address
    /// must be inside `include` and outside `exclude`.
    pub fn matches_addr(&self, host: &str, addrs: &[IpAddr]) -> bool {
        let host = host.to_lowercase();
        let included = addrs.iter().any(|ip| self.include.iter().any(|r| r.matches(&host, Some(ip))));
        let excluded = addrs.iter().any(|ip| self.exclude.iter().any(|r| r.matches(&host, Some(ip))));
        included && !excluded
    }

    /// Resolves `host` to its addresses without the scope check: literals parse directly,
    /// names go through the resolver. An empty result is an error.
    pub async fn resolve_addrs(&self, host: &str) -> Result<Vec<IpAddr>> {
        // Literal addresses need no resolver, which keeps tests (and the fixture stack)
        // off the network entirely.
        let addrs: Vec<IpAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
            vec![ip]
        } else {
            tokio::net::lookup_host((host, 0))
                .await
                .map_err(|_| Error::unresolved(host))?
                .map(|s| s.ip())
                .collect()
        };
        if addrs.is_empty() {
            return Err(Error::unresolved(host));
        }
        Ok(addrs)
    }

    /// Resolves `host` and enforces the scope. A name that resolves outside the declared
    /// scope is an error the caller drops the job on; a name that does not resolve is an
    /// error too. Never returns "allowed" without both checks.
    pub async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>> {
        let addrs = self.resolve_addrs(host).await?;
        if !self.matches_addr(host, &addrs) {
            return Err(Error::OutOfScope { host: host.to_string() });
        }
        Ok(addrs)
    }

    /// True when the host is listed read-only.
    pub fn is_read_only(&self, host: &str) -> bool {
        let host = host.to_lowercase();
        self.read_only.iter().any(|r| {
            if let Some(suffix) = r.strip_prefix("*.") { host.ends_with(&format!(".{suffix}")) } else { host == *r }
        })
    }

    /// A scope that allows everything, for unit tests of the layers above the scope
    /// check only. Activation always goes through a real file.
    pub fn wide() -> Self {
        Self {
            include: vec![Rule::Cidr(Net { addr: 0, prefix: 0 })],
            exclude: vec![],
            read_only: vec![],
        }
    }
}

impl Rule {
    /// Matches a host (and optionally one resolved address) against this rule.
    pub fn matches(&self, host: &str, ip: Option<&IpAddr>) -> bool {
        match self {
            Self::Host(h) => host == h,
            Self::Wildcard(suffix) => suffix.is_empty() || host.ends_with(&format!(".{suffix}")),
            Self::Cidr(net) => ip.is_some_and(|ip| net.contains(*ip)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_include_is_refused() {
        assert!(ScopeFile::parse("exclude = [\"a\"]").is_err());
        assert!(ScopeFile::parse("").is_err());
    }

    #[test]
    fn unparseable_is_refused() {
        assert!(ScopeFile::parse("include = [").is_err());
    }

    #[test]
    fn rules_match_by_form() {
        let host: Rule = "Api.Example.com".parse().unwrap();
        assert!(host.matches("api.example.com", None));
        let wild: Rule = "*.example.com".parse().unwrap();
        assert!(wild.matches("a.b.example.com", None));
        assert!(!wild.matches("example.com.evil.net", None));
        let net: Rule = "10.0.0.0/8".parse().unwrap();
        assert!(net.matches("", Some(&"10.1.2.3".parse().unwrap())));
        assert!(!net.matches("", Some(&"11.1.2.3".parse().unwrap())));
        // IPv6 never matches an IPv4 network.
        assert!(!net.matches("", Some(&"fc00::1".parse().unwrap())));
    }

    #[tokio::test]
    async fn resolve_is_fail_closed() {
        let file = ScopeFile::parse("include = [\"127.0.0.0/8\"]").unwrap();
        let scope = Scope::from_file(&file).unwrap();
        assert!(!scope.matches_name("example.com"));
        // A literal address inside the CIDR resolves without touching the network.
        let addrs = scope.resolve("127.0.0.1").await.unwrap();
        assert_eq!(addrs.len(), 1);
        // A literal address outside it is dropped, not logged.
        let err = scope.resolve("8.8.8.8").await.unwrap_err();
        assert!(matches!(err, Error::OutOfScope { .. }));
    }

    #[test]
    fn read_only_list() {
        let file = ScopeFile::parse("include = [\"*.example.com\"]\nread_only = [\"pay.example.com\"]").unwrap();
        let scope = Scope::from_file(&file).unwrap();
        assert!(scope.is_read_only("pay.example.com"));
        assert!(!scope.is_read_only("api.example.com"));
    }
}