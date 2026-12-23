//! How secrets are read with the keychain on, against a stand-in keychain that counts the
//! reads and can refuse them. Its own test program, because both switches are process-wide.

use std::any::Any;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::Mutex;

use keyring::credential::{Credential, CredentialApi, CredentialBuilderApi};
use keyring::{Error, Result};

static STORE: Mutex<BTreeMap<String, Vec<u8>>> = Mutex::new(BTreeMap::new());
static READS: AtomicUsize = AtomicUsize::new(0);
static REFUSE: AtomicBool = AtomicBool::new(false);

struct Item(String);

fn allowed() -> Result<()> {
    if REFUSE.load(SeqCst) {
        return Err(Error::PlatformFailure("User canceled the operation.".into()));
    }
    Ok(())
}

impl CredentialApi for Item {
    fn set_secret(&self, secret: &[u8]) -> Result<()> {
        allowed()?;
        STORE.lock().unwrap().insert(self.0.clone(), secret.to_vec());
        Ok(())
    }
    fn get_secret(&self) -> Result<Vec<u8>> {
        let found = STORE.lock().unwrap().get(&self.0).cloned().ok_or(Error::NoEntry)?;
        READS.fetch_add(1, SeqCst);
        // Long enough for reads started together to overlap, as with a prompt on screen.
        std::thread::sleep(std::time::Duration::from_millis(50));
        allowed()?;
        Ok(found)
    }
    fn delete_credential(&self) -> Result<()> {
        STORE.lock().unwrap().remove(&self.0).map(drop).ok_or(Error::NoEntry)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Items;

impl CredentialBuilderApi for Items {
    fn build(&self, _: Option<&str>, _: &str, user: &str) -> Result<Box<Credential>> {
        Ok(Box::new(Item(user.into())))
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Puts a secret in the keychain behind the program's back, as an earlier launch did.
fn stored_before(path: &Path, secret: &[u8]) {
    STORE.lock().unwrap().insert(path.to_string_lossy().into(), secret.to_vec());
}

fn read(path: &Path) -> Option<Vec<u8>> {
    bc_secrets::read(path).unwrap()
}

#[test]
fn a_secret_is_asked_for_once_and_never_lost_to_a_refusal() {
    keyring::set_default_credential_builder(Box::new(Items));
    bc_secrets::use_keychain();
    let dir = tempfile::tempdir().unwrap();
    // Only a Mac asks the person, so only there is a read remembered.
    let asked = |reads: usize| if cfg!(target_os = "macos") { 1 } else { reads };

    let session = dir.path().join("session");
    assert_eq!(read(&session), None, "signed out");
    stored_before(&session, b"one");
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| assert_eq!(read(&session).unwrap(), b"one"));
        }
    });
    assert_eq!(READS.load(SeqCst), asked(8));

    // Signing in again and out shows at once.
    bc_secrets::write(&session, b"two").unwrap();
    assert_eq!(read(&session).unwrap(), b"two");
    bc_secrets::delete(&session);
    assert_eq!(read(&session), None);

    // Refused: an error, never "no key", and the stored key stays as it was.
    let key = dir.path().join("device.key");
    stored_before(&key, b"key");
    REFUSE.store(true, SeqCst);
    READS.store(0, SeqCst);
    for _ in 0..3 {
        let e = bc_secrets::read(&key).unwrap_err().to_string();
        assert!(e.contains("device.key") && e.contains("Always Allow"), "{e}");
    }
    assert_eq!(READS.load(SeqCst), asked(3));
    assert!(!key.exists());
    assert_eq!(STORE.lock().unwrap()[&*key.to_string_lossy()], b"key");
    REFUSE.store(false, SeqCst);

    // A secret still in its old file moves into the keychain.
    let old = dir.path().join("old");
    std::fs::write(&old, b"file").unwrap();
    assert_eq!(read(&old).unwrap(), b"file");
    assert!(!old.exists());
    assert_eq!(read(&old).unwrap(), b"file");
}
