//! Upstream endpoints and transport switches (`config.upstream_endpoints`,
//! `config.upstream_http2`, `config.outbound_proxy`).

use std::path::Path;

use serde_json::Value;

pub const UPSTREAM_BASE: &str = "https://integrate.api.nvidia.com/v1/";

/// Environment beats file beats the NVIDIA default; order is preserved.
pub fn upstream_endpoints(config_dir: &Path) -> Vec<String> {
    let normalize = |endpoint: &str| format!("{}/", endpoint.trim().trim_end_matches('/'));
    if let Ok(raw) = std::env::var("OPENVIDIA_UPSTREAM_ENDPOINTS") {
        let list: Vec<String> = raw
            .split(',')
            .map(str::trim)
            .filter(|endpoint| !endpoint.is_empty())
            .map(normalize)
            .collect();
        if !list.is_empty() {
            return list;
        }
    }
    let from_file = std::fs::read_to_string(config_dir.join("endpoints.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.get("endpoints").cloned())
        .and_then(|value| match value {
            Value::Array(items) => Some(
                items
                    .iter()
                    .filter_map(|item| {
                        item.as_str()
                            .filter(|endpoint| !endpoint.trim().is_empty())
                            .map(normalize)
                    })
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .filter(|list| !list.is_empty());
    from_file.unwrap_or_else(|| vec![UPSTREAM_BASE.to_string()])
}

/// `OPENVIDIA_HTTP2` (default on).
pub fn http2_enabled() -> bool {
    let raw = std::env::var("OPENVIDIA_HTTP2").unwrap_or_else(|_| "1".into());
    !matches!(
        raw.trim().to_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

/// `_TIMEOUT_DEFAULTS` (`config.py:57`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timeouts {
    pub connect: f64,
    pub read: f64,
    pub write: f64,
    pub pool: f64,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: 5.0,
            read: 180.0,
            write: 30.0,
            pool: 240.0,
        }
    }
}

/// `httpx_timeout_kwargs`: file values replace the matching defaults. A non-numeric
/// or non-finite value is ignored; a malformed file leaves every default in place.
pub fn timeouts(config_dir: &Path) -> Timeouts {
    let mut out = Timeouts::default();
    let Ok(text) = std::fs::read_to_string(config_dir.join("timeouts.json")) else {
        return out;
    };
    let Ok(Value::Object(user)) = serde_json::from_str::<Value>(&text) else {
        return out;
    };
    for (key, slot) in [
        ("connect", &mut out.connect),
        ("read", &mut out.read),
        ("write", &mut out.write),
        ("pool", &mut out.pool),
    ] {
        if let Some(value) = user
            .get(key)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
        {
            *slot = value;
        }
    }
    out
}

/// `OPENVIDIA_OUTBOUND_PROXY`, then the usual proxy variables, then the file.
pub fn outbound_proxy(config_dir: &Path) -> Option<String> {
    [
        "OPENVIDIA_OUTBOUND_PROXY",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "https_proxy",
        "http_proxy",
    ]
    .iter()
    .filter_map(|name| std::env::var(name).ok())
    .find(|value| !value.is_empty())
    .or_else(|| {
        let value: Value = serde_json::from_str(
            &std::fs::read_to_string(config_dir.join("proxy_config.json")).ok()?,
        )
        .ok()?;
        value
            .get("outbound_proxy")?
            .as_str()
            .filter(|proxy| !proxy.is_empty())
            .map(str::to_string)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeouts_file_overrides_only_valid_numeric_values() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(timeouts(dir.path()), Timeouts::default());
        std::fs::write(
            dir.path().join("timeouts.json"),
            r#"{"connect": 9, "read": 240.5, "write": "x", "pool": -1}"#,
        )
        .unwrap();
        let t = timeouts(dir.path());
        assert_eq!(t.connect, 9.0);
        assert_eq!(t.read, 240.5);
        assert_eq!(t.write, 30.0);
        assert_eq!(t.pool, 240.0);
        std::fs::write(dir.path().join("timeouts.json"), "{broken").unwrap();
        assert_eq!(timeouts(dir.path()), Timeouts::default());
    }

    #[test]
    fn endpoints_fall_back_to_nvidia_and_are_normalized() {
        let dir = tempfile::tempdir().unwrap();
        // The environment variable is not set in tests: they must not mutate the environment.
        if std::env::var("OPENVIDIA_UPSTREAM_ENDPOINTS").is_err() {
            assert_eq!(upstream_endpoints(dir.path()), [UPSTREAM_BASE]);
            std::fs::write(
                dir.path().join("endpoints.json"),
                r#"{"endpoints": ["https://a.example/v1", " "]}"#,
            )
            .unwrap();
            assert_eq!(upstream_endpoints(dir.path()), ["https://a.example/v1/"]);
        }
    }
}
