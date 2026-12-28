//! Oracle specs and their evaluation over evidence.
//!
//! A finding needs two independent oracle families, at least one strong (PART 1 §1.3).
//! Families are a closed enum so "independent" is decidable; strength is declared per
//! probe in the payload data and checked at [`Finding`](crate::finding::Finding) build.
//!
//! PART 5 extends the enum with the thirteen observation families of §5.1, adds the
//! family-level [`Rank`] prior, the delta-oracle spec fields (§5.2) with their
//! enqueue-time [`OracleSpec::validate`], the first-class [`Verdict`] (§5.3) —
//! `Inconclusive` is never rounded to `Quiet` — and the timing statistics of §5.4
//! (median of 5, delta over 5× baseline MAD, full series stored).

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
    /// PART 5 §5.1 — a response whose body carries a signature the target did not
    /// choose: an injected marker echoed back with structure.
    ContentSignature,
    /// PART 5 §5.1 — the status code moves against the baseline by more than tolerance.
    StatusDelta,
    /// PART 5 §5.1 — the body length moves against the baseline by more than tolerance.
    LengthDelta,
    /// PART 5 §5.1 — a header appears, vanishes or moves against the baseline.
    HeaderDelta,
    /// PART 5 §5.1 — the wall time moves against the baseline beyond 5× its MAD (§5.4).
    TimingDelta,
    /// PART 5 §5.1 — a boolean pair: true and false answers that must not both hold.
    BooleanPair,
    /// PART 5 §5.1 — an out-of-band sink saw the callback: DNS, HTTP or TLS-SNI hit.
    OobCallback,
    /// PART 5 §5.1 — a state invariant the app broke: a counter, a flag, a lock.
    StateInvariant,
    /// PART 5 §5.1 — browser-side state: DOM, storage, navigation.
    BrowserState,
    /// PART 5 §5.1 — the access delta: one identity reaches what another may not.
    AccessDelta,
    /// PART 5 §5.1 — a canary the target executed and proved: code ran.
    ExecutionCanary,
    /// PART 5 §5.1 — the error signature: the target's own error format, on demand.
    ErrorSignature,
    /// PART 5 §5.1 — cache state: a poisoned, stale or keyed-wrong entry.
    CacheState,
    /// HARBOR POST PART 4 — the nonce-framed slice carries exactly the nonce pair the
    /// harness sent: the output is the primitive's, not a cache or a reflection.
    NonceIntegrity,
    /// HARBOR POST PART 4 — a checksum the harness asked for, computed on the host and
    /// returned verbatim: the bytes round-tripped through the primitive.
    ChecksumMatch,
    /// HARBOR POST PART 9 — a record links to the record it derives from, and the chain
    /// walks back to the activating finding without a gap.
    DerivationLink,
    /// HARBOR TOOLS PART 5 — a signature an external tool's parser found: the
    /// observation carries [`Confidence::External`](crate::harbor::tools::Confidence::External),
    /// so it supports a finding but never closes one alone (the family is capped at
    /// medium rank by design).
    ExternalSignature,
}

/// The family-level ranking of PART 5 §5.1. The probe-declared [`Strength`] still
/// governs a finding's confirmation rules; the rank is the family's prior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rank {
    /// Decisive when paired: the signal is the bug.
    Strong,
    /// Supporting, but not weak: `content_signature` and `boolean_pair` rank here.
    Medium,
    /// Always needs a second family: the delta families and the noisy ones.
    Weak,
}

impl Family {
    /// The family's rank prior (PART 5 §5.1). The four spec strong families lead; the
    /// four spec weak families are the delta deltas; the remaining families carry the
    /// documented choice below.
    pub fn rank(&self) -> Rank {
        match self {
            // Spec §5.1 strong, plus the semantic families that are decisive on their own.
            Self::ExecutionCanary | Self::OobCallback | Self::StateInvariant | Self::AccessDelta | Self::Injection | Self::AccessControl | Self::Authentication | Self::NonceIntegrity | Self::ChecksumMatch | Self::DerivationLink => Rank::Strong,
            // Spec §5.1 medium, plus the supporting semantic families.
            Self::ContentSignature | Self::BooleanPair | Self::ErrorSignature | Self::BrowserState | Self::CrossSite | Self::Configuration | Self::InformationDisclosure | Self::RequestRouting | Self::Protocol | Self::Resource | Self::Integrity | Self::Logic | Self::ExternalSignature => Rank::Medium,
            // Spec §5.1 weak (the delta families), plus the noisy and mechanical ones.
            Self::TimingDelta | Self::LengthDelta | Self::StatusDelta | Self::HeaderDelta | Self::CacheState | Self::Timing | Self::Network | Self::Diff => Rank::Weak,
        }
    }

    /// True for the delta families whose spec requires `baseline_ref` and `control_ref`
    /// and at least three samples (PART 5 §5.2).
    pub fn is_delta(&self) -> bool {
        matches!(self, Self::StatusDelta | Self::LengthDelta | Self::HeaderDelta | Self::TimingDelta)
    }
}

/// How much a single oracle family's hit is worth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    /// Decisive on its own when paired: the signal is the bug.
    Strong,
    /// Supporting, but not weak (§5.1 medium).
    Medium,
    /// Supporting only: never counts as the strong second family alone.
    Weak,
}

/// The verdict of one oracle evaluation (PART 5 §5.3). `Inconclusive` is first class:
/// it is recorded, reported and re-queued — never rounded to [`Verdict::Quiet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// The oracle fired.
    Fired,
    /// The oracle had enough samples and stayed quiet.
    Quiet,
    /// The oracle lacked samples or the baseline variance was too high to decide.
    Inconclusive,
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

fn default_samples() -> u32 {
    5
}

/// One oracle: family, strength, and the signal that decides a hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OracleSpec {
    /// The family this oracle belongs to.
    pub family: Family,
    /// Strong, medium or weak; checked when findings are assembled.
    pub strength: Strength,
    /// What decides a hit.
    pub signal: Signal,
    /// Human-readable description for the report.
    pub description: String,
    /// The human-readable expectation, for the report (PART 5 §5.2).
    #[serde(default)]
    pub expect: String,
    /// How many samples the oracle collects; delta families need at least three (§5.2).
    #[serde(default = "default_samples")]
    pub samples: u32,
    /// The baseline the delta families compare against (PART 5 §5.2).
    #[serde(default)]
    pub baseline_ref: Option<String>,
    /// The control the delta families compare against (PART 5 §5.2).
    #[serde(default)]
    pub control_ref: Option<String>,
    /// The relative tolerance of a delta family, a fraction of the baseline median.
    #[serde(default)]
    pub tolerance: Option<f64>,
    /// The significance floor of a timing oracle, a fraction of the baseline median.
    #[serde(default)]
    pub significance: Option<f64>,
}

impl OracleSpec {
    /// Builds a spec from its parts. The PART 5 fields default: five samples, no refs,
    /// no tolerance.
    pub fn new(
        family: Family,
        strength: Strength,
        signal: Signal,
        description: impl Into<String>,
    ) -> Self {
        Self { family, strength, signal, description: description.into(), expect: String::new(), samples: default_samples(), baseline_ref: None, control_ref: None, tolerance: None, significance: None }
    }

    /// Sets the human-readable expectation.
    pub fn with_expect(mut self, expect: impl Into<String>) -> Self {
        self.expect = expect.into();
        self
    }

    /// Sets the sample count (PART 5 §5.2).
    pub fn with_samples(mut self, samples: u32) -> Self {
        self.samples = samples;
        self
    }

    /// Sets the baseline and control refs of a delta family (PART 5 §5.2).
    pub fn with_refs(mut self, baseline_ref: impl Into<String>, control_ref: impl Into<String>) -> Self {
        self.baseline_ref = Some(baseline_ref.into());
        self.control_ref = Some(control_ref.into());
        self
    }

    /// Sets the relative tolerance (PART 5 §5.2).
    pub fn with_tolerance(mut self, tolerance: f64) -> Self {
        self.tolerance = Some(tolerance);
        self
    }

    /// Sets the significance floor (PART 5 §5.4).
    pub fn with_significance(mut self, significance: f64) -> Self {
        self.significance = Some(significance);
        self
    }

    /// Validates the spec at enqueue (PART 5 §5.2): a delta family refuses absent
    /// `baseline_ref`/`control_ref` or fewer than three samples. This runs before the
    /// job is queued, never during evaluation.
    pub fn validate(&self) -> Result<()> {
        if !self.family.is_delta() {
            return Ok(());
        }
        let name = if self.description.is_empty() { format!("{:?}", self.family) } else { self.description.clone() };
        if self.baseline_ref.as_deref().unwrap_or("").is_empty() {
            return Err(Error::oracle(format!("{name}: delta family {:?} needs a baseline_ref", self.family)));
        }
        if self.control_ref.as_deref().unwrap_or("").is_empty() {
            return Err(Error::oracle(format!("{name}: delta family {:?} needs a control_ref", self.family)));
        }
        if self.samples < 3 {
            return Err(Error::oracle(format!("{name}: delta family {:?} needs at least three samples, got {}", self.family, self.samples)));
        }
        Ok(())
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

/// The median of a series: the middle value, or the mean of the two middle values.
pub fn median(series: &[f64]) -> f64 {
    if series.is_empty() {
        return 0.0;
    }
    let mut sorted = series.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 { sorted[mid] } else { (sorted[mid - 1] + sorted[mid]) / 2.0 }
}

/// The median absolute deviation of a series about its median.
pub fn mad(series: &[f64]) -> f64 {
    if series.is_empty() {
        return 0.0;
    }
    let m = median(series);
    let deviations: Vec<f64> = series.iter().map(|x| (x - m).abs()).collect();
    median(&deviations)
}

/// The coefficient of variation: the standard deviation over the mean. Used by the
/// baseline-variance gate of PART 5 §5.3.
pub fn coefficient_of_variation(series: &[f64]) -> f64 {
    if series.len() < 2 {
        return 0.0;
    }
    let mean = series.iter().sum::<f64>() / series.len() as f64;
    if mean.abs() < f64::EPSILON {
        return 0.0;
    }
    let variance = series.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (series.len() - 1) as f64;
    variance.sqrt() / mean.abs()
}

/// True when the baseline variance exceeds the threshold and the oracle must re-queue
/// with a larger sample (PART 5 §5.3): three attempts, then `Inconclusive`.
pub fn needs_resample(series: &[f64], threshold: f64) -> bool {
    coefficient_of_variation(series) > threshold
}

/// The timing verdict of PART 5 §5.4: median of five, the delta must exceed 5× the
/// baseline MAD (floored at 1 ms and at `significance` × the baseline median), and the
/// full series is always stored by the caller. Fewer than five samples on either side
/// is `Inconclusive`, never `Quiet`.
pub fn timing_verdict(series: &[u64], baseline: &[u64], significance: Option<f64>) -> Verdict {
    if series.len() < 5 || baseline.len() < 5 {
        return Verdict::Inconclusive;
    }
    let s: Vec<f64> = series.iter().map(|&x| x as f64).collect();
    let b: Vec<f64> = baseline.iter().map(|&x| x as f64).collect();
    let delta = (median(&s) - median(&b)).abs();
    let threshold = (5.0 * mad(&b)).max(significance.map(|s| s * median(&b)).unwrap_or(0.0)).max(1.0);
    if delta > threshold { Verdict::Fired } else { Verdict::Quiet }
}

/// The delta verdict of PART 5 §5.2–5.3: the response against the recorded baselines.
/// Fewer than three baselines is `Inconclusive`. The tolerance is a fraction of the
/// baseline median (length families) and is ignored where it has no meaning (status,
/// header families).
pub fn delta_verdict(spec: &OracleSpec, ev: &Evidence, baselines: &[Evidence]) -> Verdict {
    if baselines.len() < 3 {
        return Verdict::Inconclusive;
    }
    match spec.family {
        Family::StatusDelta => {
            if baselines.iter().all(|b| b.status != ev.status) { Verdict::Fired } else { Verdict::Quiet }
        }
        Family::LengthDelta => {
            let lengths: Vec<f64> = baselines.iter().map(|b| b.body.len() as f64).collect();
            let base = median(&lengths);
            let tolerance = spec.tolerance.unwrap_or(0.05) * base;
            let delta = (ev.body.len() as f64 - base).abs();
            if delta > tolerance.max(1.0) { Verdict::Fired } else { Verdict::Quiet }
        }
        Family::HeaderDelta => {
            let names: Vec<String> = ev.headers.iter().map(|(h, _)| h.to_lowercase()).collect();
            let differs = baselines.iter().all(|b| {
                let bnames: Vec<String> = b.headers.iter().map(|(h, _)| h.to_lowercase()).collect();
                bnames != names
            });
            if differs { Verdict::Fired } else { Verdict::Quiet }
        }
        Family::TimingDelta => timing_verdict(&[ev.wall_ms], &baselines.iter().map(|b| b.wall_ms).collect::<Vec<_>>(), spec.significance),
        _ => Verdict::Inconclusive,
    }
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

    #[test]
    fn ranks_follow_the_spec() {
        // §5.1 strong.
        for f in [Family::ExecutionCanary, Family::OobCallback, Family::StateInvariant, Family::AccessDelta] {
            assert_eq!(f.rank(), Rank::Strong, "{f:?}");
        }
        // §5.1 medium.
        for f in [Family::ContentSignature, Family::BooleanPair] {
            assert_eq!(f.rank(), Rank::Medium, "{f:?}");
        }
        // §5.1 weak: the delta families always need a second family.
        for f in [Family::TimingDelta, Family::LengthDelta, Family::StatusDelta, Family::HeaderDelta] {
            assert_eq!(f.rank(), Rank::Weak, "{f:?}");
            assert!(f.is_delta(), "{f:?}");
        }
    }

    #[test]
    fn delta_specs_validate_at_enqueue() {
        // A delta family without refs is refused.
        let spec = OracleSpec::new(Family::StatusDelta, Strength::Weak, Signal::Absent, "status");
        assert!(spec.validate().is_err());
        // With refs but too few samples: refused.
        let spec = spec.clone().with_refs("b", "c").with_samples(2);
        assert!(spec.validate().is_err());
        // Complete: accepted.
        let spec = spec.with_samples(5);
        assert!(spec.validate().is_ok());
        // A non-delta family needs nothing.
        let plain = OracleSpec::new(Family::Injection, Strength::Strong, Signal::BodyContains { needle: "n".into() }, "n");
        assert!(plain.validate().is_ok());
    }

    #[test]
    fn median_mad_and_resample() {
        assert_eq!(median(&[1.0, 3.0, 2.0]), 2.0);
        assert_eq!(median(&[1.0, 2.0, 3.0, 4.0]), 2.5);
        // MAD about the median of [1,2,3,4,5] is 1.
        assert_eq!(mad(&[1.0, 2.0, 3.0, 4.0, 5.0]), 1.0);
        // A tight series does not resample; a wild one does.
        assert!(!needs_resample(&[10.0, 10.5, 10.2, 9.8], 0.1));
        assert!(needs_resample(&[1.0, 50.0, 2.0, 60.0], 0.1));
    }

    #[test]
    fn timing_verdict_needs_five_and_beats_five_mad() {
        let baseline = [10, 10, 11, 10, 10];
        // Below five samples: inconclusive, never quiet.
        assert_eq!(timing_verdict(&[50], &baseline, None), Verdict::Inconclusive);
        assert_eq!(timing_verdict(&[10; 5], &[10], None), Verdict::Inconclusive);
        // Median 11 against a median-10 baseline with MAD 0: the 1 ms floor decides.
        assert_eq!(timing_verdict(&[11; 5], &baseline, None), Verdict::Quiet);
        // A delta above 5×MAD fires: median 40 against median 10, MAD 0.5.
        let b2 = [10, 10, 10, 11, 10];
        assert_eq!(timing_verdict(&[40, 40, 41, 40, 40], &b2, None), Verdict::Fired);
        // The significance floor can hold a modest delta back: delta 8 against a
        // 0.9×median floor of 9 stays quiet, while the same delta fires without one.
        assert_eq!(timing_verdict(&[18, 18, 18, 18, 18], &b2, Some(0.9)), Verdict::Quiet);
        assert_eq!(timing_verdict(&[18, 18, 18, 18, 18], &b2, None), Verdict::Fired);
    }

    #[test]
    fn delta_verdicts_against_baselines() {
        let b = |body: &str| ev(200, body);
        let baselines = vec![b("aaa"), b("aaa"), b("aaa")];
        // Too few baselines: inconclusive.
        let spec = OracleSpec::new(Family::LengthDelta, Strength::Weak, Signal::Absent, "len").with_refs("b", "c");
        assert_eq!(delta_verdict(&spec, &ev(200, "xxxxxx"), &baselines[..1]), Verdict::Inconclusive);
        // A body clearly longer than the baseline fires.
        assert_eq!(delta_verdict(&spec, &ev(200, "xxxxxxxxxx"), &baselines), Verdict::Fired);
        // A body of the same shape stays quiet.
        assert_eq!(delta_verdict(&spec, &ev(200, "bbb"), &baselines), Verdict::Quiet);
        // Status delta.
        let sspec = OracleSpec::new(Family::StatusDelta, Strength::Weak, Signal::Absent, "status").with_refs("b", "c");
        assert_eq!(delta_verdict(&sspec, &ev(500, "err"), &baselines), Verdict::Fired);
        assert_eq!(delta_verdict(&sspec, &ev(200, "ok"), &baselines), Verdict::Quiet);
    }
}