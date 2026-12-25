//! The `dns_rebind` category (matrix C-01): Names resolving into the scoped address space.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/dns_rebind.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(DnsRebind, "dns_rebind", JobKind::DnsResolve, Blast::R0, "Names resolving into the scoped address space");
