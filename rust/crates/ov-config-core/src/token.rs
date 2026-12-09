//! The shared secret that authenticates the control plane (`config.control_token`).
//! The file is private (`0600`) and the token is at least 32 URL-safe characters.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::atomic_write;
use crate::error::ConfigError;
use crate::paths::ensure_private_dir;

pub fn control_token_path(config_dir: &Path) -> PathBuf {
    config_dir.join("control_token")
}

/// Read the control token or create one, mode `0600`.
pub fn control_token(config_dir: &Path) -> Result<String, ConfigError> {
    let path = control_token_path(config_dir);
    if let Ok(existing) = fs::read_to_string(&path) {
        let token = existing.trim().to_string();
        if token.len() >= 32 {
            return Ok(token);
        }
    }
    ensure_private_dir(config_dir)?;
    let token = random_token();
    atomic_write::atomic_write(&path, &format!("{token}\n"), 0o600)?;
    Ok(token)
}

fn random_token() -> String {
    // 32 random bytes from the OS, URL-safe without padding
    // (like `secrets.token_urlsafe(32)`).
    let mut bytes = [0u8; 32];
    let ok = fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes));
    if ok.is_err() {
        // Platforms without /dev/urandom: mix clock and pid. The file is private.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let mut x =
            now as u64 ^ u64::from(std::process::id()).rotate_left(32) ^ 0x9e37_79b9_7f4a_7c15;
        for byte in bytes.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *byte = (x >> 24) as u8;
        }
    }
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte))
            << (8 * (3 - chunk.len()));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_created_once_private_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let token = control_token(dir.path()).unwrap();
        assert!(token.len() >= 32);
        assert!(
            token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
        assert_eq!(control_token(dir.path()).unwrap(), token);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(control_token_path(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
