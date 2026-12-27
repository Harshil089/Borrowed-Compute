//! Pivot reach (HARBOR POST PART 6 §6.2): what internal addresses the host can see,
//! parsed from the bounded `ss`/`ip` output of stage G-05, and classified into internal
//! versus external reach. The harness measures reach; it never walks it without a
//! declared plan — a pivot candidate is a record, not an action.

use serde::{Deserialize, Serialize};

/// One internal address family the host reached.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reach {
    /// Internal IPv4/IPv6 addresses seen (RFC1918, loopback, link-local, ULA).
    pub internal: Vec<String>,
    /// Everything else seen.
    pub external: Vec<String>,
    /// True when the cloud metadata address `169.254.169.254` appeared.
    pub metadata: bool,
}

/// Parses every IPv4-shaped token out of `ss`/`ip` output: four dot-separated octets,
/// each 0–255. Other shapes are ignored — the classifier is conservative.
#[must_use]
pub fn parse_addresses(output: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in output.split(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == '[' || c == ']' || c == ':') {
        if token.is_empty() {
            continue;
        }
        let octets: Vec<&str> = token.split('.').collect();
        if octets.len() != 4 {
            continue;
        }
        if octets.iter().all(|o| !o.is_empty() && o.len() <= 3 && o.chars().all(|c| c.is_ascii_digit()) && o.parse::<u8>().is_ok()) {
            out.push(token.to_string());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// True when `ip` is internal: RFC1918, loopback, link-local, or the metadata address.
#[must_use]
pub fn is_internal(ip: &str) -> bool {
    let octets: Vec<u32> = ip.split('.').filter_map(|o| o.parse().ok()).collect();
    if octets.len() != 4 {
        return false;
    }
    let (a, b) = (octets[0], octets[1]);
    a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || a == 127
        || (a == 169 && b == 254)
}

/// Classifies parsed addresses into internal and external reach.
#[must_use]
pub fn classify(addrs: &[String]) -> Reach {
    let mut internal = Vec::new();
    let mut external = Vec::new();
    let mut metadata = false;
    for a in addrs {
        if a == "169.254.169.254" {
            metadata = true;
        }
        if is_internal(a) {
            internal.push(a.clone());
        } else {
            external.push(a.clone());
        }
    }
    Reach { internal, external, metadata }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ipv4_tokens_only() {
        let out = "tcp LISTEN 0 128 10.0.0.5:8080 0.0.0.0:* and 93.184.216.34:443 plus v9";
        let addrs = parse_addresses(out);
        assert!(addrs.contains(&"10.0.0.5".to_string()));
        assert!(addrs.contains(&"0.0.0.0".to_string()));
        assert!(addrs.contains(&"93.184.216.34".to_string()));
        assert!(!addrs.contains(&"v9".to_string()));
    }

    #[test]
    fn classification_splits_internal_external() {
        let addrs = parse_addresses("10.1.2.3 192.168.0.1 8.8.8.8 169.254.169.254 172.16.0.9 172.32.0.1");
        let r = classify(&addrs);
        assert!(r.internal.contains(&"10.1.2.3".to_string()));
        assert!(r.internal.contains(&"172.16.0.9".to_string()));
        assert!(!r.internal.contains(&"172.32.0.1".to_string()));
        assert!(r.external.contains(&"8.8.8.8".to_string()));
        assert!(r.metadata);
    }
}