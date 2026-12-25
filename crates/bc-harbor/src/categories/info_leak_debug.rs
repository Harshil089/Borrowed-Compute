//! The `info_leak_debug` category (matrix C-05): Debug endpoints left enabled.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/info_leak_debug.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(InfoLeakDebug, "info_leak_debug", JobKind::LogicProbe, Blast::R0, "Debug endpoints left enabled");
