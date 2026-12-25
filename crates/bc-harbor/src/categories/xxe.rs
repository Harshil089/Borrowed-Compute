//! The `xxe` category (matrix C-30): XML external entity injection.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/xxe.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(Xxe, "xxe", JobKind::InjectProbe, Blast::R0, "XML external entity injection");
