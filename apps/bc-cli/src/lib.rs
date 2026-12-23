//! Client side of a job: pack the project, send it, stream the output back.

pub mod agent;
pub mod autofix;
pub mod detect;
pub mod flows;
pub mod forward;
pub mod hf;
pub mod hf_login;
pub mod mesh;
pub mod pack;
pub mod route;
pub mod run;
pub mod serve;
pub mod shared;
