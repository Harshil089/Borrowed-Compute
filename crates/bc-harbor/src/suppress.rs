//! False-positive suppression (PART 5 §5.6): the rules that keep a noisy target from
//! manufacturing findings.
//!
//! - Wildcard hosts: a hit must beat the wildcard baseline by content hash.
//! - Reflectors: a raw echo is `info`; only a parse-explainable divergence counts.
//! - WAF pages: `blocked`, not `negative` — one evasion retry, then park.
//! - CDN error pages are excluded from content oracles.
//! - A mid-job 302-to-login invalidates the session and re-authenticates.
//! - Semantic collapse: `(category, endpoint_template, param, family)` makes 400
//!   paginated URLs one finding with a count.

use std::collections::BTreeMap;

use crate::oracle::Verdict;

/// True when the hit's content hash beats the wildcard baseline's (PART 5 §5.6): the
/// host answered with something other than its wildcard body.
pub fn beats_wildcard(hit_hash: &str, baseline_hash: &str) -> bool {
    hit_hash != baseline_hash
}

/// The echo kind of a reflector (PART 5 §5.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EchoKind {
    /// The body is the payload echoed raw: `info`, not a confirmation.
    Raw,
    /// The body diverges from the payload in a way the parser can explain.
    Divergent,
}

/// Classifies a reflector hit: a body whose trimmed content equals the payload is a raw
/// echo; anything else diverges.
pub fn echo_kind(body: &str, payload: &str) -> EchoKind {
    if body.trim() == payload { EchoKind::Raw } else { EchoKind::Divergent }
}

/// The verdict a reflector hit earns: a raw echo stays `Quiet` (info), only a
/// parse-explainable divergence fires.
pub fn echo_verdict(kind: EchoKind) -> Verdict {
    match kind {
        EchoKind::Raw => Verdict::Quiet,
        EchoKind::Divergent => Verdict::Fired,
    }
}

/// True when the response is a WAF page (PART 5 §5.6): the verdict is `blocked`, not
/// `negative` — one evasion retry, then park. The check is a documented heuristic:
/// known gate markers, or a blocking status with a blocked body.
pub fn waf_blocked(status: u16, body: &str) -> bool {
    let low = body.to_lowercase();
    low.contains("captcha")
        || low.contains("attention required")
        || low.contains("firewall")
        || low.contains("cf-error")
        || (matches!(status, 403 | 429 | 503) && low.contains("blocked"))
}

/// True when the response is a CDN error page (PART 5 §5.6): excluded from content
/// oracles, never a confirmation.
pub fn cdn_error(status: u16, body: &str) -> bool {
    if status < 400 {
        return false;
    }
    let low = body.to_lowercase();
    low.contains("cloudfront") || low.contains("akamai") || low.contains("error 1000") || low.contains("varnish") || low.contains("cdn error")
}

/// True when the response is a mid-job redirect to login (PART 5 §5.6): the session is
/// invalidated and the executor re-authenticates before continuing.
pub fn login_redirect(status: u16, location: Option<&str>) -> bool {
    if !matches!(status, 301 | 302 | 303 | 307 | 308) {
        return false;
    }
    location.is_some_and(|loc| {
        let low = loc.to_lowercase();
        low.contains("login") || low.contains("signin") || low.contains("/auth")
    })
}

/// The semantic collapse key (PART 5 §5.6): `(category, endpoint_template, param,
/// family)`. 400 paginated URLs collapse onto one key — one finding with a count.
pub fn collapse_key(category: &str, endpoint_template: &str, param: &str, family: &str) -> String {
    let joined = format!("{category}\u{0}{endpoint_template}\u{0}{param}\u{0}{family}");
    blake3::hash(joined.as_bytes()).to_hex().to_string()
}

/// Counts observations per collapse key, so a paginated sweep reports one finding
/// with a count instead of one finding per page.
#[derive(Debug, Default)]
pub struct Collapser {
    counts: BTreeMap<String, usize>,
}

impl Collapser {
    /// Records one observation under `key`, returning the running count.
    pub fn observe(&mut self, key: &str) -> usize {
        let entry = self.counts.entry(key.to_string()).or_insert(0);
        *entry += 1;
        *entry
    }

    /// The count recorded under `key`; zero when unseen.
    pub fn count(&self, key: &str) -> usize {
        self.counts.get(key).copied().unwrap_or(0)
    }

    /// The keys observed so far, in key order.
    pub fn keys(&self) -> Vec<&str> {
        self.counts.keys().map(String::as_str).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_and_reflector_rules() {
        assert!(beats_wildcard("aaa", "bbb"));
        assert!(!beats_wildcard("aaa", "aaa"));

        // A raw echo is info; a divergence counts.
        assert_eq!(echo_kind("  <script>x</script>  ", "<script>x</script>"), EchoKind::Raw);
        assert_eq!(echo_verdict(EchoKind::Raw), Verdict::Quiet);
        assert_eq!(echo_kind("<p>error: unexpected }</p>", "<script>x</script>"), EchoKind::Divergent);
        assert_eq!(echo_verdict(EchoKind::Divergent), Verdict::Fired);
    }

    #[test]
    fn waf_and_cdn_and_login() {
        assert!(waf_blocked(403, "blocked by firewall"));
        assert!(waf_blocked(200, "Please complete the captcha"));
        assert!(!waf_blocked(200, "seeded needle"));
        assert!(cdn_error(503, "cloudfront error"));
        assert!(!cdn_error(200, "cloudfront error"));
        assert!(login_redirect(302, Some("/login?next=/admin")));
        assert!(!login_redirect(302, Some("/search")));
        assert!(!login_redirect(200, Some("/login")));
    }

    #[test]
    fn semantic_collapse_counts_pages() {
        let key = collapse_key("sqli", "/search?q={id}", "q", "content_signature");
        let mut c = Collapser::default();
        // 400 paginated URLs collapse onto one key.
        for _ in 0..400 {
            c.observe(&key);
        }
        assert_eq!(c.count(&key), 400);
        assert_eq!(c.keys().len(), 1);
        // A different param family is a different finding.
        let other = collapse_key("sqli", "/search?q={id}", "sort", "content_signature");
        assert_ne!(key, other);
        assert_eq!(c.count(&other), 0);
    }
}