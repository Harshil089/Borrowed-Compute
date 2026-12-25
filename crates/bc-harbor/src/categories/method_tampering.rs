//! The `method_tampering` category (matrix C-14): Write methods accepted where reads are required.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/method_tampering.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(MethodTampering, "method_tampering", JobKind::MethodMatrix, Blast::R1, "Write methods accepted where reads are required");
