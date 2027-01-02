//! `openvidia-rs team`: several OpenCode workers on one repository.
//!
//! Each worker gets one written order and its own clone. Its change reaches the
//! working tree only when it stays inside the files of the order and the
//! project's checks pass. Nothing is ever committed. Model choice, key rotation
//! and fallback stay in the proxy: this crate only names a model.

#![forbid(unsafe_code)]

pub mod cli;
mod config;
mod copy;
mod glob;
mod order;
mod process;
mod round;
mod worker;

pub use process::stop;
