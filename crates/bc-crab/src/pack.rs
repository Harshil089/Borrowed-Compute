//! The model's files: one compressed archive, downloaded on first use. The SHA-256 of
//! each file in it is fixed in the source, so only what this build was tested with is run.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// The model this version runs. The release workflow publishes it from the
/// `crab-weights-v2` branch.
pub const PACK: Pack = Pack {
    version: "v2",
    url: "https://github.com/Harshil089/Borrowed-Compute-releases/releases/download/crab-model-v2/crab-model-v2.tar.zst",
    files: &[
        ("model.onnx", "412f7699ad6709733e174996c6be3a4c94fa0fb7c06a03b8f75fe5d0b843d760"),
        ("tokenizer.json", "1856c502772b55bb5c454079dbc67eeed25f88f6f13a8ee3368c6166cee07dc0"),
        ("labels.json", "6613fb0172e266151a2b5ecef92edabd7317b556535abc90a094f80890b8d079"),
    ],
};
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
    /// What the archive holds, by name and SHA-256; nothing else is written out of it.
    pub files: &'static [(&'static str, &'static str)],
}

impl Pack {
    pub fn dir(&self, home: &Path) -> PathBuf {
        home.join("crab").join(self.version)
    }

    /// Whether the files are here. They are only put there whole and checked.
    pub fn installed(&self, home: &Path) -> bool {
        self.files.iter().all(|(f, _)| self.dir(home).join(f).is_file())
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
        let mut done = 0u64;
        while let Some(chunk) = tokio::time::timeout(STALL, response.chunk()).await.context("the download stopped")?? {
            done += chunk.len() as u64;
            ensure!(done <= MAX_ARCHIVE, "the download is far larger than the model");
            file.write_all(&chunk).await?;
            progress(done, total);
        }
        file.flush().await?;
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
            let (name, _) = self.files.iter().find(|(f, _)| path == Path::new(f)).with_context(|| format!("unexpected file {} in the model", path.display()))?;
            written += std::io::copy(&mut entry.take(MAX_UNPACKED), &mut std::fs::File::create(staging.join(name))?)?;
            ensure!(written <= MAX_UNPACKED, "the model unpacks far larger than it should");
        }
        for (name, sha256) in self.files {
            let mut hash = Sha256::new();
            std::io::copy(&mut std::fs::File::open(staging.join(name)).context("the model is missing a file")?, &mut hash)?;
            ensure!(hex::encode(hash.finalize()) == *sha256, "{name} is not what this version expects");
        }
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

    /// Serves `body` once on this computer and returns a pack naming it, expecting files
    /// "a" and "b" that each hold `content`.
    async fn serve(body: Vec<u8>, content: &str) -> Pack {
        let sha: &'static str = hex::encode(Sha256::digest(content)).leak();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/crab.tar.zst", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = s.read(&mut [0; 4096]).await;
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = s.write_all(head.as_bytes()).await;
            let _ = s.write_all(&body).await;
        });
        Pack { version: "t", url: url.leak(), files: vec![("a", sha), ("b", sha)].leak() }
    }

    #[tokio::test]
    async fn installs_what_matches() {
        let home = tempfile::tempdir().unwrap();
        let pack = serve(archive(&["a", "b"]), "ok").await;
        pack.fetch(home.path(), |_, _| {}).await.unwrap();
        assert!(pack.installed(home.path()));
        assert!(!home.path().join("crab/t.part").exists());
    }

    #[tokio::test]
    async fn refuses_wrong_missing_and_strange_files() {
        let home = tempfile::tempdir().unwrap();
        for (names, content) in [(&["a", "b"][..], "other"), (&["a"][..], "ok"), (&["a", "b", "c"][..], "ok")] {
            let pack = serve(archive(names), content).await;
            assert!(pack.fetch(home.path(), |_, _| {}).await.is_err(), "{names:?}");
            assert!(!pack.installed(home.path()));
        }
    }
}
