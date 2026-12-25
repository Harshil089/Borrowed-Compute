//! The `cookie_flags` category (matrix C-22): Session cookies missing HttpOnly or Secure.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/cookie_flags.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(CookieFlags, "cookie_flags", JobKind::HeaderDiff, Blast::R0, "Session cookies missing HttpOnly or Secure");
