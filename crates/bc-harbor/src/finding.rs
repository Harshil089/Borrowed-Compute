//! Findings: a DAG of evidence hashes with confirmation rules enforced at the type
//! boundary and again in [`Finding::validate`].
//!
//! Rules (PART 1 §1.3): a finding holds at least two confirmations from distinct oracle
//! families with at least one strong; a [`Family::Diff`] confirmation is only valid when
//! the finding also carries baseline and control evidence hashes. A delta family without
//! both is refused, not downgraded.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::ladder::Rung;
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
    /// The rung the finding has reached on the ladder (PART 5 §5.5). A finding built
    /// from a run is `Confirm`; exploit synthesis lifts it to `Exploit`.
    #[serde(default = "default_rung")]
    pub rung: Rung,
    /// The findings this one composes, for a chain (PART 6): the chain's members.
    #[serde(default)]
    pub composed_of: Vec<String>,
    /// Notes recorded against the finding (PART 8): an out-of-scope host reached with
    /// `--allow-out-of-scope` lands here as an explicit, logged note rather than a drop.
    #[serde(default)]
    pub notes: Vec<String>,
    /// The execution primitive (HARBOR POST PART 1), when the finding carries one.
    /// `None` for a finding predating the mode.
    #[serde(default)]
    pub primitive: Option<Primitive>,
    /// Finding evidence hashes this one derives from (HARBOR POST PART 9, chain of
    /// custody): every record a post-exploitation session produced links back here.
    #[serde(default)]
    pub derived_from: Vec<Hash>,
}

/// An execution primitive a confirmed finding carries (HARBOR POST PART 1): the one
/// thing the post-exploitation mode drives through its
/// [`Channel`](crate::harbor_post::channel::Channel). Additive on the finding: `None`
/// means the finding predates HARBOR POST and the mode refuses to activate from it
/// (fail-closed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Primitive {
    /// A server-side template injection: the primitive renders injected template text.
    Ssti {
        /// Where the template is evaluated, e.g. a URL path or a field name.
        injection_point: String,
        /// The dialect the template engine speaks (`bash`, `powershell`, …).
        dialect: String,
    },
    /// A deserialization sink: the primitive evaluates a serialized object.
    Deser {
        /// Where the serialized object lands.
        injection_point: String,
        /// The dialect the sink evaluates in.
        dialect: String,
    },
    /// A command injection: the primitive concatenates the injected string into a shell.
    CmdInject {
        /// Where the injected string lands.
        injection_point: String,
        /// The shell the injection runs in.
        dialect: String,
    },
    /// An unrestricted upload: the primitive executes a file the mode wrote.
    Upload {
        /// The path the uploaded file executes from.
        path: String,
        /// The dialect the file speaks.
        dialect: String,
    },
    /// An SSRF into an internal service that evaluates commands (metadata, a queue, a DB).
    Ssrf {
        /// The internal target the SSRF reaches.
        target: String,
        /// The service that evaluates the payload.
        service: String,
        /// The dialect the service speaks (`sh`, `python`, …).
        dialect: String,
    },
    /// A file-write primitive: the mode writes a file, then executes it another way.
    FileWrite {
        /// The path the primitive writes to.
        path: String,
        /// The dialect the written file speaks.
        dialect: String,
    },
    /// A bare eval primitive: the primitive evaluates the payload directly.
    Eval {
        /// The dialect the eval speaks.
        dialect: String,
    },
}

impl Primitive {
    /// The kind name, for activation checks and the report.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Ssti { .. } => "ssti",
            Self::Deser { .. } => "deser",
            Self::CmdInject { .. } => "cmd_inject",
            Self::Upload { .. } => "upload",
            Self::Ssrf { .. } => "ssrf",
            Self::FileWrite { .. } => "file_write",
            Self::Eval { .. } => "eval",
        }
    }

    /// The dialect string the primitive declares.
    pub fn dialect(&self) -> &str {
        match self {
            Self::Ssti { dialect, .. }
            | Self::Deser { dialect, .. }
            | Self::CmdInject { dialect, .. }
            | Self::Upload { dialect, .. }
            | Self::Ssrf { dialect, .. }
            | Self::FileWrite { dialect, .. }
            | Self::Eval { dialect } => dialect,
        }
    }
}

fn default_rung() -> Rung {
    Rung::Confirm
}

impl Default for Finding {
    /// An empty finding at the confirm rung; the id is filled by [`Finding::new`].
    fn default() -> Self {
        Self { id: String::new(), category: String::new(), asset_fingerprint: String::new(), confirmations: Vec::new(), baseline: Vec::new(), control: Vec::new(), rung: Rung::Confirm, composed_of: Vec::new(), notes: Vec::new(), primitive: None, derived_from: Vec::new() }
    }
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
        let f = Self {
            id: ulid::Ulid::new().to_string(),
            category: category.into(),
            asset_fingerprint: asset_fingerprint.into(),
            confirmations,
            baseline,
            control,
            rung: Rung::Confirm,
            composed_of: Vec::new(),
            notes: Vec::new(),
            primitive: None,
            derived_from: Vec::new(),
        };
        f.validate()?;
        Ok(f)
    }

    /// Attaches an execution primitive (HARBOR POST PART 1), consuming self.
    #[must_use]
    pub fn with_primitive(mut self, primitive: Primitive) -> Self {
        self.primitive = Some(primitive);
        self
    }

    /// Records a derivation link (HARBOR POST PART 9), consuming self.
    #[must_use]
    pub fn with_derived_from(mut self, derived_from: Vec<Hash>) -> Self {
        self.derived_from = derived_from;
        self
    }

    /// The distinct families represented.
    pub fn families(&self) -> Vec<Family> {
        let mut out: Vec<Family> = self.confirmations.iter().map(|c| c.family).collect();
        out.sort();
        out.dedup();
        out
    }

    /// True when the finding composes other findings (PART 6 chaining).
    pub fn has_chain(&self) -> bool {
        !self.composed_of.is_empty()
    }

    /// Enforces the confirmation rules: two distinct families, at least one non-weak
    /// confirmation (a weak family always needs a second family, PART 5 §5.1), diffs
    /// paired with baseline and control. Called by `report` before a finding ships.
    pub fn validate(&self) -> Result<()> {
        let families = self.families();
        if families.len() < 2 {
            return Err(Error::Oracle(format!("finding {} has {} family; two distinct families are required", self.id, families.len())));
        }
        let has_primary = self.confirmations.iter().any(|c| c.strength != Strength::Weak);
        if !has_primary {
            return Err(Error::Oracle(format!(
                "finding {} has only weak confirmations; a weak family needs a non-weak second family",
                self.id
            )));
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
        let f = Finding::new("hdr", "fp", confs, vec![hash(2)], vec![hash(3)]).unwrap();
        assert_eq!(f.rung, Rung::Confirm);
    }

    #[test]
    fn medium_counts_as_primary() {
        // A medium confirmation pairs with a second family and passes (PART 5 §5.1).
        let f = Finding::new(
            "xss",
            "fp",
            vec![conf(Family::ContentSignature, Strength::Medium), conf(Family::CrossSite, Strength::Weak)],
            vec![],
            vec![],
        );
        assert!(f.is_ok());
        // Two weak families still fail: a weak family always needs a second family.
        let weak = Finding::new(
            "hdr",
            "fp",
            vec![conf(Family::StatusDelta, Strength::Weak), conf(Family::LengthDelta, Strength::Weak)],
            vec![],
            vec![],
        );
        assert!(weak.is_err());
    }

    #[test]
    fn chain_flag_follows_composed_of() {
        let f = Finding::new("sqli", "fp", vec![conf(Family::Injection, Strength::Strong), conf(Family::InformationDisclosure, Strength::Weak)], vec![], vec![]).unwrap();
        assert!(!f.has_chain());
        let mut chained = f.clone();
        chained.composed_of.push("other".into());
        assert!(chained.has_chain());
    }
}