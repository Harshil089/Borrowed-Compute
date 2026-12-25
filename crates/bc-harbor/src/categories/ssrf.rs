//! The `ssrf` category (matrix C-31): Server-side request forgery.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/ssrf.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(Ssrf, "ssrf", JobKind::SsrfProbe, Blast::R0, "Server-side request forgery");
