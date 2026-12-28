//! The encrypted sidecar (PART 7 §7.5): artifacts that must leave the machine sealed
//! under a local key. The key file is `vault.key` (mode `0600` on Unix); each seal is a
//! blake3 keystream XOR — `blake3::keyed_hash(key, block_index)` per 32-byte block —
//! with the block count prepended so unseal can check the length.
//!
//! This is a seal against casual reading, not a KEM: the threat model is the evidence
//! directory being copied, not a chosen-plaintext adversary.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// The block size of the keystream, in bytes.
const BLOCK: usize = 32;

/// The vault rooted at `root`: `vault.key` holds the key, `*.enc` the seals.
#[derive(Debug, Clone)]
pub struct Vault {
    root: PathBuf,
    key: [u8; 32],
}

impl Vault {
    /// Opens (creating) the vault. The key file is written once, mode `0600` on Unix,
    /// and reused afterwards: seals made earlier stay readable.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
        }
        let key_path = root.join("vault.key");
        let key = if key_path.exists() {
            let raw = std::fs::read(&key_path).map_err(|e| Error::Evidence(format!("{}: {e}", key_path.display())))?;
            if raw.len() != 32 {
                return Err(Error::Evidence(format!("{}: expected 32 bytes, got {}", key_path.display(), raw.len())));
            }
            let mut k = [0u8; 32];
            k.copy_from_slice(&raw);
            k
        } else {
            let mut k = [0u8; 32];
            use rand::RngCore;
            rand::thread_rng().fill_bytes(&mut k);
            std::fs::write(&key_path, &k)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600))?;
            }
            k
        };
        Ok(Self { root, key })
    }

    /// The keystream block for `index`: `blake3::keyed_hash(key, index_le)`.
    fn keystream_block(&self, index: u64) -> [u8; BLOCK] {
        let idx = index.to_le_bytes();
        blake3::keyed_hash(&self.key, &idx).into()
    }

    /// Seals `bytes` under `name` and writes `root/name.enc`, returning the path.
    pub fn seal(&self, name: &str, bytes: &[u8]) -> Result<PathBuf> {
        let blocks = (bytes.len() + BLOCK - 1) / BLOCK;
        let mut out = Vec::with_capacity(8 + bytes.len());
        out.extend_from_slice(&(blocks as u64).to_le_bytes());
        for (i, chunk) in bytes.chunks(BLOCK).enumerate() {
            let ks = self.keystream_block(i as u64);
            for (j, b) in chunk.iter().enumerate() {
                out.push(b ^ ks[j]);
            }
        }
        let path = self.root.join(format!("{name}.enc"));
        std::fs::write(&path, &out).map_err(|e| Error::Evidence(format!("{}: {e}", path.display())))?;
        Ok(path)
    }

    /// Unseals `root/name.enc` back to bytes.
    pub fn unseal(&self, name: &str) -> Result<Vec<u8>> {
        let path = self.root.join(format!("{name}.enc"));
        let raw = std::fs::read(&path).map_err(|e| Error::Evidence(format!("{}: {e}", path.display())))?;
        if raw.len() < 8 {
            return Err(Error::Evidence(format!("{}: short seal", path.display())));
        }
        let blocks = u64::from_le_bytes(raw[..8].try_into().expect("8 bytes"));
        let payload = &raw[8..];
        if payload.len() > blocks as usize * BLOCK {
            return Err(Error::Evidence(format!("{}: seal longer than its block count", path.display())));
        }
        let mut out = Vec::with_capacity(payload.len());
        for (i, chunk) in payload.chunks(BLOCK).enumerate() {
            let ks = self.keystream_block(i as u64);
            for (j, b) in chunk.iter().enumerate() {
                out.push(b ^ ks[j]);
            }
        }
        Ok(out)
    }

    /// The vault's root.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_unseal_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let secret = b"session=abcdef; token=0123456789abcdef".to_vec();
        vault.seal("artifact", &secret).unwrap();
        assert_eq!(vault.unseal("artifact").unwrap(), secret);
        // An empty seal round-trips too.
        vault.seal("empty", b"").unwrap();
        assert_eq!(vault.unseal("empty").unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn the_key_file_is_reused_and_private() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let key_path = dir.path().join("vault.key");
        {
            let vault = Vault::open(dir.path()).unwrap();
            vault.seal("a", b"first").unwrap();
        }
        // Reopening reads the same key: the earlier seal still unseals.
        let vault = Vault::open(dir.path()).unwrap();
        assert_eq!(vault.unseal("a").unwrap(), b"first");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&key_path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "the key file is owner-only");
        }
    }

    #[test]
    fn a_foreign_key_does_not_open() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        vault.seal("a", b"secret-bytes").unwrap();
        // Overwrite the key: the seal no longer unseals to the same bytes.
        let other = [7u8; 32];
        std::fs::write(dir.path().join("vault.key"), &other).unwrap();
        let reopened = Vault::open(dir.path()).unwrap();
        assert_ne!(reopened.unseal("a").unwrap(), b"secret-bytes");
    }
}