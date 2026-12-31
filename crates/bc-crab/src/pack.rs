//! The model's files: one compressed archive, downloaded on first use. Its address and
//! SHA-256 are fixed in the source, so only the file this build was tested with is run.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// What the archive holds, and nothing else is written out of it.
pub const FILES: [&str; 3] = ["model.onnx", "tokenizer.json", "labels.json"];
/// More than the archive or its files could be; anything longer is not them.
const MAX_ARCHIVE: u64 = 64 << 20;
const MAX_UNPACKED: u64 = 160 << 20;
/// How long a download may send nothing before it is given up.
const STALL: Duration = Duration::from_secs(30);

/// One published model.
#[derive(Debug, Clone, Copy)]
pub struct Pack {
    /// Names its folder, so a new model never mixes with an old one.
    pub version: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
}

impl Pack {
    pub fn dir(&self, home: &Path) -> PathBuf {
        home.join("crab").join(self.version)
    }

    /// Whether the files are here. They are only put there whole and checked.
    pub fn installed(&self, home: &Path) -> bool {
        FILES.iter().all(|f| self.dir(home).join(f).is_file())
    }

    /// Downloads, checks and unpacks the model; `progress` gets the bytes so far and the
    /// total, 0 where the server does not say.
    pub async fn fetch(&self, home: &Path, progress: impl Fn(u64, u64)) -> Result<()> {
        if self.installed(home) {
            return Ok(());
        }
        let root = home.join("crab");
        tokio::fs::create_dir_all(&root).await?;
        let archive = root.join(format!("{}.part", self.version));
        let result = self.download(&archive, progress).await.and_then(|()| self.unpack(&archive, home));
        let _ = tokio::fs::remove_file(&archive).await;
        result
    }

    async fn download(&self, to: &Path, progress: impl Fn(u64, u64)) -> Result<()> {
        let http = reqwest::Client::builder().user_agent("sidle").connect_timeout(STALL).build()?;
        let mut response = tokio::time::timeout(STALL, http.get(self.url).send()).await.context("the server did not answer")??.error_for_status()?;
        let total = response.content_length().unwrap_or(0);
        let mut file = tokio::fs::File::create(to).await?;
        let (mut hash, mut done) = (Sha256::new(), 0u64);
        while let Some(chunk) = tokio::time::timeout(STALL, response.chunk()).await.context("the download stopped")?? {
            done += chunk.len() as u64;
            ensure!(done <= MAX_ARCHIVE, "the download is far larger than the model");
            hash.update(&chunk);
            file.write_all(&chunk).await?;
            progress(done, total);
        }
        file.flush().await?;
        if hex::encode(hash.finalize()) != self.sha256 {
            bail!("the download does not match the model this version expects");
        }
        Ok(())
    }

    fn unpack(&self, archive: &Path, home: &Path) -> Result<()> {
        let dir = self.dir(home);
        let staging = dir.with_extension("new");
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging)?;
        let mut tar = tar::Archive::new(zstd::stream::Decoder::new(std::fs::File::open(archive)?)?);
        let mut written = 0;
        for entry in tar.entries()? {
            let entry = entry?;
            let path = entry.path()?.into_owned();
            let name = FILES.iter().find(|f| path == Path::new(f)).with_context(|| format!("unexpected file {} in the model", path.display()))?;
            written += std::io::copy(&mut entry.take(MAX_UNPACKED), &mut std::fs::File::create(staging.join(name))?)?;
            ensure!(written <= MAX_UNPACKED, "the model unpacks far larger than it should");
        }
        ensure!(FILES.iter().all(|f| staging.join(f).is_file()), "the model is missing a file");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::rename(&staging, &dir)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    fn archive(names: &[&str]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for name in names {
            let mut header = tar::Header::new_gnu();
            header.set_size(2);
            header.set_mode(0o644);
            tar.append_data(&mut header, name, &b"ok"[..]).unwrap();
        }
        zstd::encode_all(&tar.into_inner().unwrap()[..], 1).unwrap()
    }

    /// Serves `body` once on this computer and returns a pack naming it.
    async fn serve(body: Vec<u8>, sha256: Option<&str>) -> Pack {
        let sha = sha256.map(str::to_string).unwrap_or_else(|| hex::encode(Sha256::digest(&body)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/crab.tar.zst", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = s.read(&mut [0; 4096]).await;
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = s.write_all(head.as_bytes()).await;
            let _ = s.write_all(&body).await;
        });
        Pack { version: "t", url: url.leak(), sha256: sha.leak() }
    }

    #[tokio::test]
    async fn installs_what_matches() {
        let home = tempfile::tempdir().unwrap();
        let pack = serve(archive(&FILES), None).await;
        pack.fetch(home.path(), |_, _| {}).await.unwrap();
        assert!(pack.installed(home.path()));
        assert!(!home.path().join("crab/t.part").exists());
    }

    #[tokio::test]
    async fn refuses_a_wrong_checksum_and_strange_files() {
        let home = tempfile::tempdir().unwrap();
        let pack = serve(archive(&FILES), Some(&"0".repeat(64))).await;
        assert!(pack.fetch(home.path(), |_, _| {}).await.is_err());
        let pack = serve(archive(&["model.onnx", "other"]), None).await;
        assert!(pack.fetch(home.path(), |_, _| {}).await.is_err());
        assert!(!pack.installed(home.path()));
    }
}
