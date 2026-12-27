//! G-08 runtime: the cloud metadata probe. One bounded fetch of the link-local metadata
//! address at PE3 (direct egress), classified into a provider. The fetch is the only
//! egress the ladder runs without `--allow-arbitrary`: `curl` is an allowlisted
//! read-only verb, and the ceiling gate still refuses the command below PE3.

use crate::error::Result;
use crate::harbor_post::cloud;
use crate::harbor_post::pe::PeClass;
use crate::harbor_post::Session;

/// Runs the runtime stage.
pub async fn run(s: &mut Session) -> Result<()> {
    let meta = s.run_command("G-08", "metadata", "curl -s --max-time 2 http://169.254.169.254/latest/meta-data/ | head -30", PeClass::Pe3).await?;
    let provider = cloud::detect(&meta.stdout, "");
    if let Some(r) = s.records.last_mut() {
        r.detail = format!("provider {}", provider.as_str());
    }
    Ok(())
}