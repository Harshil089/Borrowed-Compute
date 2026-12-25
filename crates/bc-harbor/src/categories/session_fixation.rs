//! The `session_fixation` category (matrix C-22): Session cookie handed before authentication.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/session_fixation.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(SessionFixation, "session_fixation", JobKind::AuthCapture, Blast::R1, "Session cookie handed before authentication");
