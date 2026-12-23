//! Where a device keeps its secrets: its private key and its cloud session token.
//!
//! The apps and CLIs call [`use_keychain`] at startup, which puts secrets in the OS
//! keychain (macOS Keychain, Windows Credential Manager) instead of files. A secret
//! still in its old file moves into the keychain on first read and the file is deleted.
//! With no keychain to use, secrets stay in files readable only by their owner. When the
//! keychain holds a secret but access to it is refused, reading it is an error: taking it
//! for missing would make a new device key and lose this device's pairings.
//!
//! Libraries and tests leave the keychain off and use files only, so test runs never
//! touch the developer's real keychain.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use anyhow::{Context, Result};

/// Keychain service name shared by all entries.
const SERVICE: &str = "dev.borrowedcompute";

static KEYCHAIN: AtomicBool = AtomicBool::new(false);

/// Stores secrets in the OS keychain from now on. Call once at program start.
pub fn use_keychain() {
    KEYCHAIN.store(true, Ordering::Relaxed);
}

/// A secret is identified by its file, which also names its keychain entry: the same
/// file always means the same entry, and different homes (the Mac agent, the CLI, test
/// folders) never share one.
fn entry(path: &Path) -> Option<keyring::Entry> {
    if !KEYCHAIN.load(Ordering::Relaxed) {
        return None;
    }
    keyring::Entry::new(SERVICE, &path.to_string_lossy()).ok()
}

/// Secrets this program already read from the keychain; `None` is one it was refused.
/// macOS asks for the login password on every read by a build it has not been told to
/// trust, and each update is a new build to it, so a secret is asked for once a launch.
static KNOWN: Mutex<BTreeMap<PathBuf, Option<Vec<u8>>>> = Mutex::new(BTreeMap::new());

/// Windows never asks, and there the app shares its home with `bc`: it reads the store
/// each time, so a sign-in or sign-out in one shows in the other.
const REMEMBER: bool = cfg!(target_os = "macos");

/// Reads the secret stored for `path`, moving it from the file into the keychain when
/// the keychain is on. `None` means there is none; an error means there is one that could
/// not be read, so the caller must not replace it.
pub fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    let Some(entry) = entry(path) else { return Ok(std::fs::read(path).ok()) };
    // Held while the keychain asks, so reads at the same moment wait for one answer.
    let mut known = KNOWN.lock().unwrap();
    let secret = match known.get(path) {
        Some(secret) => secret.clone(),
        None => {
            let secret = match entry.get_secret() {
                Ok(secret) => Some(secret),
                Err(e @ keyring::Error::PlatformFailure(_)) => {
                    eprintln!("the keychain did not give {}: {e}", path.display());
                    std::fs::read(path).ok()
                }
                // Not in the keychain, or no keychain at all.
                Err(_) => match from_file(&entry, path) {
                    Some(secret) => Some(secret),
                    None => return Ok(None),
                },
            };
            if REMEMBER {
                known.insert(path.to_path_buf(), secret.clone());
            }
            secret
        }
    };
    secret.map(Some).with_context(|| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        format!("the keychain did not give Borrowed Compute access to its {name}; quit, open it again and choose Always Allow")
    })
}

/// The secret in its old file, moved into the keychain when that works.
fn from_file(entry: &keyring::Entry, path: &Path) -> Option<Vec<u8>> {
    let secret = std::fs::read(path).ok()?;
    // Delete the file only once the keychain has a verified copy.
    if entry.set_secret(&secret).is_ok() && entry.get_secret().ok().as_deref() == Some(&secret[..]) {
        let _ = std::fs::remove_file(path);
    }
    Some(secret)
}

/// Stores `secret` for `path`: in the keychain when it is on and works, else in an
/// owner-only file.
pub fn write(path: &Path, secret: &[u8]) -> Result<()> {
    let Some(entry) = entry(path) else { return write_file(path, secret) };
    let mut known = KNOWN.lock().unwrap();
    if entry.set_secret(secret).is_ok() {
        let _ = std::fs::remove_file(path);
    } else {
        write_file(path, secret)?;
    }
    if REMEMBER {
        known.insert(path.to_path_buf(), Some(secret.to_vec()));
    }
    Ok(())
}

/// Removes the secret for `path` from both the keychain and the file.
pub fn delete(path: &Path) {
    if let Some(entry) = entry(path) {
        let mut known = KNOWN.lock().unwrap();
        let _ = entry.delete_credential();
        known.remove(path);
    }
    let _ = std::fs::remove_file(path);
}

fn write_file(path: &Path, secret: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).with_context(|| format!("writing {}", path.display()))?;
    std::io::Write::write_all(&mut file, secret)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_without_keychain() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("session");
        assert_eq!(read(&path).unwrap(), None);
        write(&path, b"bcs_123").unwrap();
        assert_eq!(read(&path).unwrap().as_deref(), Some(&b"bcs_123"[..]));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "owner-only file");
        }
        delete(&path);
        assert_eq!(read(&path).unwrap(), None);
    }
}
