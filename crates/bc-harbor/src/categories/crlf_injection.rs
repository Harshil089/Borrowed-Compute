//! The `crlf_injection` category (matrix C-37): CRLF header injection in reflected parameters.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/crlf_injection.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(CrlfInjection, "crlf_injection", JobKind::InjectProbe, Blast::R0, "CRLF header injection in reflected parameters");
