//! The child sandbox (PART 3): a temp dir as cwd, `HOME`/`TMPDIR` redirected into
//! it, a scrubbed environment, rlimits on file size and open fds, and bubblewrap
//! where available (`// VERIFY:` at registration; `unshare` and rlimits as the
//! fallback). A host without either degrades the sandbox and says so — the run
//! still happens, the observation records it.

use std::ffi::OsString;
use std::path::Path;
use std::sync::OnceLock;

use std::process::Command;

/// Environment variables a tool child may keep, beyond the ones the layer sets.
/// Everything else (`AWS_*`, `SSH_AUTH_SOCK`, `NPM_TOKEN`, …) is scrubbed: the tool
/// gets no ambient credentials it was not handed.
const ALLOWED: &[&str] = &["PATH", "LANG", "LC_ALL", "LC_CTYPE", "TZ", "SYSTEMROOT", "SYSTEMDRIVE", "COMSPEC", "PATHEXT", "TEMP", "TMP"];

/// Builds the scrubbed environment for a child: the allowlist from the parent plus
/// `HOME` and `TMPDIR` redirected into the sandbox dir.
pub fn scrub_env(parent: &[(OsString, OsString)], sandbox: &Path) -> Vec<(OsString, OsString)> {
    let mut out: Vec<(OsString, OsString)> = parent
        .iter()
        .filter(|(k, _)| k.to_str().map(|k| ALLOWED.contains(&k)).unwrap_or(false))
        .cloned()
        .collect();
    out.push((OsString::from("HOME"), sandbox.into()));
    out.push((OsString::from("TMPDIR"), sandbox.into()));
    out
}

/// True when `bwrap` runs a trivial bind (`// VERIFY:` PART 3). Probed once per
/// process and cached: registration must not pay it per tool.
pub fn bwrap_available() -> bool {
    static CACHE: OnceLock<bool> = OnceLock::new();
    *CACHE.get_or_init(|| {
        Command::new("bwrap")
            .args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "/bin/true"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

/// The wrapped argv: the bubblewrap flags around the original argv, read-only root,
/// the sandbox dir bound writable at the same path, a private `/proc` and `/dev`.
/// Pure — the availability decision lives in [`wrap`], so the wrapped shape is
/// testable on any host, with or without bwrap.
pub fn wrap_argv(cmd_argv: &[OsString], sandbox: &Path) -> Vec<OsString> {
    let mut wrapped: Vec<OsString> = Vec::with_capacity(cmd_argv.len() + 10);
    wrapped.push(OsString::from("bwrap"));
    wrapped.push(OsString::from("--ro-bind"));
    wrapped.push(OsString::from("/"));
    wrapped.push(OsString::from("/"));
    wrapped.push(OsString::from("--bind"));
    wrapped.push(sandbox.into());
    wrapped.push(sandbox.into());
    wrapped.push(OsString::from("--dev"));
    wrapped.push(OsString::from("/dev"));
    wrapped.push(OsString::from("--proc"));
    wrapped.push(OsString::from("/proc"));
    wrapped.push(OsString::from("--die-with-parent"));
    wrapped.extend_from_slice(cmd_argv);
    wrapped
}

/// As [`wrap`], with the availability decided by the caller: tests inject either
/// branch, hosts run [`wrap`].
pub fn wrap_with(cmd_argv: &mut Vec<OsString>, sandbox: &Path, available: bool) -> bool {
    if !available {
        return false;
    }
    *cmd_argv = wrap_argv(cmd_argv, sandbox);
    true
}

/// Wraps a child argv in bubblewrap when available. Returns the argv to spawn plus
/// whether the wrap applied. Without bwrap the argv passes through — the caller
/// records `sandboxed: false` rather than failing (degrade, never break).
pub fn wrap(cmd_argv: &mut Vec<OsString>, sandbox: &Path) -> bool {
    wrap_with(cmd_argv, sandbox, bwrap_available())
}

/// The outcome of the best-effort nftables egress set scoped to the job's targets.
#[derive(Debug, Clone)]
pub enum Egress {
    /// The rules applied (needs root; rare outside a VPS).
    Applied,
    /// Why the egress set could not be applied: recorded, never fatal (PART 3
    /// degradation — the tool still runs, the observation notes the weaker isolation).
    Degraded(String),
}

/// Attempts the nftables egress set for the job's targets (PART 3). Best-effort: a
/// missing `nft`, a missing root or a parse failure all yield
/// [`Egress::Degraded`] with the reason; the caller records it.
pub fn apply_egress(targets: &[String]) -> Egress {
    if targets.is_empty() {
        return Egress::Degraded("no targets to scope".into());
    }
    let mut rules = String::from("table inet harbor_egress {\n  set targets {\n    type ipv4_addr\n    elements = {");
    for t in targets {
        rules.push_str(t);
        rules.push(',');
    }
    rules.push_str(" }\n  }\n}\n");
    // The rules go through a temp file rather than a stdin pipe: `nft -f -` reads
    // the file to EOF before applying, and a pipe would need a writer task.
    let path = std::env::temp_dir().join(format!("harbor-egress-{}.nft", ulid::Ulid::new()));
    if let Err(e) = std::fs::write(&path, &rules) {
        return Egress::Degraded(format!("rules file: {e}"));
    }
    let mut child = Command::new("nft");
    child.args(["-f"]).arg(&path).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
    let out = child.output();
    let _ = std::fs::remove_file(&path);
    match out {
        Ok(o) if o.status.success() => Egress::Applied,
        Ok(o) => Egress::Degraded(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Err(e) => Egress::Degraded(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    /// The wrapped argv's exact shape: bwrap flags around the inner argv, in order,
    /// with the sandbox dir bound writable twice (source and target).
    #[test]
    fn wrapped_argv_shape() {
        let sandbox = Path::new("/tmp/harbor-sandbox");
        let inner: Vec<OsString> = ["nuclei", "-u", "https://x/1"].map(OsString::from).to_vec();
        let wrapped = wrap_argv(&inner, sandbox);
        let want: Vec<OsString> = [
            "bwrap",
            "--ro-bind",
            "/",
            "/",
            "--bind",
            "/tmp/harbor-sandbox",
            "/tmp/harbor-sandbox",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--die-with-parent",
            "nuclei",
            "-u",
            "https://x/1",
        ]
        .map(OsString::from)
        .to_vec();
        assert_eq!(wrapped, want);
        // The inner argv is untouched: the wrap is an outer layer, never a rewrite.
        assert_eq!(inner.len(), 3);
    }

    /// `wrap_with` decides exactly on availability: true wraps in place and reports
    /// it, false passes the argv through untouched (degrade, never break).
    #[test]
    fn wrap_with_follows_availability() {
        let sandbox = Path::new("/tmp/harbor-sandbox");
        let mut wrapped: Vec<OsString> = ["nuclei", "-u", "x"].map(OsString::from).to_vec();
        assert!(wrap_with(&mut wrapped, sandbox, true));
        assert_eq!(wrapped.first().map(|s| s.as_os_str()), Some(OsStr::new("bwrap")));

        let passthrough: Vec<OsString> = ["nuclei", "-u", "x"].map(OsString::from).to_vec();
        let mut untouched = passthrough.clone();
        assert!(!wrap_with(&mut untouched, sandbox, false));
        assert_eq!(untouched, passthrough, "the argv must pass through unchanged");
    }

    /// `wrap` agrees with the cached probe: on a bwrap-less host the argv passes
    /// through and the outcome reports the degradation.
    #[test]
    fn wrap_agrees_with_availability() {
        let sandbox = Path::new("/tmp/harbor-sandbox");
        let mut argv: Vec<OsString> = ["/bin/true"].map(OsString::from).to_vec();
        let before = argv.clone();
        let wrapped = wrap(&mut argv, sandbox);
        assert_eq!(wrapped, bwrap_available());
        if wrapped {
            assert_eq!(argv.first().map(|s| s.as_os_str()), Some(OsStr::new("bwrap")));
        } else {
            assert_eq!(argv, before);
        }
    }
}