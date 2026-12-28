//! The eval channel: the primitive evaluates the payload directly — a bare `eval`, a
//! template expression, a script sink. The dialect's quoting rules wrap the payload as a
//! string literal; the markers frame the evaluated result.

use async_trait::async_trait;

use crate::error::Result;
use crate::harbor_post::channel::{Caps, Channel, Command, Dialect, ExecResult, Framed};

/// A bare-eval execution primitive as a channel.
pub struct EvalExec {
    /// The bridged primitive.
    pub inner: Framed,
}

#[async_trait]
impl Channel for EvalExec {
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