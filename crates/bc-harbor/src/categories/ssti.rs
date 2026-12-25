//! The `ssti` category (matrix C-27): Server-side template injection.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/ssti.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(Ssti, "ssti", JobKind::InjectProbe, Blast::R0, "Server-side template injection");
