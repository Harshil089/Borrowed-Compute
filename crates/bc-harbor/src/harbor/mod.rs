//! The `harbor` mode namespace: third-party tool connectors (HARBOR TOOLS).
//!
//! Gated by the `harbor-tools` feature; see [`tools`] for the connector layer that
//! probes, sandboxes and normalises the outputs of externally installed binaries.

#[cfg(feature = "harbor-tools")]
pub mod tools;