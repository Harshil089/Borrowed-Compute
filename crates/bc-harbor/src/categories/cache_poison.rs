//! The `cache_poison` category (matrix C-36): Cacheable responses keyed on attacker input.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/cache_poison.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(CachePoison, "cache_poison", JobKind::LogicProbe, Blast::R0, "Cacheable responses keyed on attacker input");
