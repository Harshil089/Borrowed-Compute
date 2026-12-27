//! G-01 identity: who the primitive runs as. One read-only command, one execution
//! verdict — a slice identical to the echo is *inconclusive*, never proof — and the
//! proved user is lifted into the session caps for the impact derivation.

use crate::error::Result;
use crate::harbor_post::frame;
use crate::harbor_post::pe::PeClass;
use crate::harbor_post::Session;

/// Runs the identity stage.
pub async fn run(s: &mut Session) -> Result<()> {
    let text = "id; whoami";
    let res = s.run_command("G-01", "identity", text, PeClass::Pe1).await?;
    let proof = frame::execution_proof(&res.stdout, text);
    s.set_last_proof(proof);

    // `uid=1000(app) gid=...` — the name in parentheses is the user.
    if let Some(line) = res.stdout.lines().find(|l| l.contains("uid=")) {
        if let Some(open) = line.find('(') {
            if let Some(close) = line[open..].find(')') {
                s.caps.user = line[open + 1..open + close].to_string();
            }
        }
    } else {
        // Bare `whoami`: the last non-empty line, when it is a single word.
        if let Some(line) = res.stdout.lines().rev().find(|l| !l.trim().is_empty()) {
            let t = line.trim();
            if !t.contains(' ') && !t.contains('=') {
                s.caps.user = t.to_string();
            }
        }
    }
    Ok(())
}