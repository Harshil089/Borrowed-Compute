//! The `grpc_reflection` category (matrix C-43): gRPC server reflection enabled.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/grpc_reflection.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(GrpcReflection, "grpc_reflection", JobKind::ProtoNegotiate, Blast::R0, "gRPC server reflection enabled");
