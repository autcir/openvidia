//! The slice of `config.py` the front door needs: directories, the key pool file,
//! the control token, upstream endpoints and the active model. Formats and
//! locations are the Python's, so both runtimes can share one configuration.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

pub const UPSTREAM_BASE: &str = "https://integrate.api.nvidia.com/v1/";

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Per-user configuration directory (not created here).
pub fn config_dir() -> PathBuf {
    if cfg!(windows) {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(home);
        return base.join("openvidia");
    }
    if cfg!(target_os = "macos") {
        return home()
            .join("Library")
            .join("Application Support")
            .join("openvidia");
    }
    match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x).join("openvidia"),
        None => home().join(".config").join("openvidia"),
    }
}

/// Per-user data directory (`config.data_dir()`, `config.py`): the failover log lives here.
pub fn data_dir() -> PathBuf {
    if cfg!(windows) {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join("AppData").join("Local"));
        return base.join("openvidia");
    }
    if cfg!(target_os = "macos") {
        return home()
            .join("Library")
            .join("Application Support")
            .join("openvidia");
    }
    match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x).join("openvidia"),
        None => home().join(".local").join("share").join("openvidia"),
    }
}

/// Create the directory with mode 0700 on Unix.
pub fn ensure_private_dir(dir: &Path) {
    let _ = fs::create_dir_all(dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
}

/// `keys.json`: a list of non-empty strings; anything else loads as no keys.
pub fn load_keys(dir: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(dir.join("keys.json")) else {
        return Vec::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(a))
            if a.iter()
                .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())) =>
        {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .collect()
        }
        _ => Vec::new(),
    }
}

fn random_token() -> String {
    // 32 random bytes from the OS, URL-safe without padding (like `secrets.token_urlsafe(32)`).
    let mut bytes = [0u8; 32];
    let ok = fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes));
    if ok.is_err() {
        // Platforms without /dev/urandom: mix clock and pid. The file is private (0600).
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let mut x =
            t as u64 ^ u64::from(std::process::id()).rotate_left(32) ^ 0x9e37_79b9_7f4a_7c15;
        for b in bytes.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x >> 24) as u8;
        }
    }
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n =
            chunk.iter().fold(0u32, |acc, b| (acc << 8) | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..=chunk.len() {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

pub fn control_token_path(dir: &Path) -> PathBuf {
    dir.join("control_token")
}

/// Read the control token (at least 32 chars) or create one, mode 0600.
pub fn control_token(dir: &Path) -> std::io::Result<String> {
    let p = control_token_path(dir);
    if let Ok(existing) = fs::read_to_string(&p) {
        let t = existing.trim().to_string();
        if t.len() >= 32 {
            return Ok(t);
        }
    }
    ensure_private_dir(dir);
    let token = random_token();
    write_private(&p, &format!("{token}\n"))?;
    Ok(token)
}

/// Write via a temporary file then rename, mode 0600 on Unix.
pub fn write_private(path: &Path, content: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(tmp, path)
}

/// [`write_private`] under an exclusive lock on `<file>.lock`, with a temporary name unique
/// to the process and an fsync before the rename. Concurrent writers (two dashboards, a
/// second process) serialise instead of truncating each other's temporary file
/// (the `keys.json` cut to one key on 5 Dec). Same intent as `safe_file.py`/`atomic_write`.
pub fn write_locked(path: &Path, content: &str) -> std::io::Result<()> {
    use std::io::Write;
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
    let tmp = path.with_file_name(format!("{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    let _ = lock.unlock();
    result
}

/// `OPENVIDIA_UPSTREAM_ENDPOINTS` (comma list), then `endpoints.json`, then NVIDIA.
pub fn upstream_endpoints(dir: &Path) -> Vec<String> {
    let norm = |e: &str| format!("{}/", e.trim().trim_end_matches('/'));
    if let Ok(raw) = std::env::var("OPENVIDIA_UPSTREAM_ENDPOINTS") {
        let list: Vec<String> = raw
            .split(',')
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(norm)
            .collect();
        if !list.is_empty() {
            return list;
        }
    }
    let from_file = fs::read_to_string(dir.join("endpoints.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("endpoints").cloned())
        .and_then(|v| match v {
            Value::Array(a) => Some(
                a.iter()
                    .filter_map(|e| e.as_str().filter(|s| !s.trim().is_empty()).map(norm))
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .filter(|l| !l.is_empty());
    from_file.unwrap_or_else(|| vec![UPSTREAM_BASE.to_string()])
}

/// `active_model` file, trimmed; empty when missing.
pub fn load_active_model(dir: &Path) -> String {
    fs::read_to_string(dir.join("active_model"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// First starred preset from `presets.json`, if any.
pub fn first_preset(dir: &Path) -> Option<String> {
    let v: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("presets.json")).ok()?).ok()?;
    v.as_array()?.first()?.as_str().map(str::to_string)
}

/// `OPENVIDIA_HTTP2` (default on) and `OPENVIDIA_OUTBOUND_PROXY` / `HTTPS_PROXY` / `HTTP_PROXY`.
pub fn http2_enabled() -> bool {
    let raw = std::env::var("OPENVIDIA_HTTP2").unwrap_or_else(|_| "1".into());
    !matches!(
        raw.trim().to_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

pub fn outbound_proxy(dir: &Path) -> Option<String> {
    [
        "OPENVIDIA_OUTBOUND_PROXY",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "https_proxy",
        "http_proxy",
    ]
    .iter()
    .filter_map(|n| std::env::var(n).ok())
    .find(|v| !v.is_empty())
    .or_else(|| {
        let v: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("proxy_config.json")).ok()?).ok()?;
        v.get("outbound_proxy")?
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_must_be_a_list_of_non_empty_strings() {
        let d = tempfile::tempdir().unwrap();
        assert!(load_keys(d.path()).is_empty());
        fs::write(d.path().join("keys.json"), r#"["a", " b "]"#).unwrap();
        assert_eq!(load_keys(d.path()), ["a", "b"]);
        fs::write(d.path().join("keys.json"), r#"["a", ""]"#).unwrap();
        assert!(load_keys(d.path()).is_empty());
        fs::write(d.path().join("keys.json"), r#"{"k": 1}"#).unwrap();
        assert!(load_keys(d.path()).is_empty());
    }

    #[test]
    fn token_is_created_once_private_and_reused() {
        let d = tempfile::tempdir().unwrap();
        let t = control_token(d.path()).unwrap();
        assert!(t.len() >= 32);
        assert!(
            t.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
        assert_eq!(control_token(d.path()).unwrap(), t);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(control_token_path(d.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn endpoints_fall_back_to_nvidia_and_are_normalized() {
        let d = tempfile::tempdir().unwrap();
        // The environment variable is not set in tests: they must not mutate the environment.
        if std::env::var("OPENVIDIA_UPSTREAM_ENDPOINTS").is_err() {
            assert_eq!(upstream_endpoints(d.path()), [UPSTREAM_BASE]);
            fs::write(
                d.path().join("endpoints.json"),
                r#"{"endpoints": ["https://a.example/v1", " "]}"#,
            )
            .unwrap();
            assert_eq!(upstream_endpoints(d.path()), ["https://a.example/v1/"]);
        }
    }

    #[test]
    fn active_model_and_presets() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(load_active_model(d.path()), "");
        fs::write(d.path().join("active_model"), "a/b\n").unwrap();
        assert_eq!(load_active_model(d.path()), "a/b");
        fs::write(d.path().join("presets.json"), r#"["x/y"]"#).unwrap();
        assert_eq!(first_preset(d.path()).as_deref(), Some("x/y"));
    }

    #[test]
    fn locked_writes_from_many_threads_never_truncate() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("keys.json");
        let big = format!("[{}]", vec!["\"k\""; 200].join(","));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let (p, big) = (p.clone(), big.clone());
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        write_locked(&p, &big).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(fs::read_to_string(&p).unwrap(), big);
    }
}
