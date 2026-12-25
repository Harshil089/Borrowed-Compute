//! The `jwt_none` category (matrix C-21): Unsigned JWT acceptance (alg=none).
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/jwt_none.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(JwtNone, "jwt_none", JobKind::AuthCapture, Blast::R0, "Unsigned JWT acceptance (alg=none)");
