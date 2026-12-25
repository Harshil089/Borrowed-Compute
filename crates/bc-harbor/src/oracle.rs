//! Oracle specs and their evaluation over evidence.
//!
//! A finding needs two independent oracle families, at least one strong (PART 1 §1.3).
//! Families are a closed enum so "independent" is decidable; strength is declared per
//! probe in the payload data and checked at [`Finding`](crate::finding::Finding) build.

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// An oracle family. Two confirmations from the same family are one signal, not two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    /// Server-side injection: SQL, command, template, header splitting.
    Injection,
    /// Client-side injection: reflected or stored markup.
    CrossSite,
    /// Object-level or function-level access control.
    AccessControl,
    /// Authentication and session handling.
    Authentication,
    /// Server or transport configuration.
    Configuration,
    /// Data that should not leave, and does.
    InformationDisclosure,
    /// Where a request is routed: redirects, vhosts, protocols, smuggling.
    RequestRouting,
    /// Protocol behaviour beyond the request line.
    Protocol,
    /// Time side channels and race windows.
    Timing,
    /// Resource handling: uploads, caches, SSRF reach.
    Resource,
    /// Integrity of what comes back.
    Integrity,
    /// Network-level facts: DNS, certificates, ports.
    Network,
    /// Logic the model of the app got wrong.
    Logic,
    /// A diff oracle: baseline versus mutated, with a control.
    Diff,
}

/// How much a single oracle family's hit is worth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    /// Decisive on its own when paired: the signal is the bug.
    Strong,
    /// Supporting only: never counts as the strong second family alone.
    Weak,
}

/// The signal an oracle evaluates against a response. Derived from a probe's `expect`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Signal {
    /// The status equals.
    StatusEq { code: u16 },
    /// The status is one of.
    StatusIn { codes: Vec<u16> },
    /// The status is not.
    StatusNe { code: u16 },
    /// The body contains the needle, verbatim.
    BodyContains { needle: String },
    /// The body matches the regular expression.
    BodyMatches { pattern: String },
    /// A response header contains the needle.
    HeaderContains { header: String, needle: String },
    /// A response header matches the regular expression.
    HeaderMatches { header: String, pattern: String },
    /// The response took longer than the threshold in milliseconds.
    TimingAbove { ms: u64 },
    /// Fires when the exchange produced a parsed response with a non-zero status: the
    /// *absence* of a failure. In delta families the executor pairs it with a baseline
    /// and evaluates the diff instead; on a plain probe it confirms the handler answered.
    Absent,
}

/// One oracle: family, strength, and the signal that decides a hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OracleSpec {
    /// The family this oracle belongs to.
    pub family: Family,
    /// Strong or weak; checked when findings are assembled.
    pub strength: Strength,
    /// What decides a hit.
    pub signal: Signal,
    /// Human-readable description for the report.
    pub description: String,
}

impl OracleSpec {
    /// Builds a spec from its parts.
    pub fn new(
        family: Family,
        strength: Strength,
        signal: Signal,
        description: impl Into<String>,
    ) -> Self {
        Self { family, strength, signal, description: description.into() }
    }
}

/// The response side of an oracle evaluation: enough to decide every signal.
#[derive(Debug, Clone)]
pub struct Evidence {
    /// Status line code.
    pub status: u16,
    /// Response headers, in wire order.
    pub headers: Vec<(String, String)>,
    /// Response body.
    pub body: Vec<u8>,
    /// Wall milliseconds the exchange took.
    pub wall_ms: u64,
}

impl Evidence {
    /// The body as lossy UTF-8, for the text signals.
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Finds a header case-insensitively, returning all matches in wire order.
    pub fn header(&self, name: &str) -> Option<Vec<&str>> {
        let name = name.to_lowercase();
        let hits: Vec<&str> = self.headers.iter().filter(|(h, _)| h.to_lowercase() == name).map(|(_, v)| v.as_str()).collect();
        hits.first().copied().map(|_| hits)
    }
}

/// Evaluates one oracle against one response. `Err` only for a malformed regex in the
/// spec — data errors, not verdicts.
pub fn evaluate(spec: &OracleSpec, ev: &Evidence) -> Result<bool> {
    let hit = match &spec.signal {
        Signal::StatusEq { code } => ev.status == *code,
        Signal::StatusIn { codes } => codes.contains(&ev.status),
        Signal::StatusNe { code } => ev.status != *code,
        Signal::BodyContains { needle } => ev.body_text().contains(needle.as_str()),
        Signal::BodyMatches { pattern } => {
            let re = Regex::new(pattern).map_err(|e| Error::oracle(format!("bad body regex {pattern:?}: {e}")))?;
            re.is_match(&ev.body_text())
        }
        Signal::HeaderContains { header, needle } => ev
            .header(header)
            .is_some_and(|values| values.iter().any(|v| v.contains(needle.as_str()))),
        Signal::HeaderMatches { header, pattern } => {
            let re = Regex::new(pattern).map_err(|e| Error::oracle(format!("bad header regex {pattern:?}: {e}")))?;
            ev.header(header).is_some_and(|values| values.iter().any(|v| re.is_match(v)))
        }
        Signal::TimingAbove { ms } => ev.wall_ms >= *ms,
        // Absence never fires from one response alone; the executor pairs it with a
        // baseline hit and the diff family decides.
        Signal::Absent => ev.status != 0,
    };
    Ok(hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(status: u16, body: &str) -> Evidence {
        Evidence { status, headers: vec![("Server".into(), "fixture".into())], body: body.as_bytes().to_vec(), wall_ms: 5 }
    }

    #[test]
    fn signals_fire_as_declared() {
        let spec = OracleSpec::new(Family::Injection, Strength::Strong, Signal::BodyContains { needle: "seeded".into() }, "needle");
        assert!(evaluate(&spec, &ev(200, "x seeded y")).unwrap());
        assert!(!evaluate(&spec, &ev(200, "x")).unwrap());

        let timing = OracleSpec::new(Family::Timing, Strength::Weak, Signal::TimingAbove { ms: 100 }, "slow");
        assert!(!evaluate(&timing, &ev(200, "")).unwrap());

        let absent = OracleSpec::new(Family::Diff, Strength::Weak, Signal::Absent, "absence");
        assert!(evaluate(&absent, &ev(200, "")).unwrap());
        assert!(!evaluate(&absent, &ev(0, "")).unwrap());
    }

    #[test]
    fn regex_errors_are_data_errors() {
        let spec = OracleSpec::new(Family::Integrity, Strength::Weak, Signal::BodyMatches { pattern: "([".into() }, "bad");
        assert!(evaluate(&spec, &ev(200, "")).is_err());
    }

    #[test]
    fn header_lookup_is_case_insensitive() {
        let e = ev(200, "");
        assert!(e.header("server").is_some());
        assert!(e.header("x-nope").is_none());
    }
}