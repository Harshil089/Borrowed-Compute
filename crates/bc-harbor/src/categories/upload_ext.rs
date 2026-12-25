//! The `upload_ext` category (matrix C-34): Uploads accepted beyond the expected set.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/upload_ext.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(UploadExt, "upload_ext", JobKind::UploadProbe, Blast::R2, "Uploads accepted beyond the expected set");
