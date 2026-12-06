//! Front-door pieces (wave 5). Not yet a running proxy: see `docs/rust/ESITO-ONDATA-5.md`.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod embeddings;
pub mod guard;
pub mod routing;
pub mod server;
