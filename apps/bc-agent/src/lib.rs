//! Mac agent library: the job runner, the per-connection protocol, and the running
//! service shared by `bc-agent serve` and the menu-bar app.

pub mod cloud_sync;
pub mod events;
pub mod guests;
mod job_node;
#[cfg_attr(not(windows), allow(dead_code))]
mod pe;
#[cfg_attr(not(windows), allow(dead_code))]
mod tools;
pub mod paired;
pub mod runner;
pub mod sandbox;
#[cfg(windows)]
pub mod sandbox_windows;
pub mod server;
pub mod service;
pub mod services;
