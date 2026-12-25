//! The `sqli` category (matrix C-24): SQL injection probes against query parameters.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/sqli.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(Sqli, "sqli", JobKind::InjectProbe, Blast::R0, "SQL injection probes against query parameters");
