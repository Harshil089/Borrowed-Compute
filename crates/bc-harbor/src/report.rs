//! The report: the run's findings assembled into a machine-readable JSON document and a
//! human-readable Markdown summary. Both are written next to the evidence root, so a run
//! leaves exactly one report beside its CAS and cassettes.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

use crate::cvss::Cvss4;
use crate::error::{Error, Result};
use crate::finding::Finding;
use crate::ladder::{Rung, Severity};

/// One finding's full report detail (PART 7 §7.6): everything the report expands
/// beyond the summary row — the write-up a human or an adapter needs.
#[derive(Debug, Clone, Serialize)]
pub struct FindingDetail {
    /// The finding id this detail belongs to.
    pub finding_id: String,
    /// The title.
    pub title: String,
    /// The severity band.
    pub severity: Severity,
    /// The CVSS 4.0 vector and its score.
    pub cvss: Cvss4,
    /// The CWE id.
    pub cwe: String,
    /// The endpoint template, e.g. `/api/items/<id>`.
    pub template: String,
    /// The precondition the attacker needs.
    pub precondition: String,
    /// The numbered reproduction steps.
    pub steps: Vec<String>,
    /// What the probe expected.
    pub expected: String,
    /// What the probe observed.
    pub observed: String,
    /// The impact statement.
    pub impact: String,
    /// The remediation statement.
    pub remediation: String,
    /// The raw reproduction commands (curl, h2 frames, browser …).
    pub reproduction: Vec<String>,
    /// The artifact hashes the detail cites.
    pub artifacts: Vec<String>,
    /// When the finding was first seen.
    pub first_seen: String,
    /// When the finding was last seen.
    pub last_seen: String,
    /// The run id that produced the finding.
    pub run_id: String,
}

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

/// The tool-coverage summary the report renders (HARBOR TOOLS PART 6): which tools
/// were present, which were absent and why, and whether coverage degraded. Absent
/// tools are a dedicated section, never a silent gap (§0.5.4).
#[derive(Debug, Clone, Serialize, Default)]
pub struct ToolSummary {
    /// The present tool ids, catalog order.
    pub present: Vec<String>,
    /// Absent tools: id → typed reason, rendered via `AbsentReason`'s Display.
    pub absent: BTreeMap<String, String>,
    /// The capability slugs the present tools provide.
    pub capabilities: Vec<String>,
    /// True when at least one capability is absent: the report renders the
    /// "coverage degraded" banner.
    pub degraded: bool,
}

impl ToolSummary {
    /// Builds the summary from a registration record.
    #[cfg(feature = "harbor-tools")]
    pub fn from_registered(reg: &crate::harbor::tools::Registered) -> Self {
        use crate::harbor::tools::Cap;
        let absent = reg.absent.iter().map(|(id, reason)| (id.clone(), reason.to_string())).collect();
        let mut capabilities: Vec<String> = reg.capabilities.enabled().map(|cap| cap.slug().to_string()).collect();
        capabilities.sort();
        let degraded = !Cap::ALL.iter().all(|cap| reg.capabilities.has(*cap));
        Self { present: reg.tools.clone(), absent, capabilities, degraded }
    }

    /// Renders the section body: the banner when degraded, the absent list, the
    /// capability line.
    fn to_markdown(&self) -> String {
        let mut out = String::new();
        if self.degraded {
            out.push_str("> **Coverage degraded** — some tools are absent; findings from the affected capabilities are partial by construction.\n\n");
        }
        out.push_str(&format!("Tools present: {}\n\n", if self.present.is_empty() { "none".to_string() } else { self.present.join(", ") }));
        if !self.capabilities.is_empty() {
            out.push_str(&format!("Capabilities: {}\n\n", self.capabilities.join(", ")));
        }
        if !self.absent.is_empty() {
            out.push_str("Absent:\n");
            for (id, reason) in &self.absent {
                out.push_str(&format!("- `{id}`: {reason}\n"));
            }
            out.push('\n');
        }
        out
    }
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
    /// The full details, when the report was built with `build_full`.
    #[serde(default)]
    pub details: Vec<FindingDetail>,
    /// The tool-coverage summary (HARBOR TOOLS PART 6), when registration ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<ToolSummary>,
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
        Self { scope: scope.display().to_string(), findings: rows, counts, details: Vec::new(), tools: None }
    }

    /// Attaches the tool-coverage summary (HARBOR TOOLS PART 6).
    pub fn with_tools(mut self, tools: ToolSummary) -> Self {
        self.tools = Some(tools);
        self
    }

    /// Builds the report with full details attached (PART 7 §7.6): the summary rows as
    /// `build`, plus one [`FindingDetail`] per supplied entry, rendered as expanded
    /// Markdown sections.
    pub fn build_full(scope: &Path, findings: &[Finding], details: &[FindingDetail]) -> Self {
        let mut report = Self::build(scope, findings);
        report.details = details.to_vec();
        report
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
        // The tool-coverage section (HARBOR TOOLS PART 6), when registration ran.
        if let Some(tools) = &self.tools {
            out.push_str("\n## Tools\n\n");
            out.push_str(&tools.to_markdown());
        }
        // The expanded sections (PART 7 §7.6), when details were attached.
        if !self.details.is_empty() {
            out.push_str("\n## Details\n");
            for detail in &self.details {
                let asset = self
                    .findings
                    .iter()
                    .find(|r| r.id == detail.finding_id)
                    .map(|r| r.asset_fingerprint.clone())
                    .unwrap_or_default();
                out.push_str(&format!("\n### {} (`{}`)\n\n", detail.title, &detail.finding_id[..8.min(detail.finding_id.len())]));
                out.push_str(&format!("- Severity: {} (CVSS:4.0 `{}` = {})\n", sev_name(detail.severity), detail.cvss.vector(), detail.cvss.score()));
                out.push_str(&format!("- CWE: {}\n", detail.cwe));
                out.push_str(&format!("- Asset: `{}`\n", asset));
                out.push_str(&format!("- Endpoint template: `{}`\n", detail.template));
                out.push_str(&format!("- Precondition: {}\n", detail.precondition));
                out.push_str("\n  Steps:\n");
                for (i, step) in detail.steps.iter().enumerate() {
                    out.push_str(&format!("  {}. {}\n", i + 1, step));
                }
                out.push_str(&format!("\n  Expected: {}\n", detail.expected));
                out.push_str(&format!("  Observed: {}\n", detail.observed));
                out.push_str(&format!("\n  Impact: {}\n", detail.impact));
                out.push_str(&format!("  Remediation: {}\n", detail.remediation));
                if !detail.reproduction.is_empty() {
                    out.push_str("\n  Reproduction:\n\n  ```\n");
                    for cmd in &detail.reproduction {
                        out.push_str(&format!("  {cmd}\n"));
                    }
                    out.push_str("  ```\n");
                }
                if !detail.artifacts.is_empty() {
                    out.push_str(&format!("\n  Artifacts: {}\n", detail.artifacts.join(", ")));
                }
                out.push_str(&format!("\n  First seen: {} — last seen: {}\n", detail.first_seen, detail.last_seen));
                out.push_str(&format!("  Run: `{}`\n", detail.run_id));
            }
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

/// The severity band name, for the report.
fn sev_name(severity: Severity) -> &'static str {
    match severity {
        Severity::Low => "low",
        Severity::Medium => "medium",
        Severity::High => "high",
        Severity::Critical => "critical",
    }
}

/// The severity gate (PART 7 §7.6): a band above Medium requires the finding to have
/// reached the Bound rung, and Critical additionally requires a composed chain — the
/// report never overstates what the ladder has not earned.
pub fn severity_gate(severity: Severity, finding: &Finding) -> Result<()> {
    if matches!(severity, Severity::High | Severity::Critical) && finding.rung < Rung::Bound {
        return Err(Error::data(
            "report",
            format!("{} at {} needs the bound rung, sits at {}", finding.id, sev_name(severity), finding.rung.as_str()),
        ));
    }
    if severity == Severity::Critical && !finding.has_chain() {
        return Err(Error::data("report", format!("{} at critical needs a composed chain", finding.id)));
    }
    Ok(())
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
        Family::ContentSignature => "content_signature",
        Family::StatusDelta => "status_delta",
        Family::LengthDelta => "length_delta",
        Family::HeaderDelta => "header_delta",
        Family::TimingDelta => "timing_delta",
        Family::BooleanPair => "boolean_pair",
        Family::OobCallback => "oob_callback",
        Family::StateInvariant => "state_invariant",
        Family::BrowserState => "browser_state",
        Family::AccessDelta => "access_delta",
        Family::ExecutionCanary => "execution_canary",
        Family::ErrorSignature => "error_signature",
        Family::CacheState => "cache_state",
        Family::NonceIntegrity => "nonce_integrity",
        Family::ChecksumMatch => "checksum_match",
        Family::DerivationLink => "derivation_link",
        Family::ExternalSignature => "external_signature",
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
            ..Finding::default()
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

    /// The tools section (HARBOR TOOLS PART 6): the degraded banner, the absent list
    /// with typed reasons, and the JSON shape.
    #[cfg(feature = "harbor-tools")]
    #[test]
    fn tools_summary_renders_the_degraded_banner_and_absences() {
        use crate::harbor::tools::{AbsentReason, Capabilities, Registered};
        let mut absent = std::collections::BTreeMap::new();
        absent.insert("ffuf".to_string(), AbsentReason::NotFound { binary: "ffuf".into() });
        absent.insert("httpx".to_string(), AbsentReason::NotFound { binary: "httpx".into() });
        absent.insert("nuclei".to_string(), AbsentReason::NotFound { binary: "nuclei".into() });
        let reg = Registered { capabilities: Capabilities::new(), absent, tools: vec!["seclists".into()], bwrap: false };
        let summary = ToolSummary::from_registered(&reg);
        assert!(summary.degraded);
        assert_eq!(summary.absent.len(), 3);
        let report = Report::build(std::path::Path::new("s.toml"), &[]).with_tools(summary);
        let md = report.to_markdown();
        assert!(md.contains("## Tools"));
        assert!(md.contains("Coverage degraded"));
        assert!(md.contains("`nuclei`: nuclei not found on PATH"));
        assert!(md.contains("Tools present: seclists"));
        let json = report.to_json().unwrap();
        assert!(json.contains("nuclei"));
    }

    /// Without a summary the section and the banner never appear.
    #[test]
    fn tools_section_is_absent_until_recorded() {
        let report = Report::build(std::path::Path::new("s.toml"), &[]);
        assert!(report.tools.is_none());
        let md = report.to_markdown();
        assert!(!md.contains("## Tools"));
        assert!(!md.contains("Coverage degraded"));
    }

    /// A finding at the Bound rung with a composed chain, for the gate tests.
    fn earned() -> Finding {
        Finding { rung: Rung::Bound, composed_of: vec!["open_redirect".into(), "auth_bypass".into()], ..finding("auth_bypass") }
    }

    #[test]
    fn severity_gate_follows_the_ladder() {
        // Above Medium requires the Bound rung.
        assert!(severity_gate(Severity::High, &finding("sqli")).is_err());
        // Critical additionally requires a chain.
        let bound_plain = Finding { rung: Rung::Bound, ..finding("sqli") };
        assert!(severity_gate(Severity::Critical, &bound_plain).is_err());
        // Bound plus a chain: Critical passes. Medium passes at any earned rung.
        assert!(severity_gate(Severity::Critical, &earned()).is_ok());
        assert!(severity_gate(Severity::Medium, &finding("sqli")).is_ok());
        assert!(severity_gate(Severity::Low, &finding("sqli")).is_ok());
    }

    #[test]
    fn build_full_renders_the_detail_sections() {
        use crate::cvss::{AttackComplexity, AttackVector, Impact, PrivilegesRequired, UserInteraction};

        let f = finding("sqli");
        let detail = FindingDetail {
            finding_id: f.id.clone(),
            title: "SQL injection in search".into(),
            severity: Severity::High,
            cvss: Cvss4 { av: AttackVector::Network, ac: AttackComplexity::Low, pr: PrivilegesRequired::None, ui: UserInteraction::None, vc: Impact::High, vi: Impact::Low, va: Impact::None, sc: Impact::None, si: Impact::Low, sa: Impact::None },
            cwe: "89".into(),
            template: "/api/items/<id>".into(),
            precondition: "A session cookie.".into(),
            steps: vec!["Open /api/items/1".into(), "Add a quote".into()],
            expected: "200 with the item".into(),
            observed: "500 with a driver error".into(),
            impact: "Read the whole database.".into(),
            remediation: "Parameterize the query.".into(),
            reproduction: vec!["curl 'https://shop.example/api/items/1'".into()],
            artifacts: vec!["a".repeat(64)],
            first_seen: "2026-06-01".into(),
            last_seen: "2026-06-02".into(),
            run_id: "run-42".into(),
        };
        let report = Report::build_full(std::path::Path::new("scope.toml"), &[f], &[detail]);
        let md = report.to_markdown();
        assert!(md.contains("## Details"));
        assert!(md.contains("SQL injection in search"));
        assert!(md.contains("CVSS:4.0/AV:N/AC:L/PR:N/UI:N/VC:H/VI:L/VA:N/SC:N/SI:L/SA:N"));
        assert!(md.contains("CWE: 89"));
        assert!(md.contains("/api/items/<id>"));
        assert!(md.contains("1. Open /api/items/1"));
        assert!(md.contains("curl 'https://shop.example/api/items/1'"));
        assert!(md.contains("run-42"));
        let json = report.to_json().unwrap();
        assert!(json.contains("finding_id"));
    }
}