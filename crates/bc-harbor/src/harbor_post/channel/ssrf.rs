//! The SSRF channel: the primitive reaches an internal service that evaluates commands
//! (a metadata service, a queue, a database). The channel frames and slices as usual;
//! the service's own caps decide what the stages may claim beyond the slice.

use async_trait::async_trait;

use crate::error::Result;
use crate::harbor_post::channel::{Caps, Channel, Command, Dialect, ExecResult, Framed};

/// An SSRF-into-a-service execution primitive as a channel.
pub struct SsrfToService {
    /// The bridged primitive.
    pub inner: Framed,
}

#[async_trait]
impl Channel for SsrfToService {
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