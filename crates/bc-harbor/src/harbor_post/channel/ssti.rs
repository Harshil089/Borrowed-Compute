//! The SSTI channel: a server-side template injection primitive. The primitive renders
//! injected template text; the channel frames the command with the dialect's markers and
//! slices the rendered response back out.

use async_trait::async_trait;

use crate::error::Result;
use crate::harbor_post::channel::{Caps, Channel, Command, Dialect, ExecResult, Framed};

/// A template-injection execution primitive as a channel.
pub struct SstiExec {
    /// The bridged primitive.
    pub inner: Framed,
}

#[async_trait]
impl Channel for SstiExec {
    fn dialect(&self) -> Dialect {
        self.inner.dialect()
    }

    async fn negotiate(&mut self) -> Result<Caps> {
        self.inner.negotiate().await
    }

    async fn exec(&self, cmd: &Command) -> Result<ExecResult> {
        self.inner.exec(cmd).await
    }
}