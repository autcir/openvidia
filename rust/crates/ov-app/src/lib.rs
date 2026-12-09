//! Front-door pieces (wave 5). Not yet a running proxy: see `docs/rust/ESITO-ONDATA-5.md`.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod activemodel;
pub mod app;
pub mod compact;
pub mod config;
pub mod embeddings;
pub mod forward;
pub mod guard;
pub mod keycheck;
pub mod logbuf;
pub mod model_options;
pub mod pool;
pub mod prober;
pub mod proxy;
pub mod route;
pub mod routing;
pub mod run;
pub mod server;
pub mod setup;
pub mod shims;
pub mod swap;
pub mod upstream;
pub mod webui;
