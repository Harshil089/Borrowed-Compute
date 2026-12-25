//! The `redirect_chain` category (matrix C-32): Redirect chains reaching internal hosts.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/redirect_chain.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(RedirectChain, "redirect_chain", JobKind::SsrfProbe, Blast::R0, "Redirect chains reaching internal hosts");
