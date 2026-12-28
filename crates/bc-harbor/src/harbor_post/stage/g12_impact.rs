//! G-12 impact: the impact statements derived from the records and caps alone — every
//! claim cites the records that proved it, and a claim without a record is never
//! emitted. This is the session's summary, not an assertion.

use crate::error::Result;
use crate::harbor_post::impact;
use crate::harbor_post::pe::PeClass;
use crate::harbor_post::Session;

/// Runs the impact stage.
pub async fn run(s: &mut Session) -> Result<()> {
    let _probe = s.run_command("G-12", "impact", "printf 'impact'", PeClass::Pe0).await?;

    let statements = impact::derive_impact(&s.records, &s.caps, s.ephemeral);
    let detail = statements.iter().map(|i| i.claim.clone()).collect::<Vec<String>>().join("; ");
    if let Some(r) = s.records.last_mut() {
        r.detail = if detail.is_empty() { "no impact proved beyond negotiation".to_string() } else { detail };
    }
    Ok(())
}