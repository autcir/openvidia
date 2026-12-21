//! OpenVidia native harness: a Rust desktop runtime like herdr with the
//! TeamSwarm engine natively ported and the multi-provider OpenVidia engine
//! embedded as the model bridge.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod bacheca;
pub mod cli;
pub mod config;
pub mod extras;
pub mod guard;
pub mod harness2;
pub mod model;
pub mod order;
pub mod paths;
pub mod round;
pub mod runtime;
pub mod select;
pub mod server;
pub mod state;
pub mod status;
pub mod swarm;
pub mod ui;
pub mod vote;
pub mod worker;
