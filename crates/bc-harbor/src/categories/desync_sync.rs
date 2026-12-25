//! The `desync_sync` category (matrix C-35): HTTP/1 request desync between pipelined requests.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/desync_sync.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(DesyncSync, "desync_sync", JobKind::DesyncProbe, Blast::R1, "HTTP/1 request desync between pipelined requests");
