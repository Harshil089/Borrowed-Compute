//! The `idor` category (matrix C-23): Object-level access control: other users' resources.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/idor.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(Idor, "idor", JobKind::AclMatrix, Blast::R0, "Object-level access control: other users' resources");
