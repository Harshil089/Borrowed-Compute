//! The per-category gates: one module per registry slug, each carrying the category's
//! six-part body check and — for the HTTP categories — the seeded/control pass. Cargo
//! auto-detects `tests/*.rs` only, so the per-slug files under `tests/harbor/` are wired
//! in here as modules of one test binary.

#[path = "harbor/ajp_probe.rs"]
mod ajp_probe;
#[path = "harbor/auth_bypass.rs"]
mod auth_bypass;
#[path = "harbor/bfla.rs"]
mod bfla;
#[path = "harbor/cache_poison.rs"]
mod cache_poison;
#[path = "harbor/clickjacking.rs"]
mod clickjacking;
#[path = "harbor/cmd_injection.rs"]
mod cmd_injection;
#[path = "harbor/cookie_flags.rs"]
mod cookie_flags;
#[path = "harbor/cors_misconfig.rs"]
mod cors_misconfig;
#[path = "harbor/crlf_injection.rs"]
mod crlf_injection;
#[path = "harbor/csp_weak.rs"]
mod csp_weak;
#[path = "harbor/determinism.rs"]
mod determinism;
#[path = "harbor/desync_sync.rs"]
mod desync_sync;
#[path = "harbor/dir_listing.rs"]
mod dir_listing;
#[path = "harbor/dns_rebind.rs"]
mod dns_rebind;
#[path = "harbor/exposed_admin.rs"]
mod exposed_admin;
#[path = "harbor/exposed_env.rs"]
mod exposed_env;
#[path = "harbor/exposed_git.rs"]
mod exposed_git;
#[path = "harbor/fcgi_probe.rs"]
mod fcgi_probe;
#[path = "harbor/graphql_introspection.rs"]
mod graphql_introspection;
#[path = "harbor/grpc_reflection.rs"]
mod grpc_reflection;
#[path = "harbor/h2_desync.rs"]
mod h2_desync;
#[path = "harbor/h3_alpn.rs"]
mod h3_alpn;
#[path = "harbor/header_missing.rs"]
mod header_missing;
#[path = "harbor/idor.rs"]
mod idor;
#[path = "harbor/info_leak_debug.rs"]
mod info_leak_debug;
#[path = "harbor/info_leak_error.rs"]
mod info_leak_error;
#[path = "harbor/jwt_alg_confusion.rs"]
mod jwt_alg_confusion;
#[path = "harbor/jwt_none.rs"]
mod jwt_none;
#[path = "harbor/method_tampering.rs"]
mod method_tampering;
#[path = "harbor/nosql_injection.rs"]
mod nosql_injection;
#[path = "harbor/open_redirect.rs"]
mod open_redirect;
#[path = "harbor/path_traversal.rs"]
mod path_traversal;
#[path = "harbor/race_condition.rs"]
mod race_condition;
#[path = "harbor/rate_limit.rs"]
mod rate_limit;
#[path = "harbor/redirect_chain.rs"]
mod redirect_chain;
#[path = "harbor/session_fixation.rs"]
mod session_fixation;
#[path = "harbor/sqli.rs"]
mod sqli;
#[path = "harbor/ssrf.rs"]
mod ssrf;
#[path = "harbor/ssti.rs"]
mod ssti;
#[path = "harbor/tls_config.rs"]
mod tls_config;
#[path = "harbor/upload_ext.rs"]
mod upload_ext;
#[path = "harbor/ws_origin.rs"]
mod ws_origin;
#[path = "harbor/xss_reflected.rs"]
mod xss_reflected;
#[path = "harbor/xss_stored.rs"]
mod xss_stored;
#[path = "harbor/xxe.rs"]
mod xxe;