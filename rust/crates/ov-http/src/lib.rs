//! Rust port of the upstream HTTP units: `_upstream_utils`, `upstream_router`
//! and `provider_fallback`. Pure Rust: no Python bridge (see `docs/rust/ESITO-ONDATA-2.md`).

#![forbid(unsafe_code)]

pub mod upstream_utils;

pub mod breaker;

pub mod client;
pub mod redact;

pub mod provider;
pub mod relay;
