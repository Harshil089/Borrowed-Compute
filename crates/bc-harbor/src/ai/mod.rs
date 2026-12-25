//! The ai seam: the place a language model would sit beside the harness. The crate
//! bundles no weights — the seam records the contract the harness expects of a model
//! (`llm.rs`), the tool surface the model sees (`mcp.rs`) and a minimal agent that
//! proposes rather than acts (`agent.rs`).

pub mod agent;
pub mod llm;
pub mod mcp;