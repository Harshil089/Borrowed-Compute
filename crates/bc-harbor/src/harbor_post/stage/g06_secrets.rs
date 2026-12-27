//! G-06 secrets: which environment variables *look* like credentials — by name and
//! length only. Values stay on the host: the audit layer redacts them before they travel
//! further, and the record cites only the shape.

use crate::error::Result;
use crate::harbor_post::cloud;
use crate::harbor_post::pe::PeClass;
use crate::harbor_post::Session;

/// Runs the secrets stage.
pub async fn run(s: &mut Session) -> Result<()> {
    let env = s.run_command("G-06", "secrets", "env | grep -iE 'key|token|secret|pass' | head -40", PeClass::Pe1).await?;
    let creds = cloud::audit(&env.stdout);
    let names: Vec<&str> = creds.iter().map(|c| c.name.as_str()).collect();
    if let Some(r) = s.records.last_mut() {
        r.detail = format!("{} credential-shaped variables: {}", creds.len(), names.join(", "));
    }
    Ok(())
}