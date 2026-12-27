//! Persistence: the job queue and the findings ledger, over sqlx's `Any` driver so one
//! binary speaks SQLite (default, for the harness's own tests) or Postgres (production).
//!
//! The queue is keyed on the job's `dedupe_key`: enqueuing the same canonical job twice
//! is one row, and a completed row hands its stored result back instead of re-running.
//! Findings are append-only; the CAS holds their evidence artifacts.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sqlx::{AnyPool, Row};

use crate::error::{Error, Result};
use crate::finding::{Confirmation, Finding, Hash};
use crate::job::Job;

/// The embedded migrations, applied on [`Store::connect`]. The `sqlx::migrate!` macro reads
/// its directory at compile time and ignores subdirectories, so each flavour gets its own
/// migrator and [`Store::connect`] picks one by URL scheme.
pub const MIGRATOR_SQLITE: sqlx::migrate::Migrator = sqlx::migrate!("./migrations/sqlite");
pub const MIGRATOR_POSTGRES: sqlx::migrate::Migrator = sqlx::migrate!("./migrations/postgres");

/// A job's lifecycle state, stored as text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// Enqueued, not yet dispatched.
    Queued,
    /// A scheduler task holds it.
    Running,
    /// Completed; `result` carries the summary.
    Done,
    /// Failed; `result` carries the error.
    Failed,
}

impl JobStatus {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    fn parse(text: &str) -> Result<Self> {
        match text {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "done" => Ok(Self::Done),
            "failed" => Ok(Self::Failed),
            other => Err(Error::data("job status", format!("unknown status {other:?}"))),
        }
    }
}

/// The queue-side view of a job row.
#[derive(Debug, Clone)]
pub struct JobRow {
    /// The job id.
    pub id: String,
    /// The dedupe key.
    pub dedupe_key: String,
    /// Current status.
    pub status: JobStatus,
    /// The stored result or error, once finished.
    pub result: Option<String>,
}

/// What an enqueue decided: queued fresh, already in flight, or already done.
#[derive(Debug, Clone)]
pub enum Enqueue {
    /// Inserted; the id of the new row.
    Queued(String),
    /// A row with the same dedupe key exists and is not done; its id.
    Duplicate(String),
    /// The row exists and is done; its id and stored result.
    Done(String, String),
}

/// The store: one `Any` pool plus the schema.
#[derive(Debug, Clone)]
pub struct Store {
    pool: AnyPool,
}

impl Store {
    /// Connects eagerly and applies migrations. Use a file-backed SQLite URL in tests:
    /// an in-memory database is per-connection and migrations would not stick. A SQLite
    /// file URL needs `?mode=rwc` — sqlx's sqlite driver does not create the file by
    /// default.
    pub async fn connect(url: &str) -> Result<Self> {
        // The `Any` driver needs its compiled-in drivers registered first; idempotent.
        sqlx::any::install_default_drivers();
        let pool = AnyPool::connect(url).await.map_err(|e| Error::data("store", e.to_string()))?;
        let migrator = if url.starts_with("postgres") { MIGRATOR_POSTGRES } else { MIGRATOR_SQLITE };
        migrator.run(&pool).await.map_err(|e| Error::data("store migrations", e.to_string()))?;
        Ok(Self { pool })
    }

    /// The shared handle, for the scheduler and the gate.
    pub fn arc(self) -> Arc<Self> {
        Arc::new(self)
    }

    /// Encodes a job's canonical params as hex over CBOR, for stable storage.
    fn params_hex(job: &Job) -> Result<String> {
        let mut bytes = Vec::new();
        ciborium::into_writer(&job.params, &mut bytes).map_err(|e| Error::data("job params", e.to_string()))?;
        Ok(hex::encode(bytes))
    }

    /// Decodes stored params back into canonical CBOR bytes.
    pub fn decode_params(hex_text: &str) -> Result<Vec<u8>> {
        hex::decode(hex_text).map_err(|e| Error::data("job params", e.to_string()))
    }

    /// Enqueues a job. A duplicate dedupe key inserts nothing and reports what exists;
    /// a done row reports its stored result so the scheduler can skip the run.
    pub async fn enqueue(&self, job: &Job) -> Result<Enqueue> {
        let params_hex = Self::params_hex(job)?;
        let oracle_json = serde_json::to_string(&job.oracle).map_err(|e| Error::data("job oracle", e.to_string()))?;
        let res = sqlx::query(
            "INSERT INTO jobs (id, kind, category, asset_scheme, asset_host, asset_port, asset_fp, \
             params_hex, oracle_json, budget_reqs, budget_bytes, budget_wall_ms, blast, era_from, era_to, \
             attempts, dedupe_key, parent, status, result) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, 'queued', NULL) \
             ON CONFLICT(dedupe_key) DO NOTHING",
        )
        .bind(&job.id)
        .bind(job.kind.slug())
        .bind(&job.category)
        .bind(&job.asset.scheme)
        .bind(&job.asset.host)
        .bind(i64::from(job.asset.port))
        .bind(&job.asset.fingerprint)
        .bind(&params_hex)
        .bind(&oracle_json)
        .bind(i64::try_from(job.budget.reqs).unwrap_or(i64::MAX))
        .bind(i64::try_from(job.budget.bytes).unwrap_or(i64::MAX))
        .bind(i64::try_from(job.budget.wall_ms).unwrap_or(i64::MAX))
        .bind(job.blast.slug())
        .bind(i64::from(job.era.0))
        .bind(i64::from(job.era.1))
        .bind(0)
        .bind(&job.dedupe_key)
        .bind(job.parent.as_deref())
        .execute(&self.pool)
        .await
        .map_err(|e| Error::data("job enqueue", e.to_string()))?;
        let inserted = res.rows_affected() > 0;

        let row = sqlx::query("SELECT id, dedupe_key, status, result FROM jobs WHERE dedupe_key = $1")
            .bind(&job.dedupe_key)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| Error::data("job lookup", e.to_string()))?;
        let id: String = row.try_get("id").map_err(|e| Error::data("job row", e.to_string()))?;
        let status = JobStatus::parse(row.try_get::<String, _>("status").map_err(|e| Error::data("job row", e.to_string()))?.as_str())?;
        let result: Option<String> = row.try_get("result").map_err(|e| Error::data("job row", e.to_string()))?;
        // A fresh insert means this call created the row; a conflict means the row already
        // existed, and its status decides what the caller learns.
        Ok(match status {
            JobStatus::Done if inserted => Enqueue::Queued(id),
            JobStatus::Done => Enqueue::Done(id, result.unwrap_or_default()),
            JobStatus::Queued | JobStatus::Running if inserted => Enqueue::Queued(id),
            JobStatus::Queued | JobStatus::Running => Enqueue::Duplicate(id),
            JobStatus::Failed => Enqueue::Queued(id),
        })
    }

    /// Moves a job to `status`, storing the optional result text.
    pub async fn set_status(&self, id: &str, status: JobStatus, result: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE jobs SET status = $1, result = $2, attempts = attempts + 1 WHERE id = $3")
            .bind(status.as_str())
            .bind(result)
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| Error::data("job status update", e.to_string()))?;
        Ok(())
    }

    /// Fetches one row by id.
    pub async fn job(&self, id: &str) -> Result<Option<JobRow>> {
        let row = sqlx::query("SELECT id, dedupe_key, status, result FROM jobs WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| Error::data("job lookup", e.to_string()))?;
        match row {
            None => Ok(None),
            Some(r) => {
                let data = |e: sqlx::Error| Error::data("job row", e.to_string());
                Ok(Some(JobRow {
                    id: r.try_get("id").map_err(data)?,
                    dedupe_key: r.try_get("dedupe_key").map_err(data)?,
                    status: JobStatus::parse(&r.try_get::<String, _>("status").map_err(data)?)?,
                    result: r.try_get("result").map_err(data)?,
                }))
            }
        }
    }

    /// Appends a finding. The ledger is write-only from the harness's side:
    /// confirmations and the baseline/control artifact hashes are stored as JSON.
    pub async fn record_finding(&self, finding: &Finding) -> Result<()> {
        let confirmations = serde_json::to_string(&finding.confirmations).map_err(|e| Error::data("finding", e.to_string()))?;
        let baseline: Vec<String> = finding.baseline.iter().map(Hash::as_str).map(str::to_string).collect();
        let baseline = serde_json::to_string(&baseline).map_err(|e| Error::data("finding", e.to_string()))?;
        let control: Vec<String> = finding.control.iter().map(Hash::as_str).map(str::to_string).collect();
        let control = serde_json::to_string(&control).map_err(|e| Error::data("finding", e.to_string()))?;
        let composed_of = serde_json::to_string(&finding.composed_of).map_err(|e| Error::data("finding", e.to_string()))?;
        let notes = serde_json::to_string(&finding.notes).map_err(|e| Error::data("finding", e.to_string()))?;
        let created_at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default().to_string();
        sqlx::query("INSERT INTO findings (id, category, asset_fp, confirmations, baseline, control, rung, composed_of_json, notes_json, created_at) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)")
            .bind(&finding.id)
            .bind(&finding.category)
            .bind(&finding.asset_fingerprint)
            .bind(&confirmations)
            .bind(&baseline)
            .bind(&control)
            .bind(finding.rung.as_str())
            .bind(&composed_of)
            .bind(&notes)
            .bind(&created_at)
            .execute(&self.pool)
            .await
            .map_err(|e| Error::data("finding insert", e.to_string()))?;
        Ok(())
    }

    /// Every stored finding, oldest first.
    pub async fn findings(&self) -> Result<Vec<Finding>> {
        let rows = sqlx::query("SELECT id, category, asset_fp, confirmations, baseline, control, rung, composed_of_json, notes_json \
                                FROM findings ORDER BY created_at")
            .fetch_all(&self.pool)
            .await
            .map_err(|e| Error::data("findings", e.to_string()))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            let get = |col: &str| -> Result<String> { row.try_get(col).map_err(|e| Error::data("finding row", e.to_string())) };
            let confirmations: Vec<Confirmation> = serde_json::from_str(&get("confirmations")?).map_err(|e| Error::data("finding row", e.to_string()))?;
            let baseline: Vec<String> = serde_json::from_str(&get("baseline")?).map_err(|e| Error::data("finding row", e.to_string()))?;
            let control: Vec<String> = serde_json::from_str(&get("control")?).map_err(|e| Error::data("finding row", e.to_string()))?;
            let baseline = baseline.iter().map(|h| Hash::new(h.clone())).collect::<Result<Vec<_>>>()?;
            let control = control.iter().map(|h| Hash::new(h.clone())).collect::<Result<Vec<_>>>()?;
            let rung: crate::ladder::Rung = get("rung")?.parse().map_err(|e: String| Error::data("finding row", e))?;
            let composed_of: Vec<String> = serde_json::from_str(&get("composed_of_json")?).map_err(|e| Error::data("finding row", e.to_string()))?;
            let notes: Vec<String> = serde_json::from_str(&get("notes_json")?).map_err(|e| Error::data("finding row", e.to_string()))?;
            out.push(Finding { id: get("id")?, category: get("category")?, asset_fingerprint: get("asset_fp")?, confirmations, baseline, control, rung, composed_of, notes, primitive: None, derived_from: Vec::new() });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finding::Hash;
    use crate::job::{AssetRef, Budget, Job, JobKind};
    use crate::oracle::{Family, OracleSpec, Signal, Strength};
    use crate::policy::Blast;

    async fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite:{}?mode=rwc", dir.path().join("store.db").display());
        // The directory must outlive the pool: sqlite opens connections lazily, and a
        // dropped TempDir would make later connections fail with CANTOPEN.
        (dir, Store::connect(&url).await.unwrap())
    }

    fn params(text: &str) -> ciborium::Value {
        ciborium::Value::Text(text.into())
    }

    fn job(needle: &str) -> Job {
        Job::plan(
            JobKind::InjectProbe,
            "sqli",
            &AssetRef::new("https", "app.example.com", 443),
            params(needle),
            vec![OracleSpec::new(Family::Injection, Strength::Strong, Signal::BodyContains { needle: "seeded".into() }, "echo")],
            Budget::default(),
            Blast::R0,
            (2020, 2026),
            None,
        )
    }

    #[tokio::test]
    async fn enqueue_dedupes_and_reports_done() {
        let (_dir, store) = store().await;
        let job_a = job("a");
        match store.enqueue(&job_a).await.unwrap() {
            Enqueue::Queued(id) => assert_eq!(id, job_a.id),
            other => panic!("expected queued, got {other:?}"),
        }
        // Same canonical job again: duplicate, not a second row.
        match store.enqueue(&job_a).await.unwrap() {
            Enqueue::Duplicate(id) => assert_eq!(id, job_a.id),
            other => panic!("expected duplicate, got {other:?}"),
        }
        // Complete it; a third enqueue reports the stored result instead of re-running.
        store.set_status(&job_a.id, JobStatus::Done, Some("1 confirmation")).await.unwrap();
        match store.enqueue(&job_a).await.unwrap() {
            Enqueue::Done(id, result) => {
                assert_eq!(id, job_a.id);
                assert_eq!(result, "1 confirmation");
            }
            other => panic!("expected done, got {other:?}"),
        }
        // A mutated job (different params) is a different dedupe key: queued fresh.
        assert!(matches!(store.enqueue(&job("b")).await.unwrap(), Enqueue::Queued(_)));
    }

    #[tokio::test]
    async fn findings_round_trip() {
        let (_dir, store) = store().await;
        let hash = |n: u8| Hash::new(format!("{n:0>64}")).unwrap();
        let finding = Finding {
            id: "f1".into(),
            category: "sqli".into(),
            asset_fingerprint: "aabbccdd".into(),
            confirmations: vec![crate::finding::Confirmation {
                family: Family::Injection,
                strength: Strength::Strong,
                probe: "error-echo".into(),
                evidence: vec![hash(1)],
            }],
            baseline: vec![hash(2)],
            control: vec![hash(3)],
            notes: vec!["example.com resolved out of scope (allowed)".into()],
            ..Finding::default()
        };
        store.record_finding(&finding).await.unwrap();
        let all = store.findings().await.unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].confirmations[0].probe, "error-echo");
        assert_eq!(all[0].baseline, vec![hash(2)]);
        assert_eq!(all[0].control, vec![hash(3)]);
        assert_eq!(all[0].rung, crate::ladder::Rung::Confirm);
        // PART 8: the out-of-scope notes travel with the row.
        assert_eq!(all[0].notes, vec!["example.com resolved out of scope (allowed)".to_string()]);
    }

    #[tokio::test]
    async fn params_hex_is_stable() {
        let job = job("a");
        let hex = Store::params_hex(&job).unwrap();
        let decoded = Store::decode_params(&hex).unwrap();
        let mut again = Vec::new();
        ciborium::into_writer(&job.params, &mut again).unwrap();
        assert_eq!(decoded, again);
    }
}