//! The `dir_listing` category (matrix C-05): Directory listings.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/dir_listing.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(DirListing, "dir_listing", JobKind::PathDiscover, Blast::R0, "Directory listings");
