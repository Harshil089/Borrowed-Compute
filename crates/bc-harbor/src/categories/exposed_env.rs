//! The `exposed_env` category (matrix C-05): Environment files served from the web root.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/exposed_env.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(ExposedEnv, "exposed_env", JobKind::PathDiscover, Blast::R0, "Environment files served from the web root");
