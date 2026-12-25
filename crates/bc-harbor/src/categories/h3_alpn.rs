//! The `h3_alpn` category (matrix C-35): HTTP/3 advertised over Alt-Svc.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/h3_alpn.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(H3Alpn, "h3_alpn", JobKind::ProtoNegotiate, Blast::R0, "HTTP/3 advertised over Alt-Svc");
