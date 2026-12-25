//! The `exposed_git` category (matrix C-08): Git metadata served from the web root.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/exposed_git.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(ExposedGit, "exposed_git", JobKind::PathDiscover, Blast::R0, "Git metadata served from the web root");
