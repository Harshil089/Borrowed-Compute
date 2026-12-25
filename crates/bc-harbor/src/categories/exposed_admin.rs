//! The `exposed_admin` category (matrix C-05): Admin panels reachable unauthenticated.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/exposed_admin.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(ExposedAdmin, "exposed_admin", JobKind::PathDiscover, Blast::R0, "Admin panels reachable unauthenticated");
