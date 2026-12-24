//! Fingerprint profiles: ClientHello shape, H2 SETTINGS, QUIC params and header order,
//! pinned per job and reused on every retry.
//!
//! `FingerprintLayer` sits *inside* scope enforcement, so a fingerprint can never widen
//! reach. The layer applies what each transport can honour — header order on every
//! transport, ALPN on the TLS and HTTP transports, H2 SETTINGS on the frame transports,
//! cipher order on rustls-backed ones — and records the pinned profile name in the
//! cassette, so a replay is fingerprint-identical by construction (PART 0 §0.2).

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::error::{Error, Result};

/// The seven pinned profiles, by name.
pub const PROFILE_NAMES: [&str; 7] = ["chrome", "firefox", "safari", "curl", "python", "custom", "anomalous"];

/// One pinned profile, parsed from `profiles.toml`.
#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    /// ALPN protocols, in offer order.
    pub alpn: Vec<String>,
    /// Header names placed first, in this order; the rest keep their relative order.
    pub header_order: Vec<String>,
    /// H2 SETTINGS values, written verbatim when the transport speaks H2.
    pub h2_settings: BTreeMap<String, u32>,
    /// TLS 1.3 cipher suites, in preference order.
    pub ciphers: Vec<String>,
    /// QUIC transport parameters.
    pub quic: QuicParams,
}

/// QUIC parameters a profile pins.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct QuicParams {
    /// The initial MTU offered.
    pub initial_mtu: u32,
    /// The maximum datagram frame size (0 disables datagrams).
    pub max_datagram_frame_size: u32,
}

/// Parses one profile by name from the embedded `profiles.toml`.
pub fn load(name: &str) -> Result<Profile> {
    let table: BTreeMap<String, Profile> =
        toml::from_str(include_str!("profiles.toml")).map_err(|e| Error::data("profiles.toml", e.to_string()))?;
    table.get(name).cloned().ok_or_else(|| Error::data("profiles.toml", format!("no profile {name:?}")))
}

/// Every profile, for status output.
pub fn all() -> Vec<Profile> {
    PROFILE_NAMES.iter().filter_map(|name| load(name).ok()).collect()
}

/// Orders a request's headers by the profile: named headers first in profile order, then
/// the remaining headers in their original relative order. Deterministic, so two requests
/// under one profile present the same order.
pub fn order_headers(headers: &[(String, String)], profile: &Profile) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::with_capacity(headers.len());
    for name in &profile.header_order {
        if let Some(h) = headers.iter().find(|(h, _)| h.eq_ignore_ascii_case(name)) {
            out.push(h.clone());
        }
    }
    for h in headers {
        if !profile.header_order.iter().any(|n| n.eq_ignore_ascii_case(&h.0)) {
            out.push(h.clone());
        }
    }
    out
}

/// Maps a cipher suite name to a rustls TLS 1.3 suite, for the rustls-backed transports.
/// Unknown names are skipped with an alert rather than failing the job: the suite list is
/// cover, and a missing cover suite must not stop a probe.
pub fn rustls_cipher(name: &str) -> Option<rustls::SupportedCipherSuite> {
    let target = match name {
        "TLS_AES_128_GCM_SHA256" => rustls::CipherSuite::TLS13_AES_128_GCM_SHA256,
        "TLS_AES_256_GCM_SHA384" => rustls::CipherSuite::TLS13_AES_256_GCM_SHA384,
        "TLS_CHACHA20_POLY1305_SHA256" => rustls::CipherSuite::TLS13_CHACHA20_POLY1305_SHA256,
        _ => {
            tracing::warn!(cipher = name, "unknown cipher suite; skipping");
            return None;
        }
    };
    // The suite objects live in the provider's list; match on the identifier.
    rustls::crypto::aws_lc_rs::ALL_CIPHER_SUITES.iter().copied().find(|s| s.suite() == target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_profiles_parse() {
        for name in PROFILE_NAMES {
            assert!(load(name).is_ok(), "profile {name}");
        }
        assert!(load("nope").is_err());
    }

    #[test]
    fn header_order_is_deterministic_and_total() {
        let profile = load("chrome").unwrap();
        let headers = vec![
            ("accept".to_string(), "*".to_string()),
            ("x-custom".to_string(), "1".to_string()),
            ("host".to_string(), "a".to_string()),
            ("cookie".to_string(), "c".to_string()),
        ];
        let ordered = order_headers(&headers, &profile);
        assert_eq!(ordered[0].0, "host");
        // Chrome's profile places accept before cookie; both follow host.
        assert_eq!(ordered[1].0, "accept");
        assert_eq!(ordered[2].0, "cookie");
        // x-custom is not in the profile's order: it keeps its relative place, last.
        assert_eq!(ordered.last().unwrap().0, "x-custom");
        assert_eq!(ordered.len(), headers.len());
    }
}