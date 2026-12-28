//! G-07 users: the user table and the filesystem ownership of the primitive's own
//! directory — bounded, read-only, PE1.

use crate::error::Result;
use crate::harbor_post::pe::PeClass;
use crate::harbor_post::Session;

/// Runs the users stage.
pub async fn run(s: &mut Session) -> Result<()> {
    let _passwd = s.run_command("G-07", "passwd", "head -40 /etc/passwd", PeClass::Pe1).await?;
    let _stat = s.run_command("G-07", "stat", "stat -c '%U %G %a' .", PeClass::Pe1).await?;
    Ok(())
}