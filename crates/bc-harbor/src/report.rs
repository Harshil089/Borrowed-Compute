//! The report: the run's findings assembled into a machine-readable JSON document and a
//! human-readable Markdown summary. Both are written next to the evidence root, so a run
//! leaves exactly one report beside its CAS and cassettes.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

use crate::error::Result;
use crate::finding::Finding;

/// One finding's report row.
#[derive(Debug, Clone, Serialize)]
pub struct FindingRow {
    /// The finding id.
    pub id: String,
    /// The category slug.
    pub category: String,
    /// The asset fingerprint.
    pub asset_fingerprint: String,
    /// The distinct families that confirmed, sorted.
    pub families: Vec<String>,
    /// How many confirmations are strong.
    pub strong: usize,
    /// Every evidence hash the finding cites.
    pub evidence: Vec<String>,
}

/// The assembled report.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    /// The scope file the run activated from.
    pub scope: String,
    /// One row per finding, in ledger order.
    pub findings: Vec<FindingRow>,
    /// Category slug to finding count.
    pub counts: BTreeMap<String, usize>,
}

impl Report {
    /// Builds the report from the scope path and the verified findings.
    pub fn build(scope: &Path, findings: &[Finding]) -> Self {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let rows = findings
            .iter()
            .map(|f| {
                *counts.entry(f.category.clone()).or_insert(0) += 1;
                let families = f.families();
                let family_names: Vec<String> = families
                    .iter()
                    .map(|fam| serde_variant_name(fam))
                    .collect();
                let evidence: Vec<String> = f
                    .confirmations
                    .iter()
                    .flat_map(|c| c.evidence.iter().map(|h| h.as_str().to_string()))
                    .chain(f.baseline.iter().map(|h| h.as_str().to_string()))
                    .chain(f.control.iter().map(|h| h.as_str().to_string()))
                    .collect();
                FindingRow {
                    id: f.id.clone(),
                    category: f.category.clone(),
                    asset_fingerprint: f.asset_fingerprint.clone(),
                    families: family_names,
                    strong: f.confirmations.iter().filter(|c| c.strength == crate::oracle::Strength::Strong).count(),
                    evidence,
                }
            })
            .collect();
        Self { scope: scope.display().to_string(), findings: rows, counts }
    }

    /// The JSON document.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self).map_err(|e| crate::error::Error::data("report", e.to_string()))
    }

    /// The Markdown summary: one table row per finding, plus per-category counts.
    pub fn to_markdown(&self) -> String {
        let mut out = String::from("# Harbor report\n\n");
        out.push_str(&format!("Scope: `{}`\n\n", self.scope));
        out.push_str("| Finding | Category | Families | Strong | Evidence |\n");
        out.push_str("|---|---|---|---|---|\n");
        for row in &self.findings {
            out.push_str(&format!(
                "| `{}` | {} | {} | {} | {} |\n",
                &row.id[..8.min(row.id.len())],
                row.category,
                row.families.join(", "),
                row.strong,
                row.evidence.len()
            ));
        }
        out.push_str("\n## Counts\n\n");
        for (category, count) in &self.counts {
            out.push_str(&format!("- {category}: {count}\n"));
        }
        out
    }

    /// Writes `report.json` and `report.md` under `root`.
    pub fn write(&self, root: &Path) -> Result<()> {
        std::fs::write(root.join("report.json"), self.to_json()?)?;
        std::fs::write(root.join("report.md"), self.to_markdown())?;
        Ok(())
    }
}

/// The snake_case name of an oracle family, for the report.
fn serde_variant_name(family: &crate::oracle::Family) -> String {
    use crate::oracle::Family;
    match family {
        Family::Injection => "injection",
        Family::CrossSite => "cross_site",
        Family::AccessControl => "access_control",
        Family::Authentication => "authentication",
        Family::Configuration => "configuration",
        Family::InformationDisclosure => "information_disclosure",
        Family::RequestRouting => "request_routing",
        Family::Protocol => "protocol",
        Family::Timing => "timing",
        Family::Resource => "resource",
        Family::Integrity => "integrity",
        Family::Network => "network",
        Family::Logic => "logic",
        Family::Diff => "diff",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finding::{Confirmation, Hash};
    use crate::oracle::{Family, Strength};

    fn finding(category: &str) -> Finding {
        Finding {
            id: ulid::Ulid::new().to_string(),
            category: category.into(),
            asset_fingerprint: "fp".into(),
            confirmations: vec![
                Confirmation { family: Family::Injection, strength: Strength::Strong, probe: "p".into(), evidence: vec![Hash::new("a".repeat(64)).unwrap()] },
                Confirmation { family: Family::InformationDisclosure, strength: Strength::Weak, probe: "p".into(), evidence: vec![Hash::new("b".repeat(64)).unwrap()] },
            ],
            baseline: vec![],
            control: vec![],
        }
    }

    #[test]
    fn report_counts_and_renders() {
        let findings = vec![finding("sqli"), finding("sqli"), finding("idor")];
        let report = Report::build(std::path::Path::new("scope.toml"), &findings);
        assert_eq!(report.counts.get("sqli"), Some(&2));
        assert_eq!(report.counts.get("idor"), Some(&1));
        let md = report.to_markdown();
        assert!(md.contains("sqli"));
        assert!(md.contains("injection"));
        let json = report.to_json().unwrap();
        assert!(json.contains("information_disclosure"));
    }

    #[test]
    fn write_lands_both_documents() {
        let dir = tempfile::tempdir().unwrap();
        let report = Report::build(std::path::Path::new("s.toml"), &[finding("sqli")]);
        report.write(dir.path()).unwrap();
        assert!(dir.path().join("report.json").exists());
        assert!(dir.path().join("report.md").exists());
    }
}