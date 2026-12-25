//! The `csp_weak` category (matrix C-12): Content-Security-Policy permitting inline sources.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/csp_weak.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(CspWeak, "csp_weak", JobKind::HeaderDiff, Blast::R0, "Content-Security-Policy permitting inline sources");
