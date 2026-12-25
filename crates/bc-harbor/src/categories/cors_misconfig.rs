//! The `cors_misconfig` category (matrix C-13): Cross-origin resource sharing too permissive.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/cors_misconfig.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(CorsMisconfig, "cors_misconfig", JobKind::HeaderDiff, Blast::R0, "Cross-origin resource sharing too permissive");
