//! G-10 exfil: the bounded DNS-exfil path. The payload (the finding id, capped at 90
//! bytes) is chunked into base32 labels under the operator's declared domain and
//! round-tripped locally — a blind-mode check that the labels reassemble exactly. No
//! domain declared, the stage stays idle: egress is never assumed.

use crate::error::Result;
use crate::harbor_post::impact;
use crate::harbor_post::pe::PeClass;
use crate::harbor_post::Session;

/// Runs the exfil-path stage.
pub async fn run(s: &mut Session) -> Result<()> {
    let _probe = s.run_command("G-10", "exfil", "printf 'HPR-EXFIL'", PeClass::Pe0).await?;

    let Some(domain) = s.dns_domain.clone() else {
        if let Some(r) = s.records.last_mut() {
            r.detail = "no exfil domain declared — blind egress idle".to_string();
        }
        return Ok(());
    };

    let payload: Vec<u8> = s.finding_id.as_bytes().iter().take(90).copied().collect();
    let labels = impact::dns_labels(&payload, &domain, 8);
    let back = impact::dns_reassemble(&labels)?;
    let ok = back == payload;
    if let Some(r) = s.records.last_mut() {
        r.detail = format!("{} labels under {domain}, round-trip {}", labels.len(), if ok { "exact" } else { "MISMATCH" });
    }
    Ok(())
}