//! HARBOR MODE: a scoped, budgeted, adversarial web-security harness for the operator's
//! own assets. See `CLAUDE.md` notes in the crate for the PART 0–2 master prompt mapping.

#![doc = include_str!("../README.harbor.md")]

pub mod budget;
pub mod cas;
pub mod cassettes;
pub mod categories;
pub mod error;
pub mod exec;
pub mod finding;
pub mod fingerprint;
pub mod gate;
pub mod job;
pub mod oracle;
pub mod policy;
pub mod report;
pub mod scope;
pub mod scheduler;
pub mod store;
pub mod transport;