//! The `info_leak_error` category (matrix C-05): Stack traces and internals on error pages.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/info_leak_error.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(InfoLeakError, "info_leak_error", JobKind::LogicProbe, Blast::R0, "Stack traces and internals on error pages");
