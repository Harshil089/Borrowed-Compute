//! `HarborMode`: the single activation gate. Everything the harness does — scope
//! enforcement, policy ceilings, the CAS root, the HALTED file — is configured here at
//! activation and read-only afterwards.
//!
//! Activation is fail-closed: a missing scope file, an unparseable one, or one with an
//! empty `include` list refuses activation outright. There is no "wide open" fallback;
//! the wide scope exists only for unit tests of the layers above activation.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::cas::Cas;
use crate::error::{Error, Result};
use crate::policy::{Blast, Policy};
use crate::scope::{Scope, ScopeFile};

/// The gate's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Requests may flow.
    Active,
    /// The HALTED file exists; the scheduler drains and stops.
    Halted,
}

/// The activated mode: scope, policy, CAS and HALTED file, fixed at activation.
#[derive(Debug)]
pub struct HarborMode {
    scope_path: PathBuf,
    evidence_root: PathBuf,
    scope: Scope,
    policy: Policy,
    cas: Arc<Cas>,
    halted: PathBuf,
    /// The registered tool set (HARBOR TOOLS). Registered on its own thread at
    /// activation: probing spawns 33 children and activation must not pay for them
    /// serially. A failed registration degrades to an empty registry — never breaks
    /// activation.
    #[cfg(feature = "harbor-tools")]
    tools: crate::harbor::tools::Registry,
}

impl HarborMode {
    /// Activates from a scope file and an evidence root. Fails closed on a missing file,
    /// a parse error, or an empty include list.
    pub fn activate(scope_path: &Path, evidence_root: &Path) -> Result<Self> {
        Self::activate_with_ceiling(scope_path, evidence_root, None)
    }

    /// As [`activate`], with an optional `--blast-ceiling`. The ceiling only lowers.
    pub fn activate_with_ceiling(scope_path: &Path, evidence_root: &Path, ceiling: Option<Blast>) -> Result<Self> {
        let file = ScopeFile::load(scope_path)?;
        if file.include.is_empty() {
            return Err(Error::scope(scope_path.display().to_string(), "empty include list; refusing to activate"));
        }
        let scope = Scope::from_file(&file)?;
        std::fs::create_dir_all(evidence_root).map_err(|e| Error::data("evidence root", e.to_string()))?;
        let cas = Cas::open(evidence_root)?;
        let mut policy = Policy::default_policy();
        policy.configure(ceiling, scope.read_only.clone());
        #[cfg(feature = "harbor-tools")]
        // Registration on a spawned thread: `register_default` owns a runtime and
        // blocks on it, so it cannot run inline here. A panicked thread (it does
        // not panic, but the join is fallible) degrades to an empty registry.
        let tools = std::thread::spawn(crate::harbor::tools::register_default).join().unwrap_or_else(|_| crate::harbor::tools::Registry::empty());
        Ok(Self {
            scope_path: scope_path.to_path_buf(),
            evidence_root: evidence_root.to_path_buf(),
            scope,
            policy,
            cas: Arc::new(cas),
            halted: evidence_root.join("HALTED"),
            #[cfg(feature = "harbor-tools")]
            tools,
        })
    }

    /// The scope file's path.
    pub fn scope_path(&self) -> &Path {
        &self.scope_path
    }

    /// The evidence root.
    pub fn evidence_root(&self) -> &Path {
        &self.evidence_root
    }

    /// The compiled scope.
    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    /// The policy in force.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// The CAS rooted at the evidence root.
    pub fn cas(&self) -> &Arc<Cas> {
        &self.cas
    }

    /// The registered tool set (HARBOR TOOLS): the resolved capabilities, the typed
    /// absence list and the adapters in catalog order.
    #[cfg(feature = "harbor-tools")]
    pub fn tools(&self) -> &crate::harbor::tools::Registry {
        &self.tools
    }

    /// The HALTED file's path, under the evidence root.
    pub fn halted_path(&self) -> &Path {
        &self.halted
    }

    /// The current gate state.
    pub fn status(&self) -> Status {
        if self.is_halted() { Status::Halted } else { Status::Active }
    }

    /// True when the HALTED file exists.
    pub fn is_halted(&self) -> bool {
        self.halted.exists()
    }

    /// Halts: creates the HALTED file. The scheduler checks it before each dispatch.
    pub fn halt(&self) -> Result<()> {
        std::fs::write(&self.halted, "halted\n").map_err(|e| Error::data("HALTED", e.to_string()))
    }

    /// Merges extra read-only hosts into the policy (PART 8/9: the CLI's `--read-only`).
    /// The scope file's `read_only` list is already in force; these are added on top.
    pub fn with_read_only(mut self, hosts: Vec<String>) -> Self {
        self.policy.read_only.extend(hosts);
        self
    }

    /// Resumes: removes the HALTED file. Idempotent.
    pub fn resume(&self) -> Result<()> {
        match std::fs::remove_file(&self.halted) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::data("HALTED", e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope_file(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("scope.toml");
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn activate_is_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        // Missing file.
        let missing = dir.path().join("nope.toml");
        assert!(HarborMode::activate(&missing, &dir.path().join("ev")).is_err());
        // Empty include list.
        let path = scope_file(dir.path(), "include = []\n");
        assert!(HarborMode::activate(&path, &dir.path().join("ev")).is_err());
        // Unparseable.
        let bad = scope_file(dir.path(), "include = [\n");
        assert!(HarborMode::activate(&bad, &dir.path().join("ev")).is_err());
    }

    #[test]
    fn activate_carries_scope_read_only_into_policy() {
        let dir = tempfile::tempdir().unwrap();
        let path = scope_file(dir.path(), "include = [\"app.example.com\"]\nread_only = [\"pay.example.com\"]\n");
        let mode = HarborMode::activate(&path, &dir.path().join("ev")).unwrap();
        assert!(mode.policy().is_read_only("pay.example.com"));
        assert!(!mode.policy().is_read_only("app.example.com"));
        assert_eq!(mode.status(), Status::Active);
    }

    #[test]
    fn halt_and_resume() {
        let dir = tempfile::tempdir().unwrap();
        let path = scope_file(dir.path(), "include = [\"a.example\"]\n");
        let mode = HarborMode::activate(&path, &dir.path().join("ev")).unwrap();
        mode.halt().unwrap();
        assert_eq!(mode.status(), Status::Halted);
        assert!(mode.halted_path().exists());
        mode.resume().unwrap();
        assert_eq!(mode.status(), Status::Active);
        // Resume is idempotent.
        mode.resume().unwrap();
    }
}