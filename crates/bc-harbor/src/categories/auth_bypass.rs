//! The `auth_bypass` category (matrix C-17): Protected resources reachable without credentials.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/auth_bypass.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(AuthBypass, "auth_bypass", JobKind::AuthCapture, Blast::R1, "Protected resources reachable without credentials");
