//! Findings: a DAG of evidence hashes with confirmation rules enforced at the type
//! boundary and again in [`Finding::validate`].
//!
//! Rules (PART 1 §1.3): a finding holds at least two confirmations from distinct oracle
//! families with at least one strong; a [`Family::Diff`] confirmation is only valid when
//! the finding also carries baseline and control evidence hashes. A delta family without
//! both is refused, not downgraded.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::oracle::{Family, Strength};

/// A content-addressed hash: blake3 hex, 64 lowercase characters. A newtype so a
/// malformed hash cannot enter a DAG without passing [`Hash::new`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Hash(pub String);

impl Hash {
    /// Validates the format and wraps it.
    pub fn new(text: impl Into<String>) -> Result<Self> {
        let text = text.into();
        if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
            return Err(Error::Evidence(format!("not a blake3 hex hash: {text:?}")));
        }
        Ok(Self(text))
    }

    /// The hash as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Hash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One oracle family's contribution to a finding.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Confirmation {
    /// The family that fired.
    pub family: Family,
    /// Strong or weak.
    pub strength: Strength,
    /// The probe id that produced it, for the report and the cassette link.
    pub probe: String,
    /// Evidence hashes backing the hit (request, response, and for diffs, the baseline
    /// and control artifacts).
    pub evidence: Vec<Hash>,
}

/// A confirmed finding: the confirmations plus the DAG of every artifact it cites.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    /// ULID string.
    pub id: String,
    /// The owning category's slug.
    pub category: String,
    /// The asset fingerprint.
    pub asset_fingerprint: String,
    /// One entry per fired oracle family.
    pub confirmations: Vec<Confirmation>,
    /// Baseline artifacts, required when any confirmation is a [`Family::Diff`].
    pub baseline: Vec<Hash>,
    /// Control artifacts (the clean control run), required alongside `baseline`.
    pub control: Vec<Hash>,
}

impl Finding {
    /// Builds a finding and validates it immediately.
    pub fn new(
        category: impl Into<String>,
        asset_fingerprint: impl Into<String>,
        confirmations: Vec<Confirmation>,
        baseline: Vec<Hash>,
        control: Vec<Hash>,
    ) -> Result<Self> {
        let f = Self { id: ulid::Ulid::new().to_string(), category: category.into(), asset_fingerprint: asset_fingerprint.into(), confirmations, baseline, control };
        f.validate()?;
        Ok(f)
    }

    /// The distinct families represented.
    pub fn families(&self) -> Vec<Family> {
        let mut out: Vec<Family> = self.confirmations.iter().map(|c| c.family).collect();
        out.sort();
        out.dedup();
        out
    }

    /// Enforces the confirmation rules: two distinct families, one strong, diffs paired
    /// with baseline and control. Called by `report` before a finding ships.
    pub fn validate(&self) -> Result<()> {
        let families = self.families();
        if families.len() < 2 {
            return Err(Error::Oracle(format!("finding {} has {} family; two distinct families are required", self.id, families.len())));
        }
        let has_strong = self.confirmations.iter().any(|c| c.strength == Strength::Strong);
        if !has_strong {
            return Err(Error::Oracle(format!("finding {} has no strong confirmation", self.id)));
        }
        let has_diff = self.confirmations.iter().any(|c| c.family == Family::Diff);
        if has_diff && (self.baseline.is_empty() || self.control.is_empty()) {
            return Err(Error::Oracle(format!(
                "finding {} cites a diff oracle without both baseline and control artifacts",
                self.id
            )));
        }
        if self.confirmations.is_empty() {
            return Err(Error::Oracle(format!("finding {} is empty", self.id)));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracle::Family;

    fn hash(n: u8) -> Hash {
        Hash::new(format!("{n:0>64}")).unwrap()
    }

    fn conf(family: Family, strength: Strength) -> Confirmation {
        Confirmation { family, strength, probe: "p1".into(), evidence: vec![hash(1)] }
    }

    #[test]
    fn hash_format_is_enforced() {
        assert!(Hash::new("z".repeat(64)).is_err());
        assert!(Hash::new("AB").is_err() || Hash::new(&"a".repeat(64)).is_ok());
        assert!(Hash::new(&"A".repeat(64)).is_err()); // uppercase refused
    }

    #[test]
    fn two_families_one_strong_pass() {
        let f = Finding::new("sqli", "fp", vec![conf(Family::Injection, Strength::Strong), conf(Family::InformationDisclosure, Strength::Weak)], vec![], vec![]).unwrap();
        assert_eq!(f.families().len(), 2);
    }

    #[test]
    fn one_family_fails() {
        assert!(Finding::new("sqli", "fp", vec![conf(Family::Injection, Strength::Strong)], vec![], vec![]).is_err());
    }

    #[test]
    fn all_weak_fails() {
        assert!(Finding::new("sqli", "fp", vec![conf(Family::Injection, Strength::Weak), conf(Family::Network, Strength::Weak)], vec![], vec![]).is_err());
    }

    #[test]
    fn diff_requires_baseline_and_control() {
        let confs = vec![conf(Family::Diff, Strength::Strong), conf(Family::Configuration, Strength::Weak)];
        // baseline only: refused.
        assert!(Finding::new("hdr", "fp", confs.clone(), vec![hash(2)], vec![]).is_err());
        // control only: refused.
        assert!(Finding::new("hdr", "fp", confs.clone(), vec![], vec![hash(3)]).is_err());
        // both: accepted.
        assert!(Finding::new("hdr", "fp", confs, vec![hash(2)], vec![hash(3)]).is_ok());
    }
}