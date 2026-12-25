//! The front door: HTTP server, dashboard, protocol shims and the `setup`/`run` CLI.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod activemodel;
pub mod app;
pub mod bench;
pub mod caller;
pub mod catalog;
pub mod cloudcode_pass;
pub mod cloudcode_shim;
pub mod compact;
pub mod config;
pub mod embeddings;
pub mod forward;
pub mod guard;
pub mod key_probe;
pub mod keycheck;
pub mod logbuf;
pub mod logos;
pub mod model_options;
pub mod model_profiles;
pub mod pool;
pub mod prober;
pub mod provider_registry;
pub mod providers;
pub mod proxy;
pub mod route;
pub mod routing;
pub mod run;
pub mod server;
pub mod setup;
pub mod shims;
pub mod swap;
pub mod traffic;
pub mod upstream;
pub mod webui;
pub mod whole;
