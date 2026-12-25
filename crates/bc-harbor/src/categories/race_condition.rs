//! The `race_condition` category (matrix C-40): Parallel requests against one state.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/race_condition.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(RaceCondition, "race_condition", JobKind::RaceProbe, Blast::R1, "Parallel requests against one state");
