//! Cassettes: the ordered record of every exchange a job made, and replay of it.
//!
//! Each job writes `<evidence root>/cassettes/<job id>.jsonl`: one JSON object per
//! exchange with the pinned fingerprint profile, the redacted request bytes, the response
//! bytes and the timings. `sidle harbor replay <job>` re-executes byte-exact with the network
//! down; the oracle unit tests all run on cassettes, which is the regression net against
//! the harness's own false positives.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// One recorded exchange.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    /// The fingerprint profile pinned for the job (reused on every retry).
    pub profile: String,
    /// The request as sent, after redaction.
    pub request: String,
    /// The response as received, after redaction.
    pub response: String,
    /// Wall milliseconds.
    pub wall_ms: u64,
}

/// The cassette of one job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cassette {
    /// The job id.
    pub job: String,
    /// Exchanges in order.
    pub entries: Vec<Entry>,
}

impl Cassette {
    /// Writes the cassette as JSON lines next to the job id, overwriting any previous
    /// run's cassette for the same id (the CAS holds the immutable artifacts; the
    /// cassette is the run's replay script).
    pub fn write(&self, dir: &Path) -> Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("{}.jsonl", self.job));
        let mut text = String::new();
        for entry in &self.entries {
            text.push_str(&serde_json::to_string(entry).map_err(|e| Error::Evidence(e.to_string()))?);
            text.push('\n');
        }
        std::fs::write(&path, text)?;
        Ok(path)
    }

    /// Reads a cassette back.
    pub fn read(dir: &Path, job: &str) -> Result<Self> {
        let path = dir.join(format!("{job}.jsonl"));
        let text = std::fs::read_to_string(&path).map_err(|e| Error::Evidence(format!("{}: {e}", path.display())))?;
        let entries: std::result::Result<Vec<Entry>, _> = text.lines().map(serde_json::from_str).collect();
        Ok(Self { job: job.to_string(), entries: entries.map_err(|e| Error::Evidence(e.to_string()))? })
    }

    /// Replays the cassette through `run`, which must not touch the network: each entry's
    /// response is handed back in order. Any deviation (a different count, a different
    /// body) is an error, so a cassette replay is byte-exact or it fails loudly.
    pub async fn replay<F>(&self, mut run: F) -> Result<()>
    where
        F: std::ops::FnMut(usize, &Entry) -> std::future::Ready<Result<String>>,
    {
        for (i, entry) in self.entries.iter().enumerate() {
            let actual = run(i, entry).await?;
            if actual != entry.response {
                return Err(Error::Evidence(format!(
                    "replay of {} entry {i} diverged: expected {:?}, got {:?}",
                    self.job,
                    clip(&entry.response),
                    clip(&actual)
                )));
            }
        }
        Ok(())
    }
}

fn clip(text: &str) -> String {
    if text.len() > 120 { format!("{}…", &text[..120]) } else { text.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn write_read_replay_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let cassette = Cassette {
            job: "job1".into(),
            entries: vec![
                Entry { profile: "chrome".into(), request: "GET /a HTTP/1.1".into(), response: "HTTP/1.1 200 OK".into(), wall_ms: 3 },
                Entry { profile: "chrome".into(), request: "GET /b HTTP/1.1".into(), response: "HTTP/1.1 404".into(), wall_ms: 2 },
            ],
        };
        cassette.write(dir.path()).unwrap();
        let read = Cassette::read(dir.path(), "job1").unwrap();
        assert_eq!(read.entries.len(), 2);
        // Byte-exact replay: the recorded response is returned, so it passes.
        read
            .replay(|_i, entry| std::future::ready(Ok(entry.response.clone())))
            .await
            .unwrap();
        // A divergent replay fails loudly.
        let err = read.replay(|_i, _entry| std::future::ready(Ok("different".into()))).await.unwrap_err();
        assert!(err.to_string().contains("diverged"));
    }
}