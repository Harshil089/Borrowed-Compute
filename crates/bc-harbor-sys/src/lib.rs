//! HARBOR TOOLS: the two OS primitives `bc-harbor` cannot reach under
//! `unsafe_code = "forbid"`:
//!
//! * [`sigterm`] — SIGTERM to a spawned child (graceful cancel, §2.5);
//! * [`apply_rlimits`] — RLIMIT_FSIZE 64 MiB and RLIMIT_NOFILE 1024 inside the
//!   child (the bounded-spawn contract).
//!
//! Everything else in the connector layer is safe code; these two are the whole
//! `unsafe` surface of the feature.

use tokio::process::Command;

/// File-size cap inside the child, bytes (PART 2 §2.5).
pub const RLIMIT_FSIZE_BYTES: u64 = 64 * 1024 * 1024;

/// Open-file cap inside the child.
pub const RLIMIT_NOFILE: u64 = 1024;

/// SIGTERM to `pid`. The child was spawned by us, so the pid is live or already
/// reaped; a missing pid (ESRCH) is not an error: cancellation already won.
pub fn sigterm(pid: u32) {
    // SAFETY: libc::kill is unsafe only in its argument invariants; the pid was
    // produced by Command::id() on a child we spawned.
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
}

/// RLIMIT_FSIZE 64 MiB and RLIMIT_NOFILE 1024 inside the child (§2.5).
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