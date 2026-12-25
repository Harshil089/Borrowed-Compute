//! The `fcgi_probe` category (matrix C-01): FastCGI port answering on the scoped address.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/fcgi_probe.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(FcgiProbe, "fcgi_probe", JobKind::ProtoNegotiate, Blast::R0, "FastCGI port answering on the scoped address");
