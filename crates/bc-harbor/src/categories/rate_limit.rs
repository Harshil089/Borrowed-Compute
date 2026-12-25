//! The `rate_limit` category (matrix C-42): Burst requests without throttling.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/rate_limit.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(RateLimit, "rate_limit", JobKind::RaceProbe, Blast::R1, "Burst requests without throttling");
