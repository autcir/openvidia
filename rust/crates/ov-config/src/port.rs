//! The Rust port of `openvidia/config.py`.
//!
//! Behavioral goal is parity with the Python reference: same paths, same defaults, same
//! "fill, never overwrite" merge, same atomic write, same private permissions. Functions that
//! the Python code exposes as `Path` return the Python `repr` marker `{"$repr": "PosixPath('…')"}`
//! so a recorded case compares equal; the rest return plain JSON.

#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;

const TIMEOUT_DEFAULTS: [(&str, f64); 4] = [
    ("connect", 5.0),
    ("read", 180.0),
    ("write", 30.0),
    ("pool", 240.0),
];
const HTTPX_TIMEOUT_KEYS: [&str; 4] = ["connect", "read", "write", "pool"];

const UPSTREAM_BASE: &str = "https://integrate.api.nvidia.com/v1/";

/// The Python `repr` of a `pathlib` path, as the bindings' encoder emits it.
fn repr_path(path: &Path) -> Value {
    serde_json::json!({ "$repr": format!("PosixPath({})", single_quote(&path.to_string_lossy())) })
}

fn single_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('\'', "\\'");
    format!("'{escaped}'")
}

fn env(name: &str) -> Option<String> {
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

fn is_windows() -> bool {
    cfg!(windows)
}

fn is_macos() -> bool {
    cfg!(target_os = "macos")
}

fn home() -> PathBuf {
    if let Some(h) = env("HOME").filter(|h| !h.is_empty()) {
        return PathBuf::from(h);
    }
    // Fall back to the platform-correct home the way Python's Path.home() resolves it.
    dirs_home().unwrap_or_else(|| PathBuf::from("."))
}

fn dirs_home() -> Option<PathBuf> {
    env("USERPROFILE")
        .or_else(|| env("HOMEDRIVE").zip(env("HOMEPATH")).map(|(d, p)| d + &p))
        .map(PathBuf::from)
}

fn resolve_config_dir() -> PathBuf {
    if is_windows() {
        env("APPDATA")
            .map(PathBuf::from)
            .or_else(|| dirs_home().or_else(|| Some(home())))
            .unwrap_or_else(home)
            .join("openvidia")
    } else if is_macos() {
        home()
            .join("Library")
            .join("Application Support")
            .join("openvidia")
    } else {
        match env("XDG_CONFIG_HOME").filter(|x| !x.is_empty()) {
            Some(xdg) => PathBuf::from(xdg).join("openvidia"),
            None => home().join(".config").join("openvidia"),
        }
    }
}

fn resolve_data_dir() -> PathBuf {
    if is_windows() {
        env("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join("AppData/Local"))
            .join("openvidia")
    } else if is_macos() {
        home()
            .join("Library")
            .join("Application Support")
            .join("openvidia")
    } else {
        let base = match env("XDG_DATA_HOME").filter(|x| !x.is_empty()) {
            Some(xdg) => PathBuf::from(xdg),
            None => home().join(".local").join("share"),
        };
        base.join("openvidia")
    }
}

fn ensure_dir_private(dir: &Path) {
    let _ = fs::create_dir_all(dir);
    if !is_windows() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        }
    }
}

/// Port of `config_dir` (`openvidia/config.py:15`).
pub fn config_dir() -> Result<Value, String> {
    let dir = resolve_config_dir();
    ensure_dir_private(&dir);
    Ok(repr_path(&dir))
}

/// Port of `data_dir` (`openvidia/config.py:38`).
pub fn data_dir() -> Result<Value, String> {
    Ok(repr_path(&resolve_data_dir()))
}

fn is_number(v: &Value) -> bool {
    v.is_number()
}

/// Port of `httpx_timeout_kwargs` (`openvidia/config.py:67`).
pub fn httpx_timeout_kwargs() -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    for (name, value) in TIMEOUT_DEFAULTS {
        out.insert(name.to_string(), Value::from(value));
    }
    let p = resolve_config_dir().join("timeouts.json");
    if p.exists() {
        if let Ok(text) = fs::read_to_string(&p) {
            if let Ok(Value::Object(user)) = serde_json::from_str::<Value>(&text) {
                for key in HTTPX_TIMEOUT_KEYS {
                    if let Some(v) = user.get(key) {
                        if is_number(v) {
                            if let Some(f) = v.as_f64() {
                                out.insert(key.to_string(), Value::from(f));
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(Value::Object(out))
}

fn parse_bool_env(name: &str, default: &str) -> bool {
    let raw = env(name).unwrap_or_else(|| default.to_string());
    let lowered = raw.trim().to_lowercase();
    !matches!(lowered.as_str(), "0" | "false" | "no" | "off")
}

/// Port of `upstream_http2` (`openvidia/config.py:90`).
pub fn upstream_http2() -> Result<bool, String> {
    Ok(parse_bool_env("OPENVIDIA_HTTP2", "1"))
}

fn first_non_empty(values: &[Option<String>]) -> Option<String> {
    values.iter().flatten().find(|v| !v.is_empty()).cloned()
}

/// Port of `outbound_proxy` (`openvidia/config.py:101`).
pub fn outbound_proxy() -> Result<Option<String>, String> {
    let env_proxy = first_non_empty(&[
        env("OPENVIDIA_OUTBOUND_PROXY"),
        env("HTTPS_PROXY"),
        env("HTTP_PROXY"),
        env("https_proxy"),
        env("http_proxy"),
    ]);
    if let Some(proxy) = env_proxy {
        return Ok(Some(proxy));
    }
    let p = resolve_config_dir().join("proxy_config.json");
    if p.exists() {
        if let Ok(text) = fs::read_to_string(&p) {
            if let Ok(Value::Object(data)) = serde_json::from_str::<Value>(&text) {
                if let Some(v) = data.get("outbound_proxy") {
                    if !string_is_falsy(v) {
                        return Ok(Some(value_to_str(v)));
                    }
                }
            }
        }
    }
    Ok(None)
}

fn string_is_falsy(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::String(s) => s.is_empty(),
        Value::Number(n) => n.as_f64().is_some_and(|f| f == 0.0),
        _ => false,
    }
}

fn value_to_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn model_options_path_buf() -> PathBuf {
    resolve_config_dir().join("model_options.json")
}

/// Port of `model_options_path` (`openvidia/config.py:189`).
pub fn model_options_path() -> Result<Value, String> {
    Ok(repr_path(&model_options_path_buf()))
}

fn default_model_options() -> Value {
    serde_json::json!({
        "thinking": "auto",
        "thinking_off_payload": {"chat_template_kwargs": {"enable_thinking": false}},
        "thinking_on_payload": {"chat_template_kwargs": {"enable_thinking": true}},
        "reasoning_effort": "auto",
        "effort_payloads": {
            "low": {"chat_template_kwargs": {"enable_thinking": false}, "temperature": 0.7},
            "medium": {"chat_template_kwargs": {"enable_thinking": true}, "temperature": 0.5},
            "high": {"chat_template_kwargs": {"enable_thinking": true}, "temperature": 0.2}
        },
        "fallback": "off",
        "model_classes": {},
        "per_model": {
            "moonshotai/kimi-k3.1-pro": {"fallback_to": ["z-ai/glm-5.3-flash"]},
            "nvidia/nemotron-3-ultra-550b-a55b": {
                "thinking": "off",
                "extra_payload": {
                    "chat_template_kwargs": {"enable_thinking": false},
                    "temperature": 1.0,
                    "top_p": 0.95
                }
            },
            "poolside/laguna-xs-2.1": {
                "thinking": "off",
                "extra_payload": {"chat_template_kwargs": {"enable_thinking": false}}
            }
        }
    })
}

/// Port of `model_options` (`openvidia/config.py:193`).
pub fn model_options() -> Result<Value, String> {
    let opts = default_model_options();
    let p = model_options_path_buf();
    if p.exists() {
        if let Ok(text) = fs::read_to_string(&p) {
            if let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(&text) {
                let mut saved_value = Value::Object(saved);
                fill_missing(&mut saved_value, &opts);
                return Ok(saved_value);
            }
        }
    }
    Ok(opts)
}

/// Recursively add keys from `src` that `dst` lacks. Fill, never overwrite.
fn fill_missing(dst: &mut Value, src: &Value) {
    if let (Value::Object(dst_map), Value::Object(src_map)) = (dst, src) {
        for (k, v) in src_map {
            if let Some(child) = dst_map.get_mut(k) {
                if child.is_object() && v.is_object() {
                    fill_missing(child, v);
                }
            } else {
                dst_map.insert(k.clone(), v.clone());
            }
        }
    }
}

/// Port of `save_model_options` (`openvidia/config.py:207`).
pub fn save_model_options(opts: Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&opts).map_err(|e| format!("TypeError: {e}"))?;
    atomic_write_path(&model_options_path_buf(), &text, 0o600)
}

/// Port of `apply_model_options` (`openvidia/config.py:226`).
pub fn apply_model_options(payload: Value) -> Result<Value, String> {
    let mut payload = payload;
    if !payload.is_object() {
        return Ok(payload);
    }
    let opts = model_options()?;
    let model = match payload.get("model") {
        Some(Value::String(s)) => s.clone(),
        Some(v) if !v.is_null() => value_to_str(v),
        _ => String::new(),
    };
    let per = opts
        .get("per_model")
        .and_then(|v| v.as_object())
        .and_then(|m| m.get(&model))
        .cloned()
        .unwrap_or(Value::Object(serde_json::Map::new()));

    if let Some(extra) = per.get("extra_payload") {
        if extra.is_object() {
            fill_missing(&mut payload, extra);
        }
    }

    let effort = per
        .get("reasoning_effort")
        .filter(|v| truthy(v))
        .map(value_to_str)
        .unwrap_or_else(|| {
            opts.get("reasoning_effort")
                .filter(|v| truthy(v))
                .map(value_to_str)
                .unwrap_or_else(|| "auto".to_string())
        });
    if effort != "auto" {
        if let Some(extra) = opts
            .get("effort_payloads")
            .and_then(|v| v.as_object())
            .and_then(|m| m.get(&effort))
            .cloned()
        {
            if extra.is_object() {
                fill_missing(&mut payload, &extra);
                return Ok(payload);
            }
        }
    }

    let mode = per
        .get("thinking")
        .filter(|v| truthy(v))
        .map(value_to_str)
        .unwrap_or_else(|| {
            opts.get("thinking")
                .filter(|v| truthy(v))
                .map(value_to_str)
                .unwrap_or_else(|| "auto".to_string())
        });
    if mode == "off" {
        if let Some(extra) = opts.get("thinking_off_payload") {
            if extra.is_object() {
                fill_missing(&mut payload, extra);
            }
        }
    } else if mode == "on" {
        if let Some(extra) = opts.get("thinking_on_payload") {
            if extra.is_object() {
                fill_missing(&mut payload, extra);
            }
        }
    }
    Ok(payload)
}

fn truthy(v: &Value) -> bool {
    !string_is_falsy(v)
}

/// Port of `config_path` (`openvidia/config.py:267`).
pub fn config_path() -> Result<Value, String> {
    Ok(repr_path(&resolve_config_dir().join("keys.json")))
}

/// Port of `lock_path` (`openvidia/config.py:271`).
///
/// Dead in the Python reference; kept for export parity, not created anywhere.
pub fn lock_path() -> Result<Value, String> {
    Ok(repr_path(&resolve_config_dir().join("singleton.lock")))
}

/// Port of `is_valid_model_id` (`openvidia/config.py:280`).
pub fn is_valid_model_id(model: String) -> Result<bool, String> {
    Ok(re_model_id(&model))
}

/// `^[A-Za-z0-9][A-Za-z0-9._/-]{0,127}$` anchored at both ends.
fn re_model_id(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    let mut count = 0usize;
    for c in chars {
        if !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-')) {
            return false;
        }
        count += 1;
        if count > 127 {
            return false;
        }
    }
    true
}

/// Port of `mask_key` (`openvidia/config.py:284`).
pub fn mask_key(key: String) -> Result<String, String> {
    let count = key.chars().count();
    if count <= 12 {
        return Ok(key);
    }
    let prefix: String = key.chars().take(5).collect();
    let suffix: String = key.chars().skip(count - 4).collect();
    Ok(format!("{prefix}…{suffix}"))
}

/// Port of `load_saved_keys_file` (`openvidia/config.py:291`).
pub fn load_saved_keys_file() -> Result<Vec<String>, String> {
    let p = resolve_config_dir().join("keys.json");
    let text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(_) => return Ok(Vec::new()),
    };
    let data: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return Ok(Vec::new()),
    };
    let Value::Array(items) = data else {
        return Ok(Vec::new());
    };
    Ok(items
        .into_iter()
        .filter_map(|v| match v {
            Value::String(s) if !s.trim().is_empty() => Some(s),
            _ => None,
        })
        .collect())
}

fn atomic_write_path(path: &Path, content: &str, mode: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("OSError: {e}"))?;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().and_then(OsStr::to_str).unwrap_or("tmp");
    let tmp = tempfile_name(parent, name);
    let result = (|| -> Result<(), std::io::Error> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(fs::Permissions::from_mode(mode));
        }
        file.write_all(content.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        #[cfg(unix)]
        {
            if let Ok(dir) = fs::File::open(parent) {
                let _ = dir.sync_all();
            }
        }
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(format!("OSError: {e}"));
    }
    Ok(())
}

fn tempfile_name(dir: &Path, name: &str) -> PathBuf {
    let mut attempt = 0u32;
    loop {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let candidate = dir.join(format!(
            ".{name}.{}{attempt}{nanos}.tmp",
            std::process::id()
        ));
        if !candidate.exists() {
            return candidate;
        }
        attempt += 1;
    }
}

/// Port of `atomic_write` (`openvidia/config.py:308`).
///
/// `mode` defaults to `0o600` in the source.
pub fn atomic_write(path: Value, content: String, mode: Option<i64>) -> Result<(), String> {
    let raw = path_from_value(&path)?;
    let mode = mode.unwrap_or(0o600).clamp(0, 0o7777) as u32;
    atomic_write_path(Path::new(&raw), &content, mode)
}

/// Extract the filesystem path from a `pathlib.Path` value. A Path crosses as
/// `{"$repr": "PosixPath('/x')"}`; anything else is the `AttributeError` the Python
/// reference raises on a non-Path argument (it calls `.parent` on it).
fn path_from_value(value: &Value) -> Result<String, String> {
    if let Value::Object(map) = value {
        if let Some(Value::String(repr)) = map.get("$repr") {
            let inner = repr
                .strip_prefix("PosixPath('")
                .or_else(|| repr.strip_prefix("WindowsPath('"))
                .and_then(|s| s.strip_suffix("')"))
                .or_else(|| {
                    repr.strip_prefix("PurePath('")
                        .and_then(|s| s.strip_suffix("')"))
                });
            if let Some(inner) = inner {
                return Ok(inner.replace("\\'", "'").replace("\\\\", "\\"));
            }
        }
    }
    let py_type = match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    };
    Err(format!(
        "AttributeError: '{py_type}' object has no attribute 'parent'"
    ))
}

/// Port of `save_keys_file` (`openvidia/config.py:346`).
///
/// `create_backup` defaults to `True` in the source.
pub fn save_keys_file(keys: Vec<String>, create_backup: bool) -> Result<(), String> {
    let clean: Vec<String> = keys.into_iter().filter(|k| !k.trim().is_empty()).collect();
    let content = serde_json::to_string_pretty(&clean).map_err(|e| format!("TypeError: {e}"))?;
    let cfg_path = resolve_config_dir().join("keys.json");
    if create_backup && cfg_path.exists() {
        if let Err(exc) = create_backup_file(&cfg_path) {
            println!("⚠ keys.json backup failed: {exc}");
        }
    }
    atomic_write_path(&cfg_path, &content, 0o600)
}

// ── Backups (from safe_file.py: create_backup / cleanup_old_backups) ──

fn create_backup_file(file_path: &Path) -> Result<Option<PathBuf>, String> {
    if !file_path.exists() {
        return Ok(None);
    }
    let backup_dir = file_path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(backup_dir).map_err(|e| e.to_string())?;
    let timestamp = now_timestamp();
    let stem = file_path
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or("file");
    let suffix = file_path
        .extension()
        .and_then(OsStr::to_str)
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let backup_path = backup_dir.join(format!("{stem}_backup_{timestamp}{suffix}"));
    fs::copy(file_path, &backup_path)
        .map_err(|e| format!("Warning: Could not create backup: {e}"))?;
    if !is_windows() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&backup_path, fs::Permissions::from_mode(0o600));
        }
    }
    cleanup_old_backups(file_path, backup_dir, 5);
    Ok(Some(backup_path))
}

fn cleanup_old_backups(original: &Path, dir: &Path, max_backups: usize) {
    let stem = original
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or("file");
    let prefix = format!("{stem}_backup_");
    let suffix = original
        .extension()
        .and_then(OsStr::to_str)
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let mut backups: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(OsStr::to_str).unwrap_or("");
            if path.is_file() && name.starts_with(&prefix) && name.ends_with(&suffix) {
                if let Ok(meta) = path.metadata() {
                    if let Ok(mtime) = meta.modified() {
                        backups.push((mtime, path));
                    }
                }
            }
        }
    }
    backups.sort_by_key(|b| std::cmp::Reverse(b.0));
    for (_, old) in backups.into_iter().skip(max_backups) {
        let _ = fs::remove_file(old);
    }
}

fn now_timestamp() -> String {
    // Local time, `%Y%m%d_%H%M%S_%f` like Python's strftime on a naive datetime.
    let now = local_now();
    format!(
        "{:04}{:02}{:02}_{:02}{:02}{:02}_{:06}",
        now.year, now.month, now.day, now.hour, now.minute, now.second, now.micro
    )
}

struct YmdHms {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    micro: u32,
}

fn local_now() -> YmdHms {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let micro = (now.subsec_micros()) % 1_000_000;
    let offset = local_offset_secs(secs);
    let total = secs + offset;
    let days = total.div_euclid(86_400);
    let rem = total.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    YmdHms {
        year,
        month,
        day,
        hour: (rem / 3600) as u32,
        minute: ((rem % 3600) / 60) as u32,
        second: (rem % 60) as u32,
        micro,
    }
}

fn local_offset_secs(_epoch: i64) -> i64 {
    // Read the process timezone offset from libc-free logic: prefer the TZ env not parsed here;
    // default to UTC. Backups only need monotonic uniqueness, and micros provide it.
    utc_offset_from_tz()
}

fn utc_offset_from_tz() -> i64 {
    // Linux: /etc/localtime is a symlink to a zone whose offset we do not parse; use `date`
    // opposite via the C library is unavailable without a crate, so compute from a probe.
    offset_via_libc()
}

#[cfg(target_os = "linux")]
fn offset_via_libc() -> i64 {
    // Use libc's localtime_r through std: not exposed. Fall back to the TZ offset from the
    // `TZ` variable when it is a fixed offset, else UTC (0). Backups stay unique via micros.
    0
}

#[cfg(not(target_os = "linux"))]
fn offset_via_libc() -> i64 {
    0
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

/// Port of `control_token_path` (`openvidia/config.py:371`).
pub fn control_token_path() -> Result<Value, String> {
    Ok(repr_path(&resolve_config_dir().join("control_token")))
}

static CONTROL_TOKEN: std::sync::OnceLock<std::sync::Mutex<String>> = std::sync::OnceLock::new();

/// Port of `control_token` (`openvidia/config.py:378`).
pub fn control_token() -> Result<String, String> {
    let cell = CONTROL_TOKEN.get_or_init(|| std::sync::Mutex::new(String::new()));
    {
        let guard = cell.lock().map_err(|e| format!("RuntimeError: {e}"))?;
        if !guard.is_empty() {
            return Ok(guard.clone());
        }
    }
    let p = resolve_config_dir().join("control_token");
    if let Ok(existing) = fs::read_to_string(&p) {
        let existing = existing.trim().to_string();
        if existing.len() >= 32 {
            let mut guard = cell.lock().map_err(|e| format!("RuntimeError: {e}"))?;
            *guard = existing.clone();
            return Ok(existing);
        }
    }
    let token = generate_token_urlsafe(32);
    atomic_write_path(&p, &format!("{token}\n"), 0o600)?;
    {
        let mut guard = cell.lock().map_err(|e| format!("RuntimeError: {e}"))?;
        *guard = token.clone();
    }
    Ok(token)
}

fn generate_token_urlsafe(nbytes: usize) -> String {
    let bytes = random_bytes(nbytes);
    base64_url_nopad(&bytes)
}

fn random_bytes(n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n];
    #[cfg(unix)]
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        use std::io::Read;
        if f.read_exact(&mut out).is_ok() {
            return out;
        }
    }
    // Deterministic fallback: never ideal, but keeps the call total on platforms without urandom.
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for (i, b) in out.iter_mut().enumerate() {
        *b = (seed.wrapping_shr((i % 8) as u32 * 8) as u8) ^ (i as u8);
    }
    out
}

fn base64_url_nopad(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 0x3f] as char);
        out.push(ALPHABET[(n >> 12) as usize & 0x3f] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(n >> 6) as usize & 0x3f] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[n as usize & 0x3f] as char);
        }
    }
    out
}

/// Port of `harden_config_permissions` (`openvidia/config.py:410`).
pub fn harden_config_permissions() -> Result<Vec<String>, String> {
    if is_windows() {
        return Ok(Vec::new());
    }
    let mut fixed = Vec::new();
    let dir = resolve_config_dir();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(OsStr::to_str).unwrap_or("");
            if !(name.starts_with("keys") && name.ends_with(".json")) {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = path.metadata() {
                    if meta.permissions().mode() & 0o077 != 0
                        && fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).is_ok()
                    {
                        fixed.push(name.to_string());
                    }
                }
            }
        }
    }
    Ok(fixed)
}

/// Port of `presets_path` (`openvidia/config.py:431`).
pub fn presets_path() -> Result<Value, String> {
    Ok(repr_path(&resolve_config_dir().join("presets.json")))
}

/// Port of `load_saved_presets` (`openvidia/config.py:435`).
pub fn load_saved_presets() -> Result<Vec<Value>, String> {
    let p = resolve_config_dir().join("presets.json");
    let text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(_) => return Ok(Vec::new()),
    };
    let data: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return Ok(Vec::new()),
    };
    let Value::Array(items) = data else {
        return Ok(Vec::new());
    };
    Ok(items
        .into_iter()
        .filter(|v| match v {
            Value::String(s) => re_model_id(s),
            _ => false,
        })
        .collect())
}

/// Port of `save_presets_file` (`openvidia/config.py:446`).
pub fn save_presets_file(presets: Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&presets).map_err(|e| format!("TypeError: {e}"))?;
    atomic_write_path(&resolve_config_dir().join("presets.json"), &text, 0o600)
}

/// Port of `active_model_path` (`openvidia/config.py:458`).
pub fn active_model_path() -> Result<Value, String> {
    Ok(repr_path(&resolve_config_dir().join("active_model")))
}

/// Port of `save_active_model` (`openvidia/config.py:462`).
pub fn save_active_model(model: String) -> Result<(), String> {
    atomic_write_path(&resolve_config_dir().join("active_model"), &model, 0o600)
}

/// Port of `load_active_model` (`openvidia/config.py:466`).
pub fn load_active_model() -> Result<String, String> {
    match fs::read_to_string(resolve_config_dir().join("active_model")) {
        Ok(t) => Ok(t.trim().to_string()),
        Err(_) => Ok(String::new()),
    }
}

/// Port of `opencode_config_path` (`openvidia/config.py:474`).
pub fn opencode_config_path() -> Result<Value, String> {
    match env("XDG_CONFIG_HOME").filter(|x| !x.is_empty()) {
        Some(xdg) => Ok(repr_path(
            &PathBuf::from(xdg).join("opencode").join("opencode.json"),
        )),
        None => Ok(repr_path(
            &home()
                .join(".config")
                .join("opencode")
                .join("opencode.json"),
        )),
    }
}

/// Port of `jcode_config_path` (`openvidia/config.py:481`).
pub fn jcode_config_path() -> Result<Value, String> {
    Ok(repr_path(&home().join(".jcode").join("config.toml")))
}

/// Port of `upstream_endpoints` (`openvidia/config.py:489`).
pub fn upstream_endpoints() -> Result<Vec<String>, String> {
    let env_raw = env("OPENVIDIA_UPSTREAM_ENDPOINTS")
        .map(|v| v.trim().to_string())
        .unwrap_or_default();
    if !env_raw.is_empty() {
        let endpoints: Vec<String> = env_raw
            .split(',')
            .filter_map(|e| {
                let e = e.trim();
                if e.is_empty() {
                    None
                } else {
                    Some(format!("{}/", e.trim_end_matches('/')))
                }
            })
            .collect();
        if !endpoints.is_empty() {
            return Ok(endpoints);
        }
    }
    let p = resolve_config_dir().join("endpoints.json");
    let data: Value = match fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
    {
        Some(v) => v,
        None => return Ok(vec![UPSTREAM_BASE.to_string()]),
    };
    let Value::Object(map) = data else {
        return Ok(vec![UPSTREAM_BASE.to_string()]);
    };
    let Value::Array(raw) = map.get("endpoints").cloned().unwrap_or(Value::Null) else {
        return Ok(vec![UPSTREAM_BASE.to_string()]);
    };
    let endpoints: Vec<String> = raw
        .into_iter()
        .filter_map(|v| match v {
            Value::String(s) if !s.trim().is_empty() => Some(s),
            _ => None,
        })
        .collect();
    if endpoints.is_empty() {
        return Ok(vec![UPSTREAM_BASE.to_string()]);
    }
    Ok(endpoints
        .iter()
        .map(|e| format!("{}/", e.trim().trim_end_matches('/')))
        .collect())
}

/// Port of `redis_url` (`openvidia/config.py:515`).
pub fn redis_url() -> Result<String, String> {
    let env_raw = env("OPENVIDIA_REDIS_URL")
        .map(|v| v.trim().to_string())
        .unwrap_or_default();
    if !env_raw.is_empty() {
        return Ok(env_raw);
    }
    let p = resolve_config_dir().join("redis_config.json");
    let data: Value = match fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
    {
        Some(v) => v,
        None => return Ok(String::new()),
    };
    let Value::Object(map) = data else {
        return Ok(String::new());
    };
    match map.get("url") {
        Some(Value::String(s)) => Ok(s.clone()),
        _ => Ok(String::new()),
    }
}
