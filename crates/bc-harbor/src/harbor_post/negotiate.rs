//! Capability negotiation (HARBOR POST PART 3 §3.2): before any stage runs, the channel
//! probes the primitive along six axes — echo, stderr, exit code, cwd, binary safety and
//! timeout — and the resulting [`Caps`](crate::harbor_post::channel::Caps) governs what
//! the stages may claim. A capability the probe did not prove is `false`: the harness
//! never assumes more than it measured.
//!
//! The probe commands are dialect-specific; [`probe`] returns the command for one axis,
//! and [`saw`] interprets the response. An echo probe that fails means the channel is
//! down: activation fails closed.

use crate::harbor_post::channel::{Caps, Dialect};

/// The canary the probes carry: unique enough not to collide with real output.
pub const CANARY: &str = "HPRCANARY7";

/// One negotiation axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// The primitive echoes stdout back.
    Echo,
    /// The primitive surfaces stderr.
    Stderr,
    /// The primitive surfaces the exit code.
    ExitCode,
    /// The primitive answers `pwd`.
    Cwd,
    /// The primitive round-trips non-ASCII bytes.
    BinarySafe,
    /// The primitive does not hang on a bounded sleep.
    Timeout,
}

impl Axis {
    /// Every axis, in probe order.
    pub const ALL: [Axis; 6] = [Axis::Echo, Axis::Stderr, Axis::ExitCode, Axis::Cwd, Axis::BinarySafe, Axis::Timeout];

    /// The axis name, for the caps record.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Echo => "echo",
            Self::Stderr => "stderr",
            Self::ExitCode => "exit_code",
            Self::Cwd => "cwd",
            Self::BinarySafe => "binary_safe",
            Self::Timeout => "timeout",
        }
    }
}

/// The probe command for `axis` in `dialect`: the canary-bearing line the channel sends.
#[must_use]
pub fn probe(axis: Axis, dialect: Dialect) -> String {
    match (axis, dialect) {
        (Axis::Echo, _) => "echo HPRCANARY7".to_string(),
        (Axis::Stderr, Dialect::Cmd) => "echo HPRCANARY7 1>&2".to_string(),
        (Axis::Stderr, Dialect::PowerShell) => "Write-Error HPRCANARY7".to_string(),
        (Axis::Stderr, _) => "echo HPRCANARY7 >&2".to_string(),
        (Axis::ExitCode, Dialect::Cmd) => "cmd /c exit 3".to_string(),
        (Axis::ExitCode, _) => "exit 3".to_string(),
        (Axis::Cwd, _) => "pwd".to_string(),
        (Axis::BinarySafe, Dialect::Cmd) => "echo hpr-canary".to_string(),
        (Axis::BinarySafe, _) => "printf 'hpr\\xc3\\xa9canary'".to_string(),
        (Axis::Timeout, _) => "sleep 0.2".to_string(),
    }
}

/// Interprets one probe: did the response prove the axis?
///
/// - echo: the output carries the canary;
/// - stderr: the stderr stream carries the canary;
/// - exit code: the exit code is exactly 3;
/// - cwd: the output is an absolute path (POSIX `/…` or Windows `C:\…`);
/// - binary safe: the output carries the non-ASCII canary round-tripped;
/// - timeout: the probe completed with a known exit code.
#[must_use]
pub fn saw(axis: Axis, stdout: &str, stderr: Option<&str>, exit_code: Option<i32>) -> bool {
    match axis {
        Axis::Echo => stdout.contains(CANARY),
        Axis::Stderr => stderr.is_some_and(|s| s.contains(CANARY)),
        Axis::ExitCode => exit_code == Some(3),
        Axis::Cwd => {
            let t = stdout.trim();
            t.starts_with('/') || (t.len() >= 3 && t.as_bytes()[1] == b':' && t.as_bytes()[2] == b'\\')
        }
        Axis::BinarySafe => stdout.contains("hprécanary") || stdout.contains("hpr\u{e9}canary"),
        Axis::Timeout => exit_code.is_some(),
    }
}

/// Folds one probe's answer into `caps`, setting the axis and the user (from `id` later).
pub fn apply(caps: &mut Caps, axis: Axis, proved: bool) {
    match axis {
        Axis::Echo => caps.echo = proved,
        Axis::Stderr => caps.stderr = proved,
        Axis::ExitCode => caps.exit_code = proved,
        Axis::Cwd => caps.cwd = proved,
        Axis::BinarySafe => caps.binary_safe = proved,
        Axis::Timeout => caps.timeout = proved,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_exist_for_every_axis_and_dialect() {
        for axis in Axis::ALL {
            for d in Dialect::ALL {
                assert!(!probe(axis, d).is_empty());
            }
        }
    }

    #[test]
    fn saw_interprets_each_axis() {
        assert!(saw(Axis::Echo, &format!("x {CANARY}"), None, None));
        assert!(saw(Axis::Stderr, "", Some(CANARY), None));
        assert!(!saw(Axis::Stderr, "", None, None));
        assert!(saw(Axis::ExitCode, "", None, Some(3)));
        assert!(!saw(Axis::ExitCode, "", None, Some(0)));
        assert!(saw(Axis::Cwd, "/app\n", None, None));
        assert!(saw(Axis::Cwd, "C:\\app", None, None));
        assert!(!saw(Axis::Cwd, "relative", None, None));
        assert!(saw(Axis::BinarySafe, "hprécanary", None, None));
        assert!(saw(Axis::Timeout, "", None, Some(0)));
    }
}