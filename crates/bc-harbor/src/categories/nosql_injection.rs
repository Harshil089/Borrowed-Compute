//! The `nosql_injection` category (matrix C-25): NoSQL operator injection.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/nosql_injection.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(NosqlInjection, "nosql_injection", JobKind::InjectProbe, Blast::R0, "NoSQL operator injection");
