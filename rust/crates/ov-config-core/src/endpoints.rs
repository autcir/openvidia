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
