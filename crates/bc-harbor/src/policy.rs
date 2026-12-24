//! The policy table: blast classes R0–R4, per-category defaults, and a ceiling that a
//! profile may only lower, never raise.
//!
//! `--blast-ceiling R0` yields a scanner (nothing writes); `R4` yields the full harness.
//! The same binary, one flag, no per-run decision to re-litigate. A category whose default
//! blast is above the ceiling is never planned; a host listed read-only in the scope file
//! is capped at R0 regardless of the category default.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Blast class of a job, from read-only to unbounded.
///
/// | class | meaning |
/// |---|---|
/// | R0 | read-only: GET/HEAD/OPTIONS-style requests |
/// | R1 | idempotent write: PUT/DELETE of a resource the job itself may change |
/// | R2 | creates state: sign-ups, uploads, rows |
/// | R3 | destructive: overwrites, drops, mass assignment |
/// | R4 | unbounded: anything the target may do on the operator's behalf |
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Blast {
    /// Read-only.
    R0,
    /// Idempotent write.
    R1,
    /// Creates state.
    R2,
    /// Destructive write.
    R3,
    /// Unbounded.
    R4,
}

impl Blast {
    /// Every class in order, for reporting.
    pub const ALL: [Blast; 5] = [Blast::R0, Blast::R1, Blast::R2, Blast::R3, Blast::R4];

    /// Parses `R0`..`R4` case-insensitively (the `--blast-ceiling` flag value).
    pub fn parse(text: &str) -> Result<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|b| b.slug().eq_ignore_ascii_case(text))
            .ok_or_else(|| Error::Policy { what: "ceiling".into(), blast: text.to_string(), ceiling: "R0..R4".into() })
    }

    /// The two-letter slug, for flags and logs.
    pub fn slug(&self) -> &'static str {
        match self {
            Self::R0 => "R0",
            Self::R1 => "R1",
            Self::R2 => "R2",
            Self::R3 => "R3",
            Self::R4 => "R4",
        }
    }

    /// The tighter of two classes.
    pub fn min(self, other: Self) -> Self {
        if self <= other { self } else { other }
    }
}

impl fmt::Display for Blast {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

/// The ceiling and the read-only carve-outs in force for a run.
#[derive(Debug, Clone)]
pub struct Policy {
    /// The class a job must not exceed. Lowered from R4 only by the operator.
    pub blast_ceiling: Blast,
    /// Hosts capped at R0 no matter the category default.
    pub read_only: Vec<String>,
}

impl Policy {
    /// The default policy: every class allowed, no read-only hosts.
    pub fn default_policy() -> Self {
        Self { blast_ceiling: Blast::R4, read_only: vec![] }
    }

    /// Applies `--blast-ceiling` and the scope's read-only list. A profile may only
    /// lower the ceiling.
    pub fn configure(&mut self, ceiling: Option<Blast>, read_only: Vec<String>) {
        if let Some(c) = ceiling {
            self.blast_ceiling = self.blast_ceiling.min(c);
        }
        self.read_only = read_only;
    }

    /// True when `host` is read-only in this policy.
    pub fn is_read_only(&self, host: &str) -> bool {
        let host = host.to_lowercase();
        self.read_only.iter().any(|r| {
            if let Some(suffix) = r.strip_prefix("*.") { host.ends_with(&format!(".{suffix}")) } else { host == *r }
        })
    }

    /// The effective blast a job of class `blast` may run at on `host`.
    pub fn effective(&self, blast: Blast, host: &str) -> Blast {
        let capped = if self.is_read_only(host) { Blast::R0 } else { blast };
        capped.min(self.blast_ceiling)
    }

    /// Checks a job against the table. Fails when the category default exceeds either
    /// the ceiling or a read-only host's R0 cap, so no job is dispatched past it.
    pub fn check(&self, blast: Blast, host: &str) -> Result<()> {
        let cap = self.blast_ceiling.min(if self.is_read_only(host) { Blast::R0 } else { Blast::R4 });
        if blast > cap {
            return Err(Error::Policy { what: "job".into(), blast: blast.slug().into(), ceiling: self.blast_ceiling.slug().into() });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ceiling_orders() {
        assert!(Blast::R0 < Blast::R1 && Blast::R3 < Blast::R4);
        assert_eq!(Blast::R2.min(Blast::R1), Blast::R1);
        assert_eq!(Blast::parse("r3").unwrap(), Blast::R3);
        assert!(Blast::parse("R9").is_err());
    }

    #[test]
    fn read_only_caps_at_r0() {
        let mut p = Policy::default_policy();
        p.configure(None, vec!["pay.example.com".into()]);
        assert_eq!(p.effective(Blast::R2, "pay.example.com"), Blast::R0);
        assert_eq!(p.effective(Blast::R2, "api.example.com"), Blast::R2);
    }

    #[test]
    fn ceiling_lowers_only() {
        let mut p = Policy::default_policy();
        p.configure(Some(Blast::R1), vec![]);
        assert_eq!(p.blast_ceiling, Blast::R1);
        // Raising it back up through configure does not raise past the original default.
        p.configure(Some(Blast::R4), vec![]);
        assert_eq!(p.blast_ceiling, Blast::R1);
    }

    #[test]
    fn job_past_ceiling_is_refused() {
        let p = Policy { blast_ceiling: Blast::R1, read_only: vec![] };
        assert!(p.check(Blast::R0, "a").is_ok());
        assert!(p.check(Blast::R2, "a").is_err());
    }
}