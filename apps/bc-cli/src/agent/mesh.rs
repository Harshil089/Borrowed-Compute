//! The Mesh model as the Agent page's brain: when a pipeline fails (a device went to sleep
//! or left the network), the devices are looked for again and the model restarted on those
//! that answer, as the OpenAI endpoint does (`serve.rs`).

use std::sync::Arc;

use anyhow::{Context, Result};
use bc_infer::Tokenizer;
use bc_mesh::llm::{Cached, Stats};
use futures_util::future::BoxFuture;

use super::Brain;
use crate::mesh::Session;
use crate::serve::Targets;

pub struct MeshBrain {
    pub session: Arc<Session>,
    /// The devices to look for again. It fails once the model has been stopped, which
    /// must not start it again.
    pub targets: Targets,
}

impl Brain for MeshBrain {
    fn tokenizer(&self) -> &Tokenizer {
        &self.session.llm.tokenizer
    }

    fn context(&self) -> usize {
        self.session.llm.cfg.context
    }

    fn complete<'a>(&'a self, cache: &'a mut Cached, ids: &'a [u32], max: usize, calls: bool, on_text: &'a mut (dyn FnMut(&str) + Send)) -> BoxFuture<'a, Result<(Vec<u32>, Stats)>> {
        let answer = self.session.llm.complete(cache, ids, max, calls, on_text);
        Box::pin(async move { answer.await.map_err(|e| anyhow::anyhow!("the model on your devices failed: {e:#}. Check that they are awake and on the network, then send your message again")) })
    }

    fn choose<'a>(&'a self, cache: &'a mut Cached, ids: &'a [u32], range: [u32; 2]) -> BoxFuture<'a, Result<u32>> {
        self.session.llm.choose(cache, ids, range)
    }

    fn recover<'a>(&'a self, _: &'a anyhow::Error) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move {
            let targets = (self.targets)().await?;
            self.session.recover(targets).await.context("it could not be restarted on your devices, so start it again on the Mesh page")?;
            // Stopped while it restarted: let the new pipelines go.
            if let Err(e) = (self.targets)().await {
                self.session.llm.set_replicas(Vec::new());
                return Err(e);
            }
            Ok(true)
        })
    }
}
