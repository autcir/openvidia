//! Pure-Rust configuration foundation for OpenVidia.
//!
//! No Python runtime and no PyO3: the front door and its tests use this crate
//! directly.

#![forbid(unsafe_code)]

pub mod active_model;
pub mod atomic_write;
pub mod endpoints;
pub mod error;
pub mod harden;
pub mod keys;
pub mod paths;
pub mod provider_keys;
pub mod token;

pub use active_model::{first_preset, load_active_model};
pub use endpoints::{
    Timeouts, UPSTREAM_BASE, http2_enabled, outbound_proxy, timeouts, upstream_endpoints,
};
pub use error::ConfigError;
pub use harden::harden_config_permissions;
pub use keys::{load_keys, save_keys};
pub use paths::{config_dir, data_dir, ensure_private_dir, home_dir};
pub use token::{control_token, control_token_path};
