//! The `clickjacking` category (matrix C-15): Frames accepted without restriction.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/clickjacking.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(Clickjacking, "clickjacking", JobKind::HeaderDiff, Blast::R0, "Frames accepted without restriction");
