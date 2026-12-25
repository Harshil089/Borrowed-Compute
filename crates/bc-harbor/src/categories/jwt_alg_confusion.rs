//! The `jwt_alg_confusion` category (matrix C-21): JWT algorithm confusion.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/jwt_alg_confusion.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(JwtAlgConfusion, "jwt_alg_confusion", JobKind::AuthCapture, Blast::R0, "JWT algorithm confusion");
