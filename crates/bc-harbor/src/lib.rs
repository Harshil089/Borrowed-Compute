//! HARBOR MODE: a scoped, budgeted, adversarial web-security harness for the operator's
//! own assets. See `CLAUDE.md` notes in the crate for the PART 0–2 master prompt mapping.

#![doc = include_str!("../README.harbor.md")]

pub mod accounts;
pub mod adapters;
pub mod ai;
pub mod budget;
pub mod cas;
pub mod cassettes;
pub mod categories;
pub mod chains;
pub mod client;
pub mod config;
pub mod cvss;
pub mod cwe;
pub mod dedupe;
pub mod error;
pub mod exec;
pub mod exploit;
pub mod finding;
pub mod fingerprint;
pub mod gate;
#[cfg(feature = "harbor-tools")]
pub mod harbor;
#[cfg(feature = "harbor-post")]
pub mod harbor_post;
pub mod job;
pub mod ladder;
pub mod mode;
pub mod oracle;
pub mod policy;
pub mod rawrepro;
pub mod report;
pub mod scope;
pub mod scheduler;
pub mod store;
pub mod suppress;
pub mod transport;
pub mod vault;