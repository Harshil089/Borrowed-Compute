//! CVSS 4.0 vector and its approximate score (PART 7 §7.1).
//!
//! The vector carries the eleven CVSS 4.0 metrics; the score is the macro-vector
//! approximation the report uses — an ease-point sum over the metrics, documented per
//! metric below, capped at 10. The severity bands follow the report's gate: `≥ 9`
//! Critical, `≥ 7` High, `≥ 4` Medium, else Low.

use serde::{Deserialize, Serialize};

use crate::ladder::Severity;

/// Attack vector (AV).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttackVector {
    /// Network.
    Network,
    /// Adjacent network.
    Adjacent,
    /// Local access.
    Local,
    /// Physical contact.
    Physical,
}

/// Attack complexity (AC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttackComplexity {
    /// Low complexity.
    Low,
    /// High complexity.
    High,
}

/// Privileges required (PR).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivilegesRequired {
    /// None.
    None,
    /// Low.
    Low,
    /// High.
    High,
}

/// User interaction (UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserInteraction {
    /// None.
    None,
    /// Passive.
    Passive,
    /// Active.
    Active,
}

/// An impact metric: confidentiality, integrity or availability, on either side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Impact {
    /// High impact.
    High,
    /// Low impact.
    Low,
    /// None.
    None,
}

/// The CVSS 4.0 vector (PART 7 §7.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cvss4 {
    /// AV.
    pub av: AttackVector,
    /// AC.
    pub ac: AttackComplexity,
    /// PR.
    pub pr: PrivilegesRequired,
    /// UI.
    pub ui: UserInteraction,
    /// VC — confidentiality impact on the vulnerable system.
    pub vc: Impact,
    /// VI — integrity impact on the vulnerable system.
    pub vi: Impact,
    /// VA — availability impact on the vulnerable system.
    pub va: Impact,
    /// SC — confidentiality impact on the subsequent system.
    pub sc: Impact,
    /// SI — integrity impact on the subsequent system.
    pub si: Impact,
    /// SA — availability impact on the subsequent system.
    pub sa: Impact,
}

impl Cvss4 {
    /// The vector string, in CVSS 4.0 order: `CVSS:4.0/AV:N/AC:L/...`.
    pub fn vector(&self) -> String {
        let av = match self.av { AttackVector::Network => "N", AttackVector::Adjacent => "A", AttackVector::Local => "L", AttackVector::Physical => "P" };
        let ac = if self.ac == AttackComplexity::Low { "L" } else { "H" };
        let pr = match self.pr { PrivilegesRequired::None => "N", PrivilegesRequired::Low => "L", PrivilegesRequired::High => "H" };
        let ui = match self.ui { UserInteraction::None => "N", UserInteraction::Passive => "P", UserInteraction::Active => "A" };
        let imp = |i: Impact| if i == Impact::High { "H" } else if i == Impact::Low { "L" } else { "N" };
        format!("CVSS:4.0/AV:{av}/AC:{ac}/PR:{pr}/UI:{ui}/VC:{}/VI:{}/VA:{}/SC:{}/SI:{}/SA:{}", imp(self.vc), imp(self.vi), imp(self.va), imp(self.sc), imp(self.si), imp(self.sa))
    }

    /// The approximate score (PART 7 §7.1): an ease-point sum. Exploitability ease:
    /// AV N 2.5 / A 1.8 / L 1.0 / P 0.5; AC L 0.8 / H 0.3; PR N 0.8 / L 0.5 / H 0.2;
    /// UI N 0.8 / P 0.6 / A 0.3. Each of the six impact metrics adds H 0.8 / L 0.4 /
    /// N 0.05. The sum is capped at 10 and rounded to one decimal.
    pub fn score(&self) -> f64 {
        let mut ease: f64 = match self.av {
            AttackVector::Network => 2.5,
            AttackVector::Adjacent => 1.8,
            AttackVector::Local => 1.0,
            AttackVector::Physical => 0.5,
        };
        ease += if self.ac == AttackComplexity::Low { 0.8 } else { 0.3 };
        ease += match self.pr {
            PrivilegesRequired::None => 0.8,
            PrivilegesRequired::Low => 0.5,
            PrivilegesRequired::High => 0.2,
        };
        ease += match self.ui {
            UserInteraction::None => 0.8,
            UserInteraction::Passive => 0.6,
            UserInteraction::Active => 0.3,
        };
        let impact = |i: Impact| if i == Impact::High { 0.8 } else if i == Impact::Low { 0.4 } else { 0.05 };
        ease += impact(self.vc) + impact(self.vi) + impact(self.va) + impact(self.sc) + impact(self.si) + impact(self.sa);
        let score = ease.min(10.0);
        (score * 10.0).round() / 10.0
    }

    /// The severity band from the score (PART 7 §7.1): `≥ 9` Critical, `≥ 7` High,
    /// `≥ 4` Medium, else Low.
    pub fn severity(&self) -> Severity {
        let score = self.score();
        if score >= 9.0 {
            Severity::Critical
        } else if score >= 7.0 {
            Severity::High
        } else if score >= 4.0 {
            Severity::Medium
        } else {
            Severity::Low
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The worst case: network, low complexity, no privileges, no interaction, every
    /// impact high — 9.7, Critical.
    fn worst() -> Cvss4 {
        Cvss4 { av: AttackVector::Network, ac: AttackComplexity::Low, pr: PrivilegesRequired::None, ui: UserInteraction::None, vc: Impact::High, vi: Impact::High, va: Impact::High, sc: Impact::High, si: Impact::High, sa: Impact::High }
    }

    #[test]
    fn worst_case_is_critical() {
        let v = worst();
        assert_eq!(v.score(), 9.7);
        assert_eq!(v.severity(), Severity::Critical);
        assert_eq!(v.vector(), "CVSS:4.0/AV:N/AC:L/PR:N/UI:N/VC:H/VI:H/VA:H/SC:H/SI:H/SA:H");
    }

    #[test]
    fn modest_case_is_medium() {
        let v = Cvss4 { av: AttackVector::Network, ac: AttackComplexity::High, pr: PrivilegesRequired::Low, ui: UserInteraction::Passive, vc: Impact::Low, vi: Impact::None, va: Impact::None, sc: Impact::None, si: Impact::Low, sa: Impact::None };
        // 2.5 + 0.3 + 0.5 + 0.6 + 0.4 + 0.05 + 0.05 + 0.05 + 0.4 + 0.05 = 4.85 → 4.9.
        assert_eq!(v.score(), 4.9);
        assert_eq!(v.severity(), Severity::Medium);
    }

    #[test]
    fn quiet_case_is_low() {
        let v = Cvss4 { av: AttackVector::Physical, ac: AttackComplexity::High, pr: PrivilegesRequired::High, ui: UserInteraction::Active, vc: Impact::None, vi: Impact::None, va: Impact::None, sc: Impact::None, si: Impact::None, sa: Impact::None };
        // 0.5 + 0.3 + 0.2 + 0.3 + 6×0.05 = 1.6.
        assert_eq!(v.score(), 1.6);
        assert_eq!(v.severity(), Severity::Low);
    }
}