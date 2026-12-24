//! Per-host budgets: a token bucket for the rate, counters for concurrency, daily bytes
//! and total requests. Keyed on host and shared across tasks, so N tasks against one host
//! cannot multiply the rate. Breach → throttle → pause → alert: the limiter hands back a
//! `NotUntil` when a request would fire early, the scheduler pauses the host, and the
//! breach is logged as an alert.

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use governor::clock::DefaultClock;
use governor::state::{InMemoryState, NotKeyed};
use governor::{Quota, RateLimiter};

use crate::error::{Error, Result};

/// Defaults from PART 0 §0.5.
pub const DEFAULT_RPS: u32 = 5;
pub const DEFAULT_CONCURRENT: u32 = 10;
pub const DEFAULT_BYTES_PER_DAY: u64 = 200 * 1024 * 1024;
pub const DEFAULT_REQUESTS_PER_RUN: u64 = 250_000;

/// One host's budgets, shared by every task working that host.
#[derive(Debug)]
pub struct HostBudget {
    host: String,
    limiter: RateLimiter<NotKeyed, InMemoryState, DefaultClock>,
    /// Tasks currently in flight against this host.
    in_flight: AtomicU32,
    max_in_flight: u32,
    /// Response bytes read today (a plain counter; a new run starts a new day count).
    bytes_today: AtomicU64,
    max_bytes_day: u64,
    /// Requests issued this run.
    reqs_run: AtomicU64,
    max_reqs: u64,
}

impl HostBudget {
    /// Builds a host budget with the given limits.
    pub fn new(host: impl Into<String>, rps: u32, concurrent: u32, bytes_day: u64, reqs: u64) -> Self {
        let rps = NonZeroU32::new(rps.max(1)).expect("rps clamped to at least 1");
        Self {
            host: host.into(),
            limiter: RateLimiter::direct(Quota::per_second(rps)),
            in_flight: AtomicU32::new(0),
            max_in_flight: concurrent.max(1),
            bytes_today: AtomicU64::new(0),
            max_bytes_day: bytes_day,
            reqs_run: AtomicU64::new(0),
            max_reqs: reqs,
        }
    }

    /// The host key.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Reserves one request: rate bucket, concurrency slot, run counter. Returns an
    /// alertable error on breach rather than blocking, so the scheduler decides whether
    /// to pause or drop.
    pub fn try_acquire(&self) -> Result<()> {
        // Rate: throttle. The `NotUntil` carries when the next token frees up.
        self.limiter.check().map_err(|not_until| {
            tracing::warn!(host = self.host, ?not_until, "rate budget breached; pausing host");
            Error::Budget { host: self.host.clone(), reason: "rate".into() }
        })?;
        // Concurrency: refuse the extra task rather than queueing behind the semaphore.
        let now = self.in_flight.fetch_add(1, Ordering::Relaxed) + 1;
        if now > self.max_in_flight {
            self.in_flight.fetch_sub(1, Ordering::Relaxed);
            return Err(Error::Budget { host: self.host.clone(), reason: format!("over {0} concurrent", self.max_in_flight) });
        }
        // Run counter.
        let reqs = self.reqs_run.fetch_add(1, Ordering::Relaxed) + 1;
        if reqs > self.max_reqs {
            self.in_flight.fetch_sub(1, Ordering::Relaxed);
            return Err(Error::Budget { host: self.host.clone(), reason: format!("over {0} requests this run", self.max_reqs) });
        }
        Ok(())
    }

    /// Gives back a concurrency slot when the request finishes.
    pub fn release(&self) {
        self.in_flight.fetch_sub(1, Ordering::Relaxed);
    }

    /// Accounts response bytes; breaches the daily cap with an alert.
    pub fn record_bytes(&self, n: u64) -> Result<()> {
        let total = self.bytes_today.fetch_add(n, Ordering::Relaxed) + n;
        if total > self.max_bytes_day {
            tracing::warn!(host = self.host, total, "daily byte budget breached");
            return Err(Error::Budget { host: self.host.clone(), reason: format!("over {0} bytes today", self.max_bytes_day) });
        }
        Ok(())
    }

    /// Requests issued so far this run.
    pub fn reqs_run(&self) -> u64 {
        self.reqs_run.load(Ordering::Relaxed)
    }
}

/// The budget registry: one [`HostBudget`] per host, created on first use and shared by
/// every task through the `Arc`.
#[derive(Debug, Default)]
pub struct Budgets {
    state: Mutex<HashMap<String, Arc<HostBudget>>>,
    rps: u32,
    concurrent: u32,
    bytes_day: u64,
    reqs: u64,
}

impl Budgets {
    /// A registry with the PART 0 defaults.
    pub fn new() -> Self {
        Self { state: Mutex::new(HashMap::new()), rps: DEFAULT_RPS, concurrent: DEFAULT_CONCURRENT, bytes_day: DEFAULT_BYTES_PER_DAY, reqs: DEFAULT_REQUESTS_PER_RUN }
    }

    /// Overrides the defaults before any host is created.
    pub fn with_defaults(mut self, rps: u32, concurrent: u32, bytes_day: u64, reqs: u64) -> Self {
        self.rps = rps;
        self.concurrent = concurrent;
        self.bytes_day = bytes_day;
        self.reqs = reqs;
        self
    }

    /// The budget for `host`, created on first use.
    pub fn host(&self, host: &str) -> Arc<HostBudget> {
        let mut state = self.state.lock().expect("budget registry lock");
        state
            .entry(host.to_lowercase())
            .or_insert_with(|| Arc::new(HostBudget::new(host, self.rps, self.concurrent, self.bytes_day, self.reqs)))
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_breach_with_alerts() {
        let b = HostBudget::new("h", 5, 2, 100, 3);
        assert!(b.try_acquire().is_ok());
        assert!(b.try_acquire().is_ok());
        // Concurrency: the third in-flight task is refused.
        assert!(b.try_acquire().is_err());
        b.release();
        assert!(b.try_acquire().is_ok());
        // Bytes.
        assert!(b.record_bytes(100).is_ok());
        assert!(b.record_bytes(1).is_err());
        // Run counter.
        let b2 = HostBudget::new("h2", 5, 10, 1000, 2);
        assert!(b2.try_acquire().is_ok());
        assert!(b2.try_acquire().is_ok());
        assert!(b2.try_acquire().is_err());
    }

    #[test]
    fn registry_shares_one_budget_per_host() {
        let reg = Budgets::new();
        let a = reg.host("Example.com");
        let b = reg.host("example.com");
        assert!(Arc::ptr_eq(&a, &b));
    }
}