//! The `graphql_introspection` category (matrix C-43): GraphQL introspection enabled.
//!
//! Payload data — the probes and the six-part matrix body — lives in `data/graphql_introspection.toml`.
//! This module registers the category; the data file carries the payloads.
use super::{Blast, Category, JobKind};

category!(GraphqlIntrospection, "graphql_introspection", JobKind::GraphqlScan, Blast::R0, "GraphQL introspection enabled");
