//! The `ajp_probe` category (matrix C-01): AJP port answering on the scoped address.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/ajp_probe.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(AjpProbe, "ajp_probe", JobKind::ProtoNegotiate, Blast::R0, "AJP port answering on the scoped address");
