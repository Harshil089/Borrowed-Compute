//! The `bfla` category (matrix C-23): Function-level access control: admin endpoints.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/bfla.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(Bfla, "bfla", JobKind::AclMatrix, Blast::R1, "Function-level access control: admin endpoints");
