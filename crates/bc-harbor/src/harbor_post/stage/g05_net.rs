//! G-05 net: what the host can reach — sockets, addresses, mounts — bounded. The
//! address output feeds the pivot classifier at G-09; nothing here leaves the record.

use crate::error::Result;
use crate::harbor_post::pe::PeClass;
use crate::harbor_post::Session;

/// Runs the network stage.
pub async fn run(s: &mut Session) -> Result<()> {
    let _ss = s.run_command("G-05", "ss", "ss -tunap | head -40", PeClass::Pe1).await?;
    let _ip = s.run_command("G-05", "ip", "ip a | head -40", PeClass::Pe1).await?;
    let _mount = s.run_command("G-05", "mount", "mount | head -20", PeClass::Pe1).await?;
    Ok(())
}