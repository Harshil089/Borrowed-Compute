//! The Mesh model as the Agent page's brain: when a pipeline fails (a device went to sleep
//! or left the network), the devices are looked for again and the model restarted on those
//! that answer, as the OpenAI endpoint does (`serve.rs`).

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use bc_infer::Tokenizer;
use bc_mesh::llm::{Cached, Stats};
use futures_util::future::BoxFuture;

use super::Brain;
use crate::mesh::Session;
use crate::serve::Targets;

pub struct MeshBrain {
    pub session: Arc<Session>,
    /// The devices to look for again.
    pub targets: Targets,
    /// Set once the model is stopped on the Mesh page, which must not start it again.
    pub stopped: Arc<AtomicBool>,
}

/// Restarts the model on the devices `targets` finds, unless it was stopped, before or
/// while it restarted; `let_go` then drops what was started. Only the flag is read after
/// the restart: asking for the devices again would fail a good restart whenever the cloud
/// was briefly out of reach.
async fn restart<F: Future<Output = Result<()>>>(targets: &Targets, stopped: &AtomicBool, recover: impl FnOnce(Vec<(String, iroh::EndpointAddr)>) -> F, let_go: impl FnOnce()) -> Result<()> {
    const STOPPED: &str = "the model was stopped on the Mesh page";
    if stopped.load(Ordering::Relaxed) {
        bail!(STOPPED);
    }
    recover(targets().await?).await.context("it could not be restarted on your devices, so start it again on the Mesh page")?;
    if stopped.load(Ordering::Relaxed) {
        let_go();
        bail!(STOPPED);
    }
    Ok(())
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
            restart(&self.targets, &self.stopped, |targets| self.session.recover(targets), || self.session.llm.set_replicas(Vec::new())).await?;
            Ok(true)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Devices found on the first ask only, as when the cloud drops out right after.
    fn once() -> (Targets, Arc<AtomicUsize>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let targets: Targets = Arc::new(move || {
            let n = count.fetch_add(1, Ordering::Relaxed);
            Box::pin(async move {
                if n > 0 {
                    bail!("the cloud is out of reach");
                }
                Ok(Vec::new())
            })
        });
        (targets, asked)
    }

    #[tokio::test]
    async fn a_restart_stands_without_the_cloud_and_a_stopped_model_stays_stopped() {
        // Stopped: not at all, while it restarted, and before.
        for (before, during) in [(false, false), (false, true), (true, false)] {
            let (targets, asked) = once();
            let stopped = AtomicBool::new(before);
            let (mut started, mut dropped) = (false, false);
            let recover = |_| {
                started = true;
                stopped.fetch_or(during, Ordering::Relaxed);
                async { Ok(()) }
            };
            let done = restart(&targets, &stopped, recover, || dropped = true).await;
            assert_eq!(done.is_ok(), !before && !during);
            assert_eq!((started, dropped, asked.load(Ordering::Relaxed)), (!before, during, usize::from(!before)));
        }
    }
}
