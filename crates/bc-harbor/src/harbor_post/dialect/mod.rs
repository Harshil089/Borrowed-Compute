//! The nine command dialects (HARBOR POST PART 2 §2.3): how the harness quotes one
//! argument, frames one command, and wraps one payload per target primitive.
//!
//! Every dialect module exposes the same three functions:
//!
//! - [`quote`] — wrap `text` as a single shell/eval argument, byte-exact and documented;
//! - [`wrap`] — frame `text` between the harness nonce markers so the response can be
//!   sliced back out of the raw response;
//! - [`as_str`] — the dialect's wire name, used on the wire and in evidence.
//!
//! The byte-exact fixture tables that pin each dialect live in
//! `tests/harbor_post/dialects.rs`; a dialect whose quoting drifts fails there first.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// One command dialect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dialect {
    /// GNU Bash.
    Bash,
    /// POSIX sh (dash and friends).
    Sh,
    /// Windows PowerShell.
    PowerShell,
    /// Windows cmd.exe.
    Cmd,
    /// A Python `eval` sink.
    PythonEval,
    /// A Node.js `eval` sink.
    NodeEval,
    /// A PHP `eval` sink.
    PhpEval,
    /// A Ruby `eval` sink.
    RubyEval,
    /// A Perl `eval` sink.
    PerlEval,
}

impl Dialect {
    /// Every dialect, for tests and the docs.
    pub const ALL: [Dialect; 9] = [
        Dialect::Bash,
        Dialect::Sh,
        Dialect::PowerShell,
        Dialect::Cmd,
        Dialect::PythonEval,
        Dialect::NodeEval,
        Dialect::PhpEval,
        Dialect::RubyEval,
        Dialect::PerlEval,
    ];

    /// Parses a dialect name (`bash`, `sh`, `powershell`, `pwsh`, `cmd`, `python`,
    /// `node`, `php`, `ruby`, `perl`), case-insensitively. Unknown names are a data
    /// error — the harness never guesses a dialect.
    pub fn parse(text: &str) -> Result<Self> {
        let lower = text.trim().to_lowercase();
        let d = match lower.as_str() {
            "bash" => Self::Bash,
            "sh" | "posix" | "dash" => Self::Sh,
            "powershell" | "pwsh" => Self::PowerShell,
            "cmd" | "cmd.exe" => Self::Cmd,
            "python" | "py" => Self::PythonEval,
            "node" | "nodejs" | "js" => Self::NodeEval,
            "php" => Self::PhpEval,
            "ruby" => Self::RubyEval,
            "perl" => Self::PerlEval,
            other => return Err(Error::data("dialect", format!("unknown dialect `{other}`"))),
        };
        Ok(d)
    }

    /// The wire name of the dialect.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Sh => "sh",
            Self::PowerShell => "powershell",
            Self::Cmd => "cmd",
            Self::PythonEval => "python",
            Self::NodeEval => "node",
            Self::PhpEval => "php",
            Self::RubyEval => "ruby",
            Self::PerlEval => "perl",
        }
    }

    /// True for the eval sinks (the payload is an expression, not a command line).
    #[must_use]
    pub fn is_eval(&self) -> bool {
        matches!(self, Self::PythonEval | Self::NodeEval | Self::PhpEval | Self::RubyEval | Self::PerlEval)
    }

    /// The nonce-framed wire form of `text`: the payload between the begin and end
    /// markers, so [`frame::slice`](crate::harbor_post::frame::slice) can cut the
    /// response back out of whatever else the primitive returns.
    #[must_use]
    pub fn wrap(&self, text: &str, nonce: &str) -> String {
        match self {
            Self::Bash | Self::Sh => format!("echo '{begin}'; {{ {text}; }} 2>/dev/null; echo '{end}'", begin = begin_marker(nonce), end = end_marker(nonce)),
            Self::PowerShell => format!("Write-Output '{begin}'; {text}; Write-Output '{end}'", begin = begin_marker(nonce), end = end_marker(nonce)),
            Self::Cmd => format!("echo {begin}&{text}&echo {end}", begin = begin_marker(nonce), end = end_marker(nonce)),
            Self::PythonEval => format!("print('{begin}', end=''); print(str({text})); print('{end}', end='')", begin = begin_marker(nonce), end = end_marker(nonce)),
            Self::NodeEval => format!("console.log('{begin}'+String({text})+'{end}')", begin = begin_marker(nonce), end = end_marker(nonce)),
            Self::PhpEval => format!("echo '{begin}'; echo ({text}); echo '{end}';", begin = begin_marker(nonce), end = end_marker(nonce)),
            Self::RubyEval => format!("print '{begin}'+({text}).to_s+'{end}'", begin = begin_marker(nonce), end = end_marker(nonce)),
            Self::PerlEval => format!("print '{begin}'; print {text}; print '{end}';", begin = begin_marker(nonce), end = end_marker(nonce)),
        }
    }
}

/// The begin marker for `nonce`: `HPRB` followed by the nonce hex.
#[must_use]
pub fn begin_marker(nonce: &str) -> String {
    format!("HPRB{nonce}")
}

/// The end marker for `nonce`: `HPRE` followed by the nonce hex.
#[must_use]
pub fn end_marker(nonce: &str) -> String {
    format!("HPRE{nonce}")
}

impl fmt::Display for Dialect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Quotes `text` as a single argument for `dialect`, byte-exact per
/// [`quote`](bash::quote) and its siblings. Eval dialects produce a quoted string
/// literal the sink evaluates.
#[must_use]
pub fn quote(dialect: Dialect, text: &str) -> String {
    match dialect {
        Dialect::Bash | Dialect::Sh => bash::quote(text),
        Dialect::PowerShell => powershell::quote(text),
        Dialect::Cmd => cmd::quote(text),
        Dialect::PythonEval => python::quote(text),
        Dialect::NodeEval => node::quote(text),
        Dialect::PhpEval => php::quote(text),
        Dialect::RubyEval => ruby::quote(text),
        Dialect::PerlEval => perl::quote(text),
    }
}

pub mod bash;
pub mod cmd;
pub mod node;
pub mod perl;
pub mod php;
pub mod powershell;
pub mod python;
pub mod ruby;
pub mod sh;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_round_trips() {
        for d in Dialect::ALL {
            assert_eq!(Dialect::parse(d.as_str()).unwrap(), d);
        }
        assert_eq!(Dialect::parse("PWSH").unwrap(), Dialect::PowerShell);
        assert!(Dialect::parse("brainfuck").is_err());
    }

    #[test]
    fn eval_dialects_flagged() {
        assert!(Dialect::PythonEval.is_eval());
        assert!(!Dialect::Bash.is_eval());
    }

    #[test]
    fn wrap_carries_both_markers() {
        let w = Dialect::Bash.wrap("id", "ab12");
        assert!(w.contains("HPRBab12") && w.contains("HPREab12"));
        let w = Dialect::Cmd.wrap("id", "ab12");
        assert!(w.contains("HPRBab12") && w.contains("HPREab12"));
    }
}