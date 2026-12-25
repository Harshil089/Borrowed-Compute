//! The `tls_config` category (matrix C-02): TLS versions and suites offered.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/tls_config.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(TlsConfig, "tls_config", JobKind::TlsProbe, Blast::R0, "TLS versions and suites offered");
