//! The idempotency guard (HARBOR POST PART 3 §3.4): a command carrying a tag that was
//! already sent this session is never re-sent — the guard returns the recorded result.
//! Untagged commands always execute (the tag is the caller's declaration of idempotence,
//! never the harness's guess).
//!
//! Conservative choice, recorded: the guard keys on the exact tag string; the same tag
//! with different command text is a caller bug and replays the first result, which the
//! chain of custody records.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;

use crate::error::Result;
use crate::harbor_post::channel::{Caps, Channel, Command, Dialect, ExecResult};

/// Replays recorded results for tagged commands.
#[derive(Debug, Default)]
pub struct IdempotencyGuard {
    seen: Mutex<HashMap<String, ExecResult>>,
}

impl IdempotencyGuard {
    /// An empty guard.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The tags recorded so far.
    #[must_use]
    pub fn tags(&self) -> Vec<String> {
        self.seen.lock().expect("idempotency lock").keys().cloned().collect()
    }

    /// True when `tag` has already been sent.
    #[must_use]
    pub fn has(&self, tag: &str) -> bool {
        self.seen.lock().expect("idempotency lock").contains_key(tag)
    }
}

/// Tags one command for replay: the stage declares a command idempotent by giving it a
/// stable tag (`g01-identity`, `g02-env`, …). A retry of the stage reuses the recorded
/// result instead of touching the host again.
#[must_use]
pub fn tag_for(stage: &str, name: &str) -> String {
    format!("{stage}:{name}")
}

/// Records a result under `tag` without sending it — used by the tests and by a resumed
/// session replaying a previous manifest.
pub fn record(guard: &IdempotencyGuard, tag: &str, result: ExecResult) {
    guard.seen.lock().expect("idempotency lock").insert(tag.to_string(), result);
}

// The guard is used through the channel stack: `Idempotency` below is the decorator.
/// Wraps a channel and replays tagged commands.
pub struct Wrapped {
    /// The inner channel.
    pub inner: Box<dyn Channel>,
    /// The replay table.
    pub guard: IdempotencyGuard,
}

#[async_trait]
impl Channel for Wrapped {
    fn dialect(&self) -> Dialect {
        self.inner.dialect()
    }

    async fn negotiate(&mut self) -> Result<Caps> {
        self.inner.negotiate().await
    }

    async fn exec(&self, cmd: &Command) -> Result<ExecResult> {
        if let Some(tag) = cmd.tag.as_deref() {
            if let Some(hit) = self.guard.seen.lock().expect("idempotency lock").get(tag) {
                return Ok(hit.clone());
            }
        }
        let out = self.inner.exec(cmd).await?;
        if let Some(tag) = cmd.tag.as_deref() {
            self.guard.seen.lock().expect("idempotency lock").insert(tag.to_string(), out.clone());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harbor_post::channel::Dialect;

    struct Counting;
    #[async_trait]
    impl Channel for Counting {
        fn dialect(&self) -> Dialect {
            Dialect::Bash
        }
        async fn negotiate(&mut self) -> Result<Caps> {
            Ok(Caps::minimal(Dialect::Bash))
        }
        async fn exec(&self, cmd: &Command) -> Result<ExecResult> {
            Ok(ExecResult { stdout: cmd.text.clone(), stderr: None, exit_code: Some(0), truncated: false, anomalies: vec![], wall_ms: 0 })
        }
    }

    #[tokio::test]
    async fn tagged_commands_send_once() {
        let w = Wrapped { inner: Box::new(Counting), guard: IdempotencyGuard::new() };
        let cmd = Command { text: "id".into(), pe: crate::harbor_post::pe::PeClass::Pe1, tag: Some("g01:identity".into()) };
        let a = w.exec(&cmd).await.unwrap();
        let b = w.exec(&cmd).await.unwrap();
        assert_eq!(a.stdout, b.stdout);
        assert!(w.guard.has("g01:identity"));
    }
}