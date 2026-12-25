//! The `h2_desync` category (matrix C-35): HTTP/2 to HTTP/1 downgrade desync.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/h2_desync.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(H2Desync, "h2_desync", JobKind::DesyncProbe, Blast::R1, "HTTP/2 to HTTP/1 downgrade desync");
