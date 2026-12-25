//! The `open_redirect` category (matrix C-32): Redirects to attacker-chosen hosts.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/open_redirect.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(OpenRedirect, "open_redirect", JobKind::SsrfProbe, Blast::R0, "Redirects to attacker-chosen hosts");
