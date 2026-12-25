//! The confirmation ladder (PART 5 §5.5): `probe` → `confirm` → `exploit` → `bound`.
//!
//! A run reports from `confirm` upward; severity is capped at `medium` below `exploit`
//! and at `low` below `confirm`, and `bound` sets the ceiling. The rung travels on the
//! [`Finding`](crate::finding::Finding), so a report can never present an unbounded
//! claim as confirmed.

use serde::{Deserialize, Serialize};

/// One rung of the ladder (PART 5 §5.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rung {
    /// A probe fired; not reportable on its own.
    Probe,
    /// Confirmed against the control run: reportable.
    Confirm,
    /// An exploit artifact exists: the smallest true impact was emitted.
    Exploit,
    /// The ceiling was bounded: the maximum reach was measured and recorded.
    Bound,
}

impl Default for Rung {
    /// A finding built from a run is confirmed, never below.
    fn default() -> Self {
        Self::Confirm
    }
}

impl Rung {
    /// True when the rung is reportable (PART 5 §5.5): `confirm` and above.
    pub fn reportable(&self) -> bool {
        *self >= Rung::Confirm
    }

    /// The snake_case name of the rung, for storage and the report.
    pub fn as_str(&self) -> &'static str {
        match self {
            Rung::Probe => "probe",
            Rung::Confirm => "confirm",
            Rung::Exploit => "exploit",
            Rung::Bound => "bound",
        }
    }
}

impl std::str::FromStr for Rung {
    type Err = String;

    /// Parses the snake_case name back into a rung.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        serde_json::from_str(&format!("\"{s}\"")).map_err(|e| e.to_string())
    }
}

/// The severity band of a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Informational to low.
    Low,
    /// The band a confirmed-but-unexploited finding caps at.
    Medium,
    /// The band an exploited finding caps at.
    High,
    /// The band a bounded finding reaches.
    Critical,
}

/// The severity ceiling of a rung (PART 5 §5.5): below `confirm` the cap is `low`,
/// below `exploit` it is `medium`, `exploit` lifts it to `high`, and `bound` sets the
/// ceiling at `critical`.
pub fn severity_cap(rung: Rung) -> Severity {
    match rung {
        Rung::Probe => Severity::Low,
        Rung::Confirm => Severity::Medium,
        Rung::Exploit => Severity::High,
        Rung::Bound => Severity::Critical,
    }
}

/// Caps a severity by the rung's ceiling: the reported severity never exceeds what the
/// ladder has earned.
pub fn cap(severity: Severity, rung: Rung) -> Severity {
    severity.min(severity_cap(rung))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reportable_from_confirm_up() {
        assert!(!Rung::Probe.reportable());
        assert!(Rung::Confirm.reportable());
        assert!(Rung::Exploit.reportable());
        assert!(Rung::Bound.reportable());
    }

    #[test]
    fn severity_caps_follow_the_ladder() {
        assert_eq!(severity_cap(Rung::Probe), Severity::Low);
        assert_eq!(severity_cap(Rung::Confirm), Severity::Medium);
        assert_eq!(severity_cap(Rung::Exploit), Severity::High);
        assert_eq!(severity_cap(Rung::Bound), Severity::Critical);
        // A high claim below exploit caps at medium; a critical claim below confirm
        // caps at low; bound lifts the ceiling.
        assert_eq!(cap(Severity::High, Rung::Confirm), Severity::Medium);
        assert_eq!(cap(Severity::Critical, Rung::Probe), Severity::Low);
        assert_eq!(cap(Severity::Critical, Rung::Bound), Severity::Critical);
        assert_eq!(cap(Severity::High, Rung::Exploit), Severity::High);
    }
}