//! The `path_traversal` category (matrix C-33): Path traversal and local file read.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/path_traversal.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(PathTraversal, "path_traversal", JobKind::InjectProbe, Blast::R0, "Path traversal and local file read");
