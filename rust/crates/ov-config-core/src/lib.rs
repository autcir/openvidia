//! Pure-Rust configuration foundation for OpenVidia.
//!
//! This crate intentionally has no Python runtime dependency. The existing
//! `ov-config` PyO3 bridge can delegate to this crate while retaining its
//! Python-compatible API and recorded shadow-test contract.

#![forbid(unsafe_code)]

pub mod atomic_write;
pub mod error;
pub mod harden;
pub mod keys;
pub mod model_options;
pub mod paths;
pub mod timeout;
pub mod validation;

pub use error::ConfigError;
pub use harden::harden_config_permissions;
pub use keys::{load_keys, save_keys};
pub use model_options::{apply_model_options, default_model_options, load_model_options};
pub use paths::{config_dir, data_dir, ensure_private_dir};
pub use timeout::{Timeouts, load_timeouts};
pub use validation::{is_valid_model_id, mask_key};

/// Fill missing keys in `dst` from `src` without overwriting existing values.
pub fn fill_missing(dst: &mut serde_json::Value, src: &serde_json::Value) {
    model_options::fill_missing(dst, src);
}
