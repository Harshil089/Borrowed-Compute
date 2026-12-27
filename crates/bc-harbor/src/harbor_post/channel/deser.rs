//! The deserialization channel: a deserialization sink evaluates a serialized object
//! the channel built. The dialect decides the sink's language; framing and slicing are
//! the shared [`Framed`](crate::harbor_post::channel::Framed) behaviour.

use async_trait::async_trait;

use crate::error::Result;
use crate::harbor_post::channel::{Caps, Channel, Command, Dialect, ExecResult, Framed};

/// A deserialization-sink execution primitive as a channel.
pub struct DeserExec {
    /// The bridged primitive.
    pub inner: Framed,
}

#[async_trait]
impl Channel for DeserExec {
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