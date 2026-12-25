//! Chain pairs (PART 6 §6.4): the documented combinations that compose into a larger
//! impact. Each pair carries the `composed_of` edge both findings cite, and a chain
//! lifts the severity one band — the report's gate for a `Critical` claim.

use serde::{Deserialize, Serialize};

use crate::ladder::Severity;

/// One documented chain (PART 6 §6.4): two category slugs and the impact the pair
/// reaches when both fire on the same asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainPair {
    /// The first category slug.
    pub first: &'static str,
    /// The second category slug.
    pub second: &'static str,
    /// The composed impact, in words.
    pub impact: &'static str,
}

/// The six documented chain pairs.
pub const CHAINS: &[ChainPair] = &[
    ChainPair { first: "open_redirect", second: "auth_bypass", impact: "an open redirect feeds a bypassed auth gate: the session never meets the credential check" },
    ChainPair { first: "ssrf", second: "exposed_env", impact: "the server fetches its own environment: internal metadata and secrets come back through the fetch" },
    ChainPair { first: "upload_ext", second: "path_traversal", impact: "an unchecked extension lands a file outside the web root" },
    ChainPair { first: "cache_poison", second: "xss_stored", impact: "the poisoned cache serves the stored markup to every visitor" },
    ChainPair { first: "idor", second: "graphql_introspection", impact: "introspection maps the schema, the idor walks it record by record" },
    ChainPair { first: "ssti", second: "ssrf", impact: "the template engine fetches: the injection reaches the internal network" },
];

/// The chains `slug` participates in.
pub fn chains_for(slug: &str) -> Vec<ChainPair> {
    CHAINS.iter().filter(|c| c.first == slug || c.second == slug).copied().collect()
}

/// The `composed_of` edges for `slug`: the other slugs in every chain it belongs to.
pub fn composed_of(slug: &str) -> Vec<&'static str> {
    chains_for(slug).iter().map(|c| if c.first == slug { c.second } else { c.first }).collect()
}

/// Lifts a severity one band along the ladder — the chain bonus of PART 6 §6.4 — capped
/// at [`Severity::Critical`].
pub fn bump(severity: Severity) -> Severity {
    match severity {
        Severity::Low => Severity::Medium,
        Severity::Medium => Severity::High,
        Severity::High => Severity::Critical,
        Severity::Critical => Severity::Critical,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chains_are_complete() {
        // Six pairs, each naming two distinct slugs: twelve names in total.
        assert_eq!(CHAINS.len(), 6);
        let slugs: Vec<&str> = CHAINS.iter().flat_map(|c| [c.first, c.second]).collect();
        assert_eq!(slugs.len(), 12, "each pair names two distinct slugs");
    }

    #[test]
    fn composed_of_lists_the_partner() {
        let edges = composed_of("ssrf");
        assert!(edges.contains(&"exposed_env"), "ssrf pairs with exposed_env");
        assert!(edges.contains(&"ssti"), "ssrf pairs with ssti");
        assert_eq!(composed_of("unknown_slug").len(), 0);
    }

    #[test]
    fn bump_lifts_one_band_and_caps() {
        assert_eq!(bump(Severity::Low), Severity::Medium);
        assert_eq!(bump(Severity::Medium), Severity::High);
        assert_eq!(bump(Severity::High), Severity::Critical);
        assert_eq!(bump(Severity::Critical), Severity::Critical);
    }
}