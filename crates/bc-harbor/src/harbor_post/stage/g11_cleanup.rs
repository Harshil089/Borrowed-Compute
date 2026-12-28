//! G-11 cleanup: the cleanup manifest — every change the session made, its undo, and
//! whether it is reversible — written as `cleanup.json` and `cleanup.md` under the
//! evidence root. A read-only session writes a manifest whose note says exactly that.

use crate::error::Result;
use crate::harbor_post::cleanup;
use crate::harbor_post::pe::PeClass;
use crate::harbor_post::Session;

/// Runs the cleanup stage.
pub async fn run(s: &mut Session) -> Result<()> {
    let _probe = s.run_command("G-11", "manifest", "printf 'cleanup'", PeClass::Pe0).await?;

    let manifest = cleanup::build_manifest(&s.finding_id, s.ephemeral, &s.records, &s.undos);
    cleanup::write_manifest(&s.evidence_root, &manifest)?;
    if let Some(r) = s.records.last_mut() {
        r.detail = format!("{} manifest entries: {}", manifest.entries.len(), manifest.note);
    }
    Ok(())
}