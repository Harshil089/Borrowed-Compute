//! The `xss_reflected` category (matrix C-09): Reflected markup injection.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/xss_reflected.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(XssReflected, "xss_reflected", JobKind::InjectProbe, Blast::R0, "Reflected markup injection");
