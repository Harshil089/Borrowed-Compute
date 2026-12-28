//! HARBOR TOOLS: the two OS primitives `bc-harbor` cannot reach under
//! `unsafe_code = "forbid"`:
//!
//! * [`sigterm`] — SIGTERM to a spawned child (graceful cancel, §2.5);
//! * [`apply_rlimits`] — RLIMIT_FSIZE 64 MiB and RLIMIT_NOFILE 1024 inside the
//!   child (the bounded-spawn contract).
//!
//! Everything else in the connector layer is safe code; these two are the whole
//! `unsafe` surface of the feature.
//!
//! Platform note: both primitives are POSIX — `kill(2)` and rlimit inheritance
//! through `fork`/`exec`. Windows has neither, so there [`sigterm`] and
//! [`apply_rlimits`] are documented no-ops that keep the API uniform: the
//! caller's `terminate` has a Windows variant that kills the child directly
//! (`Child::start_kill`, TerminateProcess), with no grace window, and the
//! bounded-spawn caps are enforced by the reader caps and the deadline instead.

use tokio::process::Command;

/// File-size cap inside the child, bytes (PART 2 §2.5).
pub const RLIMIT_FSIZE_BYTES: u64 = 64 * 1024 * 1024;

/// Open-file cap inside the child.
pub const RLIMIT_NOFILE: u64 = 1024;

/// SIGTERM to `pid`. The child was spawned by us, so the pid is live or already
/// reaped; a missing pid (ESRCH) is not an error: cancellation already won.
#[cfg(unix)]
pub fn sigterm(pid: u32) {
    // SAFETY: libc::kill is unsafe only in its argument invariants; the pid was
    // produced by Command::id() on a child we spawned.
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
}

/// Windows has no POSIX signals to send. The caller's Windows `terminate`
/// variant kills the child directly (`start_kill`, TerminateProcess), so this
/// no-op loses nothing: cancellation still wins, immediately.
#[cfg(not(unix))]
pub fn sigterm(_pid: u32) {}

/// RLIMIT_FSIZE 64 MiB and RLIMIT_NOFILE 1024 inside the child (§2.5).
#[cfg(unix)]
pub fn apply_rlimits(cmd: &mut Command) {
    // SAFETY: pre_exec runs between fork and exec in a single-threaded window; the
    // closure only touches the rlimit struct and libc constants.
    unsafe {
        cmd.pre_exec(|| {
            let fsize = libc::rlimit { rlim_cur: RLIMIT_FSIZE_BYTES, rlim_max: RLIMIT_FSIZE_BYTES };
            let nofile = libc::rlimit { rlim_cur: RLIMIT_NOFILE, rlim_max: RLIMIT_NOFILE };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &fsize) != 0 || libc::setrlimit(libc::RLIMIT_NOFILE, &nofile) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Windows inherits no rlimits into the child. The run stays bounded by the
/// reader caps (`STDOUT_CAP`/`STDERR_CAP` in the connector layer) and the
/// deadline; the child's own file-descriptor table is the OS's business.
#[cfg(not(unix))]
pub fn apply_rlimits(_cmd: &mut Command) {}