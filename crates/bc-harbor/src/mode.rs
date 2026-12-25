//! The mode trait (PART 9): the host's mode registry shape. The workspace had no mode
//! trait, so this defines the spec's minimal contract — `name` and `status` — and
//! registers [`HarborMode`](crate::gate::HarborMode) against it.
//!
//! A mode is what the rest of the app switches on: `--mode harbor` selects this crate's
//! gate; the trait lets a host list modes and report their status without depending on
//! the harness internals.

use crate::gate::{HarborMode, Status};

/// The mode's status, in the registry's vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeStatus {
    /// The mode is active: its gate admits requests.
    Active,
    /// The mode is halted: its gate drains and stops.
    Halted,
    /// The mode is unavailable (not activated, or its gate failed closed).
    Unavailable,
}

impl ModeStatus {
    /// The slug stored in configs and reports.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Halted => "halted",
            Self::Unavailable => "unavailable",
        }
    }
}

/// A host mode (PART 9): named, with a status the registry can report.
pub trait Mode {
    /// The mode's registry name: `harbor` for [`HarborMode`].
    fn name(&self) -> &'static str;
    /// The mode's current status.
    fn status(&self) -> ModeStatus;
}

impl Mode for HarborMode {
    fn name(&self) -> &'static str {
        "harbor"
    }

    fn status(&self) -> ModeStatus {
        // The inherent `HarborMode::status` wins over the trait method here.
        match HarborMode::status(self) {
            Status::Active => ModeStatus::Active,
            Status::Halted => ModeStatus::Halted,
        }
    }
}

/// The registered modes, by name. `--mode harbor` resolves through this.
pub fn registered() -> Vec<&'static str> {
    vec!["harbor"]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn mode(dir: &std::path::Path) -> HarborMode {
        let scope = dir.join("scope.toml");
        std::fs::write(&scope, "include = [\"app.example.com\"]\n").unwrap();
        HarborMode::activate(&scope, &dir.join("ev")).unwrap()
    }

    #[test]
    fn harbor_mode_reports_its_name_and_status() {
        let dir = tempfile::tempdir().unwrap();
        let mode = mode(dir.path());
        assert_eq!(Mode::name(&mode), "harbor");
        assert_eq!(Mode::status(&mode), ModeStatus::Active);
        mode.halt().unwrap();
        assert_eq!(Mode::status(&mode), ModeStatus::Halted);
        mode.resume().unwrap();
        assert_eq!(Mode::status(&mode), ModeStatus::Active);
        assert_eq!(registered(), vec!["harbor"]);
    }

    #[test]
    fn unavailable_is_a_distinct_status() {
        assert_ne!(ModeStatus::Unavailable, ModeStatus::Active);
        assert_eq!(ModeStatus::Unavailable.as_str(), "unavailable");
        // A failed activation never becomes a mode: the gate fails closed, so the
        // registry simply has no entry to report.
        let dir = tempfile::tempdir().unwrap();
        assert!(HarborMode::activate(&dir.path().join("missing.toml"), &PathBuf::from(dir.path().join("ev"))).is_err());
    }
}