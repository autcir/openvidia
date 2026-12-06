//! The one upstream client of the process and its timeouts, declared in one place.
//!
//! Values mirror `_TIMEOUT_DEFAULTS` in `openvidia/config.py:57`. They are copied here
//! (not imported) because `ov-config` is a PyO3 extension crate that cannot be linked
//! into a plain Rust binary; see the wave 2 outcome note.

use std::time::Duration;

use crate::upstream_utils::UpstreamGate;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Wait for the first byte and between chunks (httpx `read`).
pub const READ_TIMEOUT: Duration = Duration::from_secs(180);
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// httpx `pool`: time to wait for a free connection. reqwest has no equal knob.
pub const POOL_TIMEOUT: Duration = Duration::from_secs(240);
/// Per-attempt limit for an alternative provider (`provider_fallback._TIMEOUT_S`).
pub const PROVIDER_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct ClientConfig {
    pub connect: Duration,
    pub read: Duration,
    /// `OPENVIDIA_HTTP2`; false forces HTTP/1.1.
    pub http2: bool,
    /// Already resolved by the configuration layer (env + `proxy_config.json`).
    /// `None` means no proxy at all: the environment is not consulted again.
    pub outbound_proxy: Option<String>,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            connect: CONNECT_TIMEOUT,
            read: READ_TIMEOUT,
            http2: true,
            outbound_proxy: None,
        }
    }
}

pub fn build_client(cfg: &ClientConfig) -> Result<reqwest::Client, reqwest::Error> {
    let mut b = reqwest::Client::builder()
        .connect_timeout(cfg.connect)
        .read_timeout(cfg.read);
    if !cfg.http2 {
        b = b.http1_only();
    }
    b = match &cfg.outbound_proxy {
        Some(url) => b.proxy(reqwest::Proxy::all(url.as_str())?),
        None => b.no_proxy(),
    };
    b.build()
}

/// What an engine needs to talk upstream: the single client, the gate and the stream limits.
#[derive(Clone, Debug)]
pub struct Upstream {
    pub client: reqwest::Client,
    pub gate: UpstreamGate,
    pub first_byte: Duration,
    pub between_chunks: Duration,
}

impl Upstream {
    pub fn new(cfg: &ClientConfig) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: build_client(cfg)?,
            gate: UpstreamGate::default(),
            first_byte: cfg.read,
            between_chunks: cfg.read,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_config_py() {
        assert_eq!(CONNECT_TIMEOUT.as_secs(), 5);
        assert_eq!(READ_TIMEOUT.as_secs(), 180);
        assert_eq!(WRITE_TIMEOUT.as_secs(), 30);
        assert_eq!(POOL_TIMEOUT.as_secs(), 240);
        assert_eq!(PROVIDER_TIMEOUT.as_secs(), 30);
    }

    #[tokio::test]
    async fn upstream_builds_with_defaults() {
        let up = Upstream::new(&ClientConfig::default());
        assert!(up.is_ok());
        let up = up.ok();
        assert_eq!(up.map(|u| u.gate.limit()), Some(14));
    }
}
