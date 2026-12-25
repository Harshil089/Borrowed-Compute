//! The `ws_origin` category (matrix C-39): WebSocket handshake without origin check.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/ws_origin.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(WsOrigin, "ws_origin", JobKind::ProtoNegotiate, Blast::R0, "WebSocket handshake without origin check");
