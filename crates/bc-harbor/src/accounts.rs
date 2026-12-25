//! The account pool (PART 8): role-labelled accounts with TTL leases, session-death
//! detection, re-auth, and a state-drift alert.
//!
//! A probe that needs a session leases one account of its role; the lease expires with
//! the TTL, a dead session is flagged and re-authed (or the lease is dropped), and a
//! reuse whose observed state differs from the leased state raises an alert instead of
//! a silent false pass. The fixture lives at `tests/harbor/accounts.toml`.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::error::{Error, Result};

/// One account entry in the toml.
#[derive(Debug, Clone, Deserialize)]
pub struct Entry {
    /// The role label: `anonymous`, `user`, `admin`, …
    pub role: String,
    /// The login name.
    pub username: String,
    /// The password (or token) — the fixture's secret, never the target's.
    pub password: String,
    /// Lease time-to-live in seconds; default 3600.
    #[serde(default = "default_ttl")]
    pub ttl_secs: u64,
    /// The state the account should be in at lease time; empty means unrecorded.
    #[serde(default)]
    pub state: String,
}

fn default_ttl() -> u64 {
    3600
}

/// The parsed `accounts.toml`.
#[derive(Debug, Clone, Deserialize)]
pub struct AccountFile {
    /// The entries.
    pub account: Vec<Entry>,
}

/// A live lease: which account, when it expires, and whether its session died.
#[derive(Debug, Clone)]
struct Lease {
    index: usize,
    expires: Instant,
    dead: bool,
    state: String,
}

/// The pool: entries plus the leases handed out.
#[derive(Debug, Clone)]
pub struct Pool {
    entries: Vec<Entry>,
    leases: HashMap<String, Lease>,
    now: Instant,
}

impl Pool {
    /// Loads the pool from an `accounts.toml` file.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path).map_err(|e| Error::data("accounts", format!("{}: {e}", path.display())))?;
        let file: AccountFile = toml::from_str(&raw).map_err(|e| Error::data("accounts", e.to_string()))?;
        Ok(Self { entries: file.account, leases: HashMap::new(), now: Instant::now() })
    }

    /// Builds a pool in memory (for tests and the CLI's fixture path).
    pub fn from_entries(entries: Vec<Entry>) -> Self {
        Self { entries, leases: HashMap::new(), now: Instant::now() }
    }

    /// The roles present, in first-seen order.
    pub fn roles(&self) -> Vec<String> {
        let mut roles: Vec<String> = Vec::new();
        for e in &self.entries {
            if !roles.contains(&e.role) {
                roles.push(e.role.clone());
            }
        }
        roles
    }

    /// How many accounts carry `role`.
    pub fn count(&self, role: &str) -> usize {
        self.entries.iter().filter(|e| e.role == role).count()
    }

    /// Leases the first free account of `role`. An unknown role or an exhausted role is
    /// an error — a probe never silently drops to the anonymous account.
    pub fn lease(&mut self, role: &str) -> Result<String> {
        let candidates: Vec<usize> = self.entries.iter().enumerate().filter(|(_, e)| e.role == role).map(|(i, _)| i).collect();
        if candidates.is_empty() {
            return Err(Error::data("accounts", format!("no account carries role {role:?}")));
        }
        for i in candidates {
            let free = self
                .leases
                .iter()
                .all(|(_, l)| l.index != i || l.expires <= self.now);
            if free {
                let e = &self.entries[i];
                let key = format!("{}@{}", e.role, e.username);
                self.leases.insert(
                    key.clone(),
                    Lease { index: i, expires: self.now + Duration::from_secs(e.ttl_secs), dead: false, state: e.state.clone() },
                );
                return Ok(key);
            }
        }
        Err(Error::data("accounts", format!("every {role:?} account is leased")))
    }

    /// Releases a lease.
    pub fn release(&mut self, key: &str) {
        self.leases.remove(key);
    }

    /// The account a lease points at.
    pub fn account_of(&self, key: &str) -> Result<&Entry> {
        let l = self.leases.get(key).ok_or_else(|| Error::data("accounts", format!("no lease {key:?}")))?;
        Ok(&self.entries[l.index])
    }

    /// True when the lease has expired and can be re-leased.
    pub fn expired(&self, key: &str) -> bool {
        self.leases.get(key).is_some_and(|l| l.expires <= self.now)
    }

    /// Flags a lease's session as dead (the server said so, or a probe observed it).
    pub fn kill(&mut self, key: &str) -> Result<()> {
        self.leases.get_mut(key).ok_or_else(|| Error::data("accounts", format!("no lease {key:?}")))?.dead = true;
        Ok(())
    }

    /// True when the lease's session is known dead.
    pub fn session_dead(&self, key: &str) -> bool {
        self.leases.get(key).is_some_and(|l| l.dead)
    }

    /// Re-auths a dead lease: the session is rebuilt (the password re-run), the death
    /// flag clears and the TTL restarts. Re-authing a live lease is a no-op refresh.
    pub fn reauth(&mut self, key: &str) -> Result<()> {
        let l = self.leases.get_mut(key).ok_or_else(|| Error::data("accounts", format!("no lease {key:?}")))?;
        let e = &self.entries[l.index];
        l.dead = false;
        l.expires = self.now + Duration::from_secs(e.ttl_secs);
        Ok(())
    }

    /// The state-drift alert (PART 8): compares the observed state against the state
    /// recorded at lease time and returns the alert text on a mismatch. An unrecorded
    /// state (empty on either side) never alerts.
    pub fn drift(&self, key: &str, observed: &str) -> Option<String> {
        let l = self.leases.get(key)?;
        if l.state.is_empty() || observed.is_empty() || l.state == observed {
            return None;
        }
        Some(format!("{} drifted: leased as {:?}, observed {:?}", self.account_of(key).map(|e| e.username.as_str()).unwrap_or("?"), l.state, observed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Pool {
        Pool::load(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/harbor/accounts.toml"))).unwrap()
    }

    #[test]
    fn roles_and_counts_parse() {
        let pool = fixture();
        assert_eq!(pool.roles(), vec!["anonymous", "user", "admin"]);
        assert_eq!(pool.count("user"), 2);
        assert_eq!(pool.count("admin"), 2);
        assert_eq!(pool.count("anonymous"), 1);
    }

    #[test]
    fn leases_are_role_bound_and_exclusive() {
        let mut pool = fixture();
        let key = pool.lease("user").unwrap();
        assert_eq!(key, "user@alice");
        assert!(pool.account_of(&key).is_ok());
        // The second lease takes the other account; a third finds the role exhausted.
        let key2 = pool.lease("user").unwrap();
        assert_eq!(key2, "user@bob");
        assert!(pool.lease("user").is_err());
        // An unknown role errors rather than falling back.
        assert!(pool.lease("root").is_err());
        pool.release(&key);
        pool.release(&key2);
        assert!(pool.lease("user").is_ok());
    }

    #[test]
    fn session_death_and_reauth() {
        let mut pool = fixture();
        let key = pool.lease("admin").unwrap();
        assert!(!pool.session_dead(&key));
        pool.kill(&key).unwrap();
        assert!(pool.session_dead(&key));
        pool.reauth(&key).unwrap();
        assert!(!pool.session_dead(&key));
        // Killing a missing lease errors.
        assert!(pool.kill("nope@nope").is_err());
    }

    #[test]
    fn ttl_expiry_frees_the_account() {
        let mut pool = Pool::from_entries(vec![
            Entry { role: "user".into(), username: "u1".into(), password: "p".into(), ttl_secs: 0, state: String::new() },
        ]);
        let key = pool.lease("user").unwrap();
        assert!(pool.expired(&key), "a zero TTL expires immediately");
        // An expired lease no longer blocks a re-lease of the same account.
        assert!(pool.lease("user").is_ok());
    }

    #[test]
    fn state_drift_alerts() {
        let mut pool = fixture();
        let key = pool.lease("admin").unwrap();
        assert!(pool.drift(&key, "panel:quiet").is_none(), "same state, no alert");
        let alert = pool.drift(&key, "panel:noisy").expect("drift alerts");
        assert!(alert.contains("root"), "alert names the account: {alert}");
        // An unrecorded state never alerts.
        let anon = pool.lease("anonymous").unwrap();
        assert!(pool.drift(&anon, "anything").is_none());
    }
}