//! The file-write channel: the primitive writes a file, and the mode executes it through
//! another primitive. The channel records the written path for the cleanup manifest's
//! undo entry (PART 8 §8.1): every PE2 write names its undo.

use async_trait::async_trait;

use crate::error::Result;
use crate::harbor_post::channel::{Caps, Channel, Command, Dialect, ExecResult, Framed};

/// A file-write execution primitive as a channel.
pub struct FileWriteExec {
    /// The bridged primitive.
    pub inner: Framed,
}

#[async_trait]
impl Channel for FileWriteExec {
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