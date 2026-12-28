//! Bug-bounty adapters (PART 7 §7.4): the JSON shapes of HackerOne, Bugcrowd, Intigriti
//! and YesWeHack, plus a generic shape. Rendering is pure; upload is opt-in — the
//! caller decides, and [`validate_before_upload`] refuses anything the ladder has not
//! earned (the finding must validate and sit at or above the confirm rung).

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::finding::Finding;
use crate::ladder::Severity;

/// The platforms the adapters render for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// HackerOne.
    HackerOne,
    /// Bugcrowd.
    Bugcrowd,
    /// Intigriti.
    Intigriti,
    /// YesWeHack.
    YesWeHack,
    /// The generic shape: title, description, severity.
    Generic,
}

impl Platform {
    /// The platform's slug.
    pub fn slug(&self) -> &'static str {
        match self {
            Self::HackerOne => "hackerone",
            Self::Bugcrowd => "bugcrowd",
            Self::Intigriti => "intigriti",
            Self::YesWeHack => "yeswehack",
            Self::Generic => "generic",
        }
    }
}

/// Renders the finding for `platform` (PART 7 §7.4). Each platform names its fields
/// differently; the severity maps onto its band vocabulary.
pub fn render(platform: Platform, title: &str, description: &str, severity: Severity) -> Value {
    let sev = match severity {
        Severity::Low => "low",
        Severity::Medium => "medium",
        Severity::High => "high",
        Severity::Critical => "critical",
    };
    match platform {
        // HackerOne: title + vulnerability_information + severity.
        Platform::HackerOne => json!({ "title": title, "vulnerability_information": description, "severity": sev }),
        // Bugcrowd: title + description + scoring band.
        Platform::Bugcrowd => json!({ "title": title, "description": description, "scoring": { "band": sev } }),
        // Intigriti: name + description + severity.
        Platform::Intigriti => json!({ "name": title, "description": description, "severity": sev }),
        // YesWeHack: name + description + severity.
        Platform::YesWeHack => json!({ "name": title, "description": description, "severity": sev }),
        // Generic.
        Platform::Generic => json!({ "title": title, "description": description, "severity": sev }),
    }
}

/// Validates before upload (PART 7 §7.4): the finding must pass its own confirmation
/// rules and sit at or above the confirm rung — an unearned claim never leaves.
pub fn validate_before_upload(finding: &Finding) -> Result<()> {
    finding.validate()?;
    if !finding.rung.reportable() {
        return Err(Error::oracle(format!("finding {} sits at the {:?} rung; confirm and above upload", finding.id, finding.rung)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finding::{Confirmation, Hash};
    use crate::ladder::Rung;
    use crate::oracle::{Family, Strength};

    fn finding(rung: Rung) -> Finding {
        Finding {
            id: "f1".into(),
            category: "sqli".into(),
            asset_fingerprint: "fp".into(),
            confirmations: vec![
                Confirmation { family: Family::Injection, strength: Strength::Strong, probe: "p".into(), evidence: vec![Hash::new("a".repeat(64)).unwrap()] },
                Confirmation { family: Family::InformationDisclosure, strength: Strength::Weak, probe: "p".into(), evidence: vec![Hash::new("b".repeat(64)).unwrap()] },
            ],
            baseline: vec![],
            control: vec![],
            rung,
            composed_of: vec![],
            notes: vec![],
            primitive: None,
            derived_from: vec![],
        }
    }

    #[test]
    fn platforms_carry_their_field_names() {
        let h1 = render(Platform::HackerOne, "t", "d", Severity::High);
        assert_eq!(h1["title"], "t");
        assert_eq!(h1["vulnerability_information"], "d");
        assert_eq!(h1["severity"], "high");

        let bc = render(Platform::Bugcrowd, "t", "d", Severity::Critical);
        assert_eq!(bc["scoring"]["band"], "critical");

        let ig = render(Platform::Intigriti, "t", "d", Severity::Medium);
        assert_eq!(ig["name"], "t");

        let ywh = render(Platform::YesWeHack, "t", "d", Severity::Low);
        assert_eq!(ywh["name"], "t");
        assert_eq!(ywh["severity"], "low");

        let gen = render(Platform::Generic, "t", "d", Severity::Medium);
        assert_eq!(gen["description"], "d");
    }

    #[test]
    fn upload_waits_for_the_ladder() {
        // A probe-rung finding: not reportable, refused.
        assert!(validate_before_upload(&finding(Rung::Probe)).is_err());
        // Confirm and above: accepted.
        assert!(validate_before_upload(&finding(Rung::Confirm)).is_ok());
        assert!(validate_before_upload(&finding(Rung::Exploit)).is_ok());
    }
}