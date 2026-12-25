//! The `xss_stored` category (matrix C-09): Stored markup injection through a write endpoint.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/xss_stored.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(XssStored, "xss_stored", JobKind::InjectProbe, Blast::R0, "Stored markup injection through a write endpoint");
