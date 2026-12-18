//! OpenVidia native harness: a Rust desktop runtime like herdr with the
//! TeamSwarm engine natively ported and the multi-provider OpenVidia engine
//! embedded as the model bridge.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod config;
pub mod order;
pub mod round;
pub mod runtime;
pub mod select;
pub mod server;
pub mod state;
pub mod ui;
