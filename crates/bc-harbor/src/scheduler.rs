//! The scheduler: enqueue with dedupe, a concurrency cap, and the HALTED gate.
//!
//! `enqueue` collapses duplicates through the store's `dedupe_key` (PART 0 §0.4): a done
//! row returns its stored result at zero request cost. `run` holds one semaphore permit
//! per job, checks the HALTED file before dispatch, and records the outcome — so halting
//! mid-run drains cleanly and nothing new starts.

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::Semaphore;

use crate::error::{Error, Result};
use crate::job::Job;
use crate::store::{Enqueue, JobStatus, Store};

/// What an enqueue decided, mirroring [`Enqueue`] but owned and scheduler-shaped.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// New job queued; its id.
    Queued(String),
    /// Already queued or running; the existing id.
    Duplicate(String),
    /// Already ran to completion; the id and the stored result.
    Done(String, String),
}

/// What a run decided.
#[derive(Debug)]
pub enum RunOutcome {
    /// Ran to completion; the executor's summary text.
    Done(String),
    /// The HALTED file existed at dispatch time; nothing was sent.
    Halted,
    /// The executor failed; the error text.
    Failed(String),
}

/// The scheduler: one store, one concurrency semaphore, one HALTED file.
#[derive(Debug, Clone)]
pub struct Scheduler {
    store: Arc<Store>,
    permits: Arc<Semaphore>,
    halted: PathBuf,
}

impl Scheduler {
    /// A scheduler over `store`, allowing `concurrency` jobs in flight, halting when the
    /// file `halted` exists.
    pub fn new(store: Arc<Store>, concurrency: u32, halted: PathBuf) -> Self {
        let permits = usize::try_from(concurrency).unwrap_or(usize::MAX).max(1);
        Self { store, permits: Arc::new(Semaphore::new(permits)), halted }
    }

    /// The store handle, for status queries outside the run path.
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// Enqueues a job, collapsing duplicates.
    pub async fn enqueue(&self, job: &Job) -> Result<Outcome> {
        match self.store.enqueue(job).await? {
            Enqueue::Queued(id) => Ok(Outcome::Queued(id)),
            Enqueue::Duplicate(id) => Ok(Outcome::Duplicate(id)),
            Enqueue::Done(id, result) => Ok(Outcome::Done(id, result)),
        }
    }

    /// True when the HALTED file exists.
    pub fn is_halted(&self) -> bool {
        self.halted.exists()
    }

    /// Creates the HALTED file: no new job dispatches until `resume`.
    pub fn halt(&self) -> Result<()> {
        std::fs::write(&self.halted, format!("halted\n")).map_err(|e| Error::data("HALTED", e.to_string()))
    }

    /// Removes the HALTED file.
    pub fn resume(&self) -> Result<()> {
        match std::fs::remove_file(&self.halted) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::data("HALTED", e.to_string())),
        }
    }

    /// Runs one job: HALTED check, one permit, status transitions, and the executor call.
    /// The executor returns a summary string on success; errors are recorded, not lost.
    pub async fn run<F, Fut>(&self, job: &Job, executor: F) -> Result<RunOutcome>
    where
        F: FnOnce(Job) -> Fut,
        Fut: std::future::Future<Output = Result<String>>,
    {
        job.validate()?;
        // The row is recorded before dispatch: a halted run still leaves the job queued,
        // and a done row short-circuits the run (its stored result is handed back).
        let outcome = self.store.enqueue(job).await?;
        if self.is_halted() {
            return Ok(RunOutcome::Halted);
        }
        if let Enqueue::Done(_, result) = outcome {
            return Ok(RunOutcome::Done(result));
        }
        let _permit = self.permits.acquire().await.map_err(|e| Error::data("scheduler", e.to_string()))?;
        self.store.set_status(&job.id, JobStatus::Running, None).await?;
        match executor(job.clone()).await {
            Ok(summary) => {
                self.store.set_status(&job.id, JobStatus::Done, Some(&summary)).await?;
                Ok(RunOutcome::Done(summary))
            }
            Err(e) => {
                self.store.set_status(&job.id, JobStatus::Failed, Some(&e.to_string())).await?;
                Ok(RunOutcome::Failed(e.to_string()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::{AssetRef, Budget, Job, JobKind};
    use crate::oracle::{Family, OracleSpec, Signal, Strength};
    use crate::policy::Blast;

    async fn setup() -> (tempfile::TempDir, Scheduler) {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite:{}?mode=rwc", dir.path().join("s.db").display());
        let store = Store::connect(&url).await.unwrap().arc();
        let sched = Scheduler::new(store, 2, dir.path().join("HALTED"));
        (dir, sched)
    }

    fn job() -> Job {
        Job::plan(
            JobKind::InjectProbe,
            "sqli",
            &AssetRef::new("https", "a.example", 443),
            ciborium::Value::Text("p".into()),
            vec![OracleSpec::new(Family::Injection, Strength::Strong, Signal::BodyContains { needle: "n".into() }, "d")],
            Budget::default(),
            Blast::R0,
            (2020, 2026),
            None,
        )
    }

    #[tokio::test]
    async fn enqueue_collapses_duplicates() {
        let (_dir, sched) = setup().await;
        let job = job();
        assert!(matches!(sched.enqueue(&job).await.unwrap(), Outcome::Queued(_)));
        assert!(matches!(sched.enqueue(&job).await.unwrap(), Outcome::Duplicate(_)));
    }

    #[tokio::test]
    async fn halted_blocks_dispatch() {
        let (_dir, sched) = setup().await;
        sched.halt().unwrap();
        assert!(sched.is_halted());
        let job = job();
        let out = sched.run(&job, |_| std::future::ready(Ok("ran".into()))).await.unwrap();
        assert!(matches!(out, RunOutcome::Halted));
        // The row is still queued: nothing ran.
        let row = sched.store().job(&job.id).await.unwrap().unwrap();
        assert_eq!(row.status, JobStatus::Queued);
        sched.resume().unwrap();
        assert!(!sched.is_halted());
    }

    #[tokio::test]
    async fn halt_drains_within_one_job() {
        // A job already in flight completes after `halt`: the HALTED file is checked
        // before dispatch, never mid-job, so the drain is exactly one job.
        let (dir, sched) = setup().await;
        let halt_path = dir.path().join("HALTED");
        let job = job();
        let out = sched
            .run(&job, |_| {
                std::future::ready({
                    std::fs::write(&halt_path, "halted\n").unwrap();
                    Ok("drained".into())
                })
            })
            .await
            .unwrap();
        assert!(matches!(out, RunOutcome::Done(s) if s == "drained"));
        assert!(sched.is_halted());
        let row = sched.store().job(&job.id).await.unwrap().unwrap();
        assert_eq!(row.status, JobStatus::Done);
    }

    #[tokio::test]
    async fn run_records_done_and_failed() {
        let (_dir, sched) = setup().await;
        let j1 = job();
        let out = sched.run(&j1, |_| std::future::ready(Ok("2 confirmations".into()))).await.unwrap();
        assert!(matches!(out, RunOutcome::Done(s) if s == "2 confirmations"));
        let row = sched.store().job(&j1.id).await.unwrap().unwrap();
        assert_eq!(row.status, JobStatus::Done);
        assert_eq!(row.result.as_deref(), Some("2 confirmations"));

        let job2 = {
            let mut j = job();
            j.params = ciborium::Value::Text("q".into());
            j.dedupe_key = crate::job::dedupe_key(j.kind, &j.asset, &j.params);
            j.id = ulid::Ulid::new().to_string();
            j
        };
        let out = sched
            .run(&job2, |_| std::future::ready(Err(Error::transport("replay", "boom"))))
            .await
            .unwrap();
        assert!(matches!(out, RunOutcome::Failed(_)));
        let row = sched.store().job(&job2.id).await.unwrap().unwrap();
        assert_eq!(row.status, JobStatus::Failed);
    }
}