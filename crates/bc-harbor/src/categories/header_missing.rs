//! The `header_missing` category (matrix C-12): Security headers absent from responses.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/header_missing.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(HeaderMissing, "header_missing", JobKind::HeaderDiff, Blast::R0, "Security headers absent from responses");
