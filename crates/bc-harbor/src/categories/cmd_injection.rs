//! The `cmd_injection` category (matrix C-28): OS command injection in parameters.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/cmd_injection.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(CmdInjection, "cmd_injection", JobKind::InjectProbe, Blast::R0, "OS command injection in parameters");
