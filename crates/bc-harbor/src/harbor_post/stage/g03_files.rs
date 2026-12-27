//! G-03 files: what the primitive can see on disk — a bounded listing and a bounded
//! find. Read-only at PE1; a write probe belongs to a later rung with `--allow-write`,
//! and every such write names its undo in the cleanup manifest.

use crate::error::Result;
use crate::harbor_post::pe::PeClass;
use crate::harbor_post::Session;

/// Runs the file-listing stage.
pub async fn run(s: &mut Session) -> Result<()> {
    let _ls = s.run_command("G-03", "listing", "ls -la", PeClass::Pe1).await?;
    let _find = s.run_command("G-03", "find", "find . -maxdepth 2 -type f | head -50", PeClass::Pe1).await?;
    Ok(())
}