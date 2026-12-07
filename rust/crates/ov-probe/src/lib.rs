//! The single prober (wave 3): proof classes, the live catalog and rolling measurement.
//!
//! Everything here is pure or runs on an injected probe function; the network
//! prober that calls NVIDIA is built on top of `ov-http` and is not part of this crate yet.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod clock;
pub mod driver;
pub mod live;
pub mod measure;
pub mod net;
pub mod proof;
pub mod proposal;
pub mod validation;
