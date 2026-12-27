//! The cleanup manifest (HARBOR POST PART 8 §8.1): every change the session made, the
//! command that reverts it, and whether it is reversible at all. The manifest is written
//! at the end of every session — including a halted one — so the operator always knows
//! what to remove, even on a host that is about to be recycled.
//!
//! Rule, recorded: an undo entry is emitted for every PE2-and-above change; a read-only
//! (PE1) session writes a manifest whose note says exactly that — nothing was written.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::harbor_post::ephemeral::Ephemeral;
use crate::harbor_post::Record;

/// One manifest entry: what changed, where, and how to revert it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// The stage that made the change.
    pub stage: String,
    /// The command name that made it.
    pub name: String,
    /// The path or artifact touched.
    pub path: String,
    /// The action class: `create`, `append` or `state`.
    pub action: String,
    /// The command text that reverts it, empty when irreversible.
    pub undo: String,
    /// False when the change cannot be reverted (a state change, a restart).
    pub reversible: bool,
}

/// The cleanup manifest: what the session changed and how to undo it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    /// The activating finding id.
    pub finding_id: String,
    /// The host class the session classified.
    pub ephemeral: String,
    /// The human-readable summary: how many actions, or that nothing was written.
    pub note: String,
    /// One entry per recorded change.
    pub entries: Vec<Entry>,
}

/// Builds the manifest. Every [`Undo`](crate::harbor_post::Undo) becomes an entry; the
/// note states the read-only case explicitly so a PE1 session is never mistaken for an
/// empty manifest.
#[must_use]
pub fn build_manifest(finding_id: &str, ephemeral: Ephemeral, records: &[Record], undos: &[crate::harbor_post::Undo]) -> Manifest {
    let entries = undos
        .iter()
        .map(|u| Entry { stage: u.stage.clone(), name: u.name.clone(), path: u.path.clone(), action: u.action.clone(), undo: u.undo.clone(), reversible: u.reversible })
        .collect();
    let note = if undos.is_empty() {
        format!(
            "read-only session ({} commands, PE ceiling held): nothing written; no undo needed",
            records.len()
        )
    } else {
        format!("{} reversible action(s) recorded; every entry names its undo", undos.len())
    };
    Manifest { finding_id: finding_id.to_string(), ephemeral: ephemeral.as_str().to_string(), note, entries }
}

/// Writes `cleanup.json` and `cleanup.md` under `root`.
pub fn write_manifest(root: &Path, manifest: &Manifest) -> Result<()> {
    std::fs::create_dir_all(root).map_err(crate::error::Error::Io)?;
    let json = serde_json::to_string_pretty(manifest).map_err(|e| crate::error::Error::Data { name: "cleanup".into(), reason: e.to_string() })?;
    std::fs::write(root.join("cleanup.json"), json).map_err(crate::error::Error::Io)?;
    let mut md = String::from("# Cleanup manifest\n\n");
    use std::fmt::Write as _;
    let _ = writeln!(md, "- Finding: `{}`\n- Host class: {}\n- {}\n", manifest.finding_id, manifest.ephemeral, manifest.note);
    if manifest.entries.is_empty() {
        md.push_str("No changes recorded.\n");
    } else {
        md.push_str("| Stage | Name | Path | Action | Undo | Reversible |\n|---|---|---|---|---|---|\n");
        for e in &manifest.entries {
            let _ = writeln!(md, "| {} | {} | `{}` | {} | {} | {} |", e.stage, e.name, e.path, e.action, if e.undo.is_empty() { "—" } else { &e.undo }, e.reversible);
        }
    }
    std::fs::write(root.join("cleanup.md"), md).map_err(crate::error::Error::Io)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harbor_post::Undo;

    fn record(stage: &str, pe: &str) -> Record {
        Record { stage: stage.into(), name: "n".into(), detail: String::new(), command: None, pe: pe.into(), sent: None, received: None, proof: None, prev: None, origin: "f".into() }
    }

    #[test]
    fn read_only_session_manifest_says_so() {
        let records = vec![record("G-01", "PE1"), record("G-02", "PE1")];
        let m = build_manifest("f1", crate::harbor_post::ephemeral::Ephemeral::Bare, &records, &[]);
        assert!(m.entries.is_empty());
        assert!(m.note.contains("read-only"));
    }

    #[test]
    fn pe2_changes_emit_undo_entries() {
        let records = vec![record("G-03", "PE2")];
        let undos = vec![Undo { stage: "G-03".into(), name: "write".into(), path: "/tmp/hpr-x".into(), action: "create".into(), undo: "rm /tmp/hpr-x".into(), reversible: true }];
        let m = build_manifest("f1", crate::harbor_post::ephemeral::Ephemeral::Container, &records, &undos);
        assert_eq!(m.entries.len(), 1);
        assert_eq!(m.entries[0].undo, "rm /tmp/hpr-x");
        assert!(m.note.contains("1 reversible"));
    }
}