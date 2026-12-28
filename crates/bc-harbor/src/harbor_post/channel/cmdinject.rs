//! The command-injection channel: the primitive concatenates the injected string into a
//! shell command line. The channel quotes per dialect and frames with the dialect's
//! markers, so the slice can never be the command echo itself.

use async_trait::async_trait;

use crate::error::Result;
use crate::harbor_post::channel::{Caps, Channel, Command, Dialect, ExecResult, Framed};

/// A command-injection execution primitive as a channel.
pub struct CmdInjectExec {
    /// The bridged primitive.
    pub inner: Framed,
}

#[async_trait]
impl Channel for CmdInjectExec {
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