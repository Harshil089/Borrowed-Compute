//! The reference wire (HARBOR POST PART 2 §2.3): [`LocalWire`] executes each framed
//! payload on the harness's own host through a shell — `sh -c` on Unix, `cmd /c` on
//! Windows. It is the primitive the CLI's `sidle harbor post` binds when no remote wire
//! is declared, and the wire the integration tests use to exercise the full stack
//! without a network.
//!
//! Conservative choice, recorded: the call blocks the current task. A reference wire is
//! a development and test path; a production transport belongs behind a runtime pool
//! and must not block.

use async_trait::async_trait;

use crate::error::Result;
use crate::harbor_post::channel::{Primitive, RawResponse};

/// The reference wire: one framed payload in, one raw response out, executed locally.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalWire;

impl LocalWire {
    /// The shell the wire runs payloads through.
    #[must_use]
    pub fn shell() -> (&'static str, &'static str) {
        if cfg!(windows) {
            ("cmd", "/C")
        } else {
            ("sh", "-c")
        }
    }
}

#[async_trait]
impl Primitive for LocalWire {
    async fn send(&self, wire: &str) -> Result<RawResponse> {
        let (shell, flag) = Self::shell();
        let out = std::process::Command::new(shell).arg(flag).arg(wire).output().map_err(crate::error::Error::Io)?;
        Ok(RawResponse {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: Some(String::from_utf8_lossy(&out.stderr).into_owned()),
            exit_code: out.status.code(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_wire_returns_stdout_and_exit_code() {
        let resp = LocalWire.send("echo hpr-wire").await.unwrap();
        assert!(resp.stdout.contains("hpr-wire"));
        assert_eq!(resp.exit_code, Some(0));
    }
}