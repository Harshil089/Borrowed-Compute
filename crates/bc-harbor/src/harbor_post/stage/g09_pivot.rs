//! G-09 pivot: what internal addresses the host saw, classified from the bounded socket
//! output — measured reach, recorded as a record. The harness never walks a pivot
//! candidate without a declared plan; the record is the claim, not the action.

use crate::error::Result;
use crate::harbor_post::pe::PeClass;
use crate::harbor_post::pivot;
use crate::harbor_post::Session;

/// Runs the pivot stage.
pub async fn run(s: &mut Session) -> Result<()> {
    let res = s.run_command("G-09", "reach", "ss -tunap | head -60", PeClass::Pe1).await?;
    let addrs = pivot::parse_addresses(&res.stdout);
    let reach = pivot::classify(&addrs);
    let detail = format!(
        "internal {} external {} metadata {}",
        reach.internal.len(),
        reach.external.len(),
        if reach.metadata { "reachable" } else { "not seen" }
    );
    if let Some(r) = s.records.last_mut() {
        r.detail = detail;
    }
    Ok(())
}