//! The scoped transport: resolve → enforce scope → budget → delegate. The outermost layer
//! a job reaches, and the only path to a socket (PART 1 §1.3, PART 2 §2.2).
//!
//! A host that resolves outside the declared scope is dropped here, before any concrete
//! transport sees it; the per-host budget throttles or refuses before the request fires;
//! the read-only policy caps what may be sent. The fingerprint layer sits beneath, so a
//! fingerprint can never widen reach.

use std::sync::Arc;

use async_trait::async_trait;

use crate::budget::{Budgets, HostBudget};
use crate::cas::{redact, Cas, EvidenceKind};
use crate::error::{Error, Result};
use crate::policy::Policy;
use crate::scope::Scope;
use crate::transport::{Request, Response, Transport};

/// Wraps a [`FingerprintLayer`](super::fingerprint::FingerprintLayer) (or any transport)
/// with scope enforcement and the per-host budget.
pub struct ScopedTransport<T: Transport> {
    inner: T,
    scope: Scope,
    policy: Policy,
    budgets: Budgets,
    cas: Option<Arc<Cas>>,
    /// Explicit opt-in (PART 8): an out-of-scope resolved address passes instead of
    /// dropping, and every pass is recorded as a note on the evidence trail.
    allow_out_of_scope: bool,
    notes: std::sync::Mutex<Vec<String>>,
}

impl<T: Transport> ScopedTransport<T> {
    /// Builds the scoped layer.
    pub fn new(scope: Scope, policy: Policy, budgets: Budgets, cas: Option<Arc<Cas>>, inner: T) -> Self {
        Self { inner, scope, policy, budgets, cas, allow_out_of_scope: false, notes: std::sync::Mutex::new(Vec::new()) }
    }

    /// Opts in to out-of-scope passes (PART 8): the CLI's `--allow-out-of-scope`. Each
    /// pass is logged and recorded; the caller attaches the notes to its findings.
    pub fn with_allow_out_of_scope(mut self, yes: bool) -> Self {
        self.allow_out_of_scope = yes;
        self
    }

    /// The out-of-scope passes recorded so far, as finding notes.
    pub fn out_of_scope_notes(&self) -> Vec<String> {
        self.notes.lock().expect("notes lock").clone()
    }

    /// The per-host budget for this request's host, created on first use.
    pub fn budget_for(&self, host: &str) -> Arc<HostBudget> {
        self.budgets.host(host)
    }
}

#[async_trait]
impl<T: Transport> Transport for ScopedTransport<T>
where
    T: Transport,
{
    fn name(&self) -> String {
        format!("scoped({})", self.inner.name())
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        // 1. Resolve: literal addresses need no DNS; names must resolve and every
        //    resolved address must be inside `include` and outside `exclude`. An
        //    out-of-scope address drops here — unless the caller opted in explicitly,
        //    in which case the pass is logged and recorded as a note.
        let addrs = self.scope.resolve_addrs(&req.host).await?;
        if !self.scope.matches_addr(&req.host, &addrs) {
            if !self.allow_out_of_scope {
                return Err(Error::OutOfScope { host: req.host.clone() });
            }
            let note = format!("{} resolved out of scope ({})", req.host, addrs.iter().map(std::string::ToString::to_string).collect::<Vec<_>>().join(","));
            tracing::warn!(host = req.host.as_str(), "out-of-scope pass (allowed)");
            self.notes.lock().expect("notes lock").push(note.clone());
            if let Some(cas) = &self.cas {
                let _ = cas.store(EvidenceKind::Request, note.as_bytes());
            }
        }

        // 2. Policy: read-only hosts cap at R0; the caller has already checked the job's
        //    blast class, this re-checks the host side. Both the policy and the scope
        //    file's `read_only` list mark a host read-only.
        let host = req.host.as_str();
        if (self.policy.is_read_only(host) || self.scope.is_read_only(host))
            && !req.method.eq_ignore_ascii_case("GET")
            && !req.method.eq_ignore_ascii_case("HEAD")
            && !req.method.eq_ignore_ascii_case("OPTIONS")
        {
            return Err(Error::Policy { what: format!("{} {}", req.method, req.path), blast: "R1".into(), ceiling: "R0".into() });
        }

        // 3. Budget: rate, concurrency and run counters, keyed on the host.
        let budget = self.budget_for(&req.host);
        budget.try_acquire()?;

        // Record the addresses that passed, for the evidence trail.
        if let Some(cas) = &self.cas {
            let trail = format!("{} {}", req.host, addrs.iter().map(std::string::ToString::to_string).collect::<Vec<_>>().join(","));
            let _ = cas.store(EvidenceKind::Request, trail.as_bytes());
        }

        let start = std::time::Instant::now();
        let result = self.inner.round_trip(req).await;
        budget.release();
        let mut resp = result?;
        resp.wall_ms = start.elapsed().as_millis() as u64;
        budget.record_bytes(resp.body.len() as u64 + resp.headers.iter().map(|(_, v)| v.len() as u64).sum::<u64>())?;

        // 4. Evidence: redact before anything lands on disk.
        if let Some(cas) = &self.cas {
            let text = resp.to_http_text();
            let _ = cas.store(EvidenceKind::Response, redact(&text).as_bytes());
        }

        Ok(resp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::ScopeFile;
    use crate::transport::ReplayTransport;

    fn scoped(body: &str) -> ScopedTransport<ReplayTransport> {
        let scope = Scope::from_file(&ScopeFile::parse("include = [\"127.0.0.0/8\"]").unwrap()).unwrap();
        let t = ReplayTransport::new(vec![("GET /x".into(), format!("HTTP/1.1 200 OK\r\n\r\n{body}"))]);
        ScopedTransport::new(scope, Policy::default_policy(), Budgets::new(), None, t)
    }

    #[tokio::test]
    async fn out_of_scope_is_dropped_not_logged() {
        let t = scoped("ok");
        let err = t.round_trip(&Request::new("GET", "/x", "example.com")).await.unwrap_err();
        assert!(matches!(err, Error::OutOfScope { .. }));
    }

    #[tokio::test]
    async fn in_scope_passes() {
        let t = scoped("ok");
        let resp = t.round_trip(&Request::new("GET", "/x", "127.0.0.1")).await.unwrap();
        assert_eq!(resp.status, 200);
    }

    #[tokio::test]
    async fn allow_out_of_scope_passes_and_records_a_note() {
        // With the explicit opt-in, an out-of-scope host passes and the pass is
        // recorded as a note; without it, the same request drops.
        let scope = Scope::from_file(&ScopeFile::parse("include = [\"127.0.0.0/8\"]").unwrap()).unwrap();
        let t = ReplayTransport::new(vec![("GET /x".into(), "HTTP/1.1 200 OK\r\n\r\nok".into())]);
        let allowed = ScopedTransport::new(scope.clone(), Policy::default_policy(), Budgets::new(), None, t).with_allow_out_of_scope(true);
        let resp = allowed.round_trip(&Request::new("GET", "/x", "example.com")).await.unwrap();
        assert_eq!(resp.status, 200);
        let notes = allowed.out_of_scope_notes();
        assert_eq!(notes.len(), 1);
        assert!(notes[0].starts_with("example.com resolved out of scope"));

        let dropped = ScopedTransport::new(scope, Policy::default_policy(), Budgets::new(), None, ReplayTransport::new(vec![]));
        assert!(dropped.round_trip(&Request::new("GET", "/x", "example.com")).await.is_err());
    }

    #[tokio::test]
    async fn read_only_blocks_writes() {
        let scope = Scope::from_file(&ScopeFile::parse("include = [\"127.0.0.0/8\"]\nread_only = [\"127.0.0.1\"]").unwrap()).unwrap();
        let t = ReplayTransport::new(vec![("POST /x".into(), "HTTP/1.1 200 OK\r\n\r\nok".into())]);
        let scoped = ScopedTransport::new(scope, Policy::default_policy(), Budgets::new(), None, t);
        let err = scoped.round_trip(&Request::new("POST", "/x", "127.0.0.1")).await.unwrap_err();
        assert!(matches!(err, Error::Policy { .. }));
    }
}