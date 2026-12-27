//! G-04 processes: what the host is doing — a bounded process table and the core count.
//! Read-only at PE1.

use crate::error::Result;
use crate::harbor_post::pe::PeClass;
use crate::harbor_post::Session;

/// Runs the process stage.
pub async fn run(s: &mut Session) -> Result<()> {
    let _ps = s.run_command("G-04", "ps", "ps aux | head -40", PeClass::Pe1).await?;
    let _nproc = s.run_command("G-04", "nproc", "nproc", PeClass::Pe1).await?;
    Ok(())
}