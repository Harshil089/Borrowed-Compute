//! The upload channel: the primitive executes a file the mode wrote. The channel writes
//! through the primitive's file-write axis and executes by path; the PE2 class and the
//! cleanup manifest's undo entry follow the written path.

use async_trait::async_trait;

use crate::error::Result;
use crate::harbor_post::channel::{Caps, Channel, Command, Dialect, ExecResult, Framed};

/// An unrestricted-upload execution primitive as a channel.
pub struct UploadExec {
    /// The bridged primitive.
    pub inner: Framed,
}

#[async_trait]
impl Channel for UploadExec {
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