//! The configuration the front door needs, delegated to `ov-config-core`.
//! Formats and locations are the Python's, so both runtimes can share one
//! configuration directory.

use std::fs;
use std::path::Path;

pub use ov_config_core::active_model::{first_preset, load_active_model};
pub use ov_config_core::endpoints::{
    Timeouts, UPSTREAM_BASE, http2_enabled, outbound_proxy, timeouts, upstream_endpoints,
};
pub use ov_config_core::keys::load_keys;
pub use ov_config_core::paths::{config_dir, data_dir};
pub use ov_config_core::token::{control_token, control_token_path};

/// Create the directory with mode 0700 on Unix; best effort, like the Python.
pub fn ensure_private_dir(dir: &Path) {
    let _ = ov_config_core::paths::ensure_private_dir(dir);
}

/// Atomic private write: unique temporary, fsync, mode 0600, then rename.
pub fn write_private(path: &Path, content: &str) -> std::io::Result<()> {
    ov_config_core::atomic_write::atomic_write(path, content, 0o600).map_err(std::io::Error::other)
}

/// [`write_private`] under an exclusive lock on `<file>.lock`, so concurrent
/// dashboard writers serialise their read-modify-write (the `keys.json` cut to
/// one key on 5 Dec). Same intent as `safe_file.py`.
pub fn write_locked(path: &Path, content: &str) -> std::io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_file_name(format!("{name}.lock")))?;
    lock.lock()?;
    let result = write_private(path, content);
    let _ = lock.unlock();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn locked_writes_from_many_threads_never_truncate() {
        fn run(path: PathBuf, big: String) {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let (path, big) = (path.clone(), big.clone());
                    std::thread::spawn(move || {
                        for _ in 0..20 {
                            write_locked(&path, &big).unwrap();
                        }
                    })
                })
                .collect();
            for handle in handles {
                handle.join().unwrap();
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys.json");
        let big = format!("[{}]", vec!["\"k\""; 200].join(","));
        run(path.clone(), big.clone());
        assert_eq!(fs::read_to_string(&path).unwrap(), big);
    }
}
