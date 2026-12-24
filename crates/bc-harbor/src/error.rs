//! Typed errors for the whole harness. The library surface uses these, never `anyhow`,
//! so a caller can tell an out-of-scope host from a drained budget.

use thiserror::Error;

/// Every failure mode of the harness, in one enum.
#[derive(Debug, Error)]
pub enum Error {
    /// The scope file is missing, unparseable, or declares no assets. Fail-closed.
    #[error("scope file {path}: {reason}")]
    Scope { path: String, reason: String },
    /// A host resolved outside the declared scope. Dropped, not merely logged.
    #[error("host {host} is outside the declared scope")]
    OutOfScope { host: String },
    /// A name did not resolve to any address at all.
    #[error("host {host} does not resolve")]
    Unresolved { host: String },
    /// A request exceeded the per-host budget (rate, concurrency, bytes or count).
    #[error("budget for {host}: {reason}")]
    Budget { host: String, reason: String },
    /// A job would exceed the policy table (blast class or read-only ceiling).
    #[error("policy refuses {what} at blast {blast} (ceiling {ceiling})")]
    Policy { what: String, blast: String, ceiling: String },
    /// The evidence store refused a write or read.
    #[error("evidence store: {0}")]
    Evidence(String),
    /// A job record is malformed (dedupe mismatch, unknown kind, invalid params).
    #[error("job: {0}")]
    Job(String),
    /// An oracle or evidence set failed validation (fewer than two families, delta
    /// family without baseline and control, …).
    #[error("oracle: {0}")]
    Oracle(String),
    /// A transport failed below the harness: connection, protocol or parse.
    #[error("transport {name}: {reason}")]
    Transport { name: String, reason: String },
    /// The durable store (jobs, findings, ledger, vault) failed.
    #[error("storage: {0}")]
    Store(#[from] sqlx::Error),
    /// Plain file-system failure.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// A data file (payload set, fingerprint profile, scope) did not parse.
    #[error("data {name}: {reason}")]
    Data { name: String, reason: String },
}

/// The crate-wide result type.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// Builds a scope error from a path and a reason.
    pub fn scope(path: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::Scope { path: path.into(), reason: reason.into() }
    }

    /// Builds a transport error carrying the transport's name.
    pub fn transport(name: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::Transport { name: name.into(), reason: reason.into() }
    }

    /// Builds a data error carrying the file's name.
    pub fn data(name: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::Data { name: name.into(), reason: reason.into() }
    }

    /// Builds an unresolved-host error.
    pub fn unresolved(host: impl Into<String>) -> Self {
        Self::Unresolved { host: host.into() }
    }

    /// Builds an oracle/validation error.
    pub fn oracle(reason: impl Into<String>) -> Self {
        Self::Oracle(reason.into())
    }
}