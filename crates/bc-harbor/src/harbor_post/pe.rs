//! Safety classes PE0–PE4 (HARBOR POST PART 3 §3.1): what a command may *touch*, one
//! class per rung, default ceiling PE1. The gate is a decorator on the channel stack:
//! a command above the ceiling is refused before the wire, never truncated after it.
//!
//! | class | meaning | examples |
//! |---|---|---|
//! | PE0 | pure: reads the harness's own state, touches nothing | `echo`, `printf` |
//! | PE1 | read-only on the host | `id`, `cat`, `ls`, `ss` |
//! | PE2 | writes a file the mode created | upload, `tee` to a new path |
//! | PE3 | changes host state | `systemctl restart`, `crontab` |
//! | PE4 | arbitrary: anything, including egress the harness did not list | pipes to `nc` |
//!
//! Conservative choice, recorded: PE2 requires `--allow-write`; PE3 requires
//! `--allow-direct-egress` (state changes carry egress by default); PE4 requires
//! `--allow-arbitrary`. The allowlist of PE1 commands admits the read-only verbs; the
//! never-by-default list is refused outright unless `--allow-arbitrary`.

use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// The default command budget for a post session: 200 commands, separate from the
/// request budget of a scan run.
pub const DEFAULT_COMMAND_BUDGET: u32 = 200;

/// One safety class (PART 3 §3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PeClass {
    /// Pure: touches nothing on the host.
    Pe0,
    /// Read-only on the host. The default ceiling.
    Pe1,
    /// Writes a file the mode created.
    Pe2,
    /// Changes host state.
    Pe3,
    /// Arbitrary, including unlisted egress.
    Pe4,
}

impl PeClass {
    /// Every class, in order.
    pub const ALL: [PeClass; 5] = [PeClass::Pe0, PeClass::Pe1, PeClass::Pe2, PeClass::Pe3, PeClass::Pe4];

    /// The class the operator's flags raise the ceiling to: `--allow-write` lifts to
    /// PE2, `--allow-direct-egress` to PE3, `--allow-arbitrary` to PE4. The ceiling
    /// never falls below PE1.
    #[must_use]
    pub fn ceiling_for(allow_write: bool, allow_direct_egress: bool, allow_arbitrary: bool) -> PeClass {
        if allow_arbitrary {
            PeClass::Pe4
        } else if allow_direct_egress {
            PeClass::Pe3
        } else if allow_write {
            PeClass::Pe2
        } else {
            PeClass::Pe1
        }
    }

    /// Parses `PE0`..`PE4` case-insensitively.
    pub fn parse(text: &str) -> Result<Self> {
        let lower = text.to_lowercase();
        Self::ALL
            .iter()
            .copied()
            .find(|p| p.slug().eq_ignore_ascii_case(&lower))
            .ok_or_else(|| Error::Policy { what: "pe class".into(), blast: text.to_string(), ceiling: "PE0..PE4".into() })
    }

    /// The slug, for logs and the manifest.
    #[must_use]
    pub fn slug(&self) -> &'static str {
        match self {
            Self::Pe0 => "PE0",
            Self::Pe1 => "PE1",
            Self::Pe2 => "PE2",
            Self::Pe3 => "PE3",
            Self::Pe4 => "PE4",
        }
    }
}

impl std::fmt::Display for PeClass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.slug())
    }
}

/// The read-only allowlist: the PE1 verbs the harness may send without
/// `--allow-arbitrary`. Unknown verbs above PE1 are refused; below PE1 (pure echoes)
/// anything passes. `curl`/`wget` are listed: a bounded GET of a declared URL is a
/// read-only fetch, and the ceiling gate still gates the class.
pub const ALLOWLIST: [&str; 31] = [
    "id", "whoami", "groups", "hostname", "uname", "cat", "ls", "find", "ss", "ip", "mount", "env", "pwd", "head", "tail", "grep", "awk", "sed", "cut", "sort", "wc", "tr", "base64", "printf", "echo", "stat", "file", "readlink", "df", "curl", "wget",
];

/// The never-by-default verbs: refused at any class unless `--allow-arbitrary`.
pub const NEVER_BY_DEFAULT: [&str; 6] = ["rm", "systemctl", "apt", "crontab", "docker", "kubectl"];

/// The write verbs a PE2 command may use without `--allow-arbitrary`: PE2 is the write
/// class, so local writes to a path are its expected shape. Anything else above PE1
/// (network verbs, interpreters, package managers) still needs the allowlist or
/// `--allow-arbitrary`. Conservative choice, recorded: the list is verbs, not paths —
/// the path is checked by the stage's own target rules.
pub const WRITE_VERBS: [&str; 8] = ["tee", "cp", "mv", "mkdir", "touch", "ln", "truncate", "dd"];

/// True when the command's first word is in [`ALLOWLIST`].
#[must_use]
pub fn allowlisted(cmd: &str) -> bool {
    let first = cmd.split_whitespace().next().unwrap_or("");
    ALLOWLIST.contains(&first)
}

/// True when the command's first word is in [`NEVER_BY_DEFAULT`].
#[must_use]
pub fn never_by_default(cmd: &str) -> bool {
    let first = cmd.split_whitespace().next().unwrap_or("");
    NEVER_BY_DEFAULT.contains(&first)
}

/// True when the command's first word is a PE2 write verb.
#[must_use]
pub fn write_verb(cmd: &str) -> bool {
    let first = cmd.split_whitespace().next().unwrap_or("");
    WRITE_VERBS.contains(&first)
}

/// The post session's command budget: a plain counter, separate from the scan run's
/// [`HostBudget`](crate::budget::HostBudget). Breach refuses, it never queues.
#[derive(Debug)]
pub struct PostBudget {
    limit: u32,
    used: AtomicU32,
}

impl PostBudget {
    /// A fresh budget with `limit` commands.
    #[must_use]
    pub fn new(limit: u32) -> Self {
        Self { limit, used: AtomicU32::new(0) }
    }

    /// The default budget: [`DEFAULT_COMMAND_BUDGET`] commands.
    #[must_use]
    pub fn default_budget() -> Self {
        Self::new(DEFAULT_COMMAND_BUDGET)
    }

    /// Reserves one command. Breach returns an alertable error and leaves the counter
    /// alone, so the caller sees exactly how many commands fired.
    pub fn try_acquire(&self) -> Result<()> {
        let n = self.used.fetch_add(1, Ordering::Relaxed) + 1;
        if n > self.limit {
            self.used.fetch_sub(1, Ordering::Relaxed);
            tracing::warn!(used = n, limit = self.limit, "post command budget breached");
            return Err(Error::Budget { host: "post".into(), reason: format!("over {0} commands", self.limit) });
        }
        Ok(())
    }

    /// Commands issued so far.
    #[must_use]
    pub fn used(&self) -> u32 {
        self.used.load(Ordering::Relaxed)
    }

    /// The ceiling.
    #[must_use]
    pub fn limit(&self) -> u32 {
        self.limit
    }
}

/// Checks one command against the ceiling, the allowlist and the never list. Pure: the
/// decorator in the channel stack calls this; tests call it directly.
pub fn admits(cmd: &str, pe: PeClass, ceiling: PeClass, allow_arbitrary: bool) -> Result<()> {
    if pe > ceiling {
        return Err(Error::Policy { what: "command".into(), blast: pe.slug().into(), ceiling: ceiling.slug().into() });
    }
    if pe >= PeClass::Pe2 && !allowlisted(cmd) && !allow_arbitrary && !write_verb(cmd) {
        return Err(Error::Policy { what: "command".into(), blast: cmd.split_whitespace().next().unwrap_or("").to_string(), ceiling: "allowlist".into() });
    }
    if !allow_arbitrary && never_by_default(cmd) {
        return Err(Error::Policy { what: "command".into(), blast: cmd.split_whitespace().next().unwrap_or("").to_string(), ceiling: "--allow-arbitrary".into() });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ceiling_flag_ladder() {
        assert_eq!(PeClass::ceiling_for(false, false, false), PeClass::Pe1);
        assert_eq!(PeClass::ceiling_for(true, false, false), PeClass::Pe2);
        assert_eq!(PeClass::ceiling_for(false, true, false), PeClass::Pe3);
        assert_eq!(PeClass::ceiling_for(true, true, true), PeClass::Pe4);
    }

    #[test]
    fn pe2_blocked_at_default_ceiling() {
        // The canonical acceptance check: a PE2 command at the default ceiling fails.
        assert!(admits("tee /tmp/x", PeClass::Pe2, PeClass::Pe1, false).is_err());
        assert!(admits("tee /tmp/x", PeClass::Pe2, PeClass::Pe2, false).is_ok());
        // An unlisted verb above PE1 needs --allow-arbitrary even under a PE2 ceiling.
        assert!(admits("nc host 4444", PeClass::Pe2, PeClass::Pe2, false).is_err());
        assert!(admits("nc host 4444", PeClass::Pe2, PeClass::Pe2, true).is_ok());
    }

    #[test]
    fn never_list_refused_without_arbitrary() {
        assert!(admits("rm /tmp/x", PeClass::Pe4, PeClass::Pe4, false).is_err());
        assert!(admits("rm /tmp/x", PeClass::Pe4, PeClass::Pe4, true).is_ok());
        assert!(admits("systemctl restart x", PeClass::Pe3, PeClass::Pe3, true).is_ok());
    }

    #[test]
    fn allowlist_covers_read_verbs() {
        assert!(allowlisted("id"));
        assert!(allowlisted("cat /etc/passwd"));
        assert!(!allowlisted("tee /tmp/x"));
        assert!(never_by_default("docker ps"));
        assert!(!never_by_default("df -h"));
    }

    #[test]
    fn budget_counts_and_refuses() {
        let b = PostBudget::new(2);
        assert!(b.try_acquire().is_ok());
        assert!(b.try_acquire().is_ok());
        assert!(b.try_acquire().is_err());
        assert_eq!(b.used(), 2);
    }

    #[test]
    fn pe_parse_round_trips() {
        for p in PeClass::ALL {
            assert_eq!(PeClass::parse(p.slug()).unwrap(), p);
        }
        assert!(PeClass::parse("PE9").is_err());
    }
}