//! Endpoint health: the 60 s blacklist of `upstream_router.py` upgraded to a
//! breaker with `Closed`/`Degraded`/`Open`/`HalfOpen` states and a
//! last-known-good-first ordering.
//!
//! Recovery is lazy: no background task. Reading after the open window gives
//! `HalfOpen`; the next recorded result decides (success closes, failure
//! reopens). Time uses `tokio::time::Instant`, so tests run on paused time.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

/// Seconds an endpoint stays out after a failure (`ENDPOINT_RETRY_AFTER`).
pub const ENDPOINT_RETRY_AFTER: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakerState {
    Closed,
    Degraded,
    Open,
    HalfOpen,
}

#[derive(Clone, Copy, Debug)]
pub struct BreakerConfig {
    /// Consecutive failures that open an endpoint. 1 equals today's behaviour.
    pub failure_threshold: u32,
    pub open_for: Duration,
}

impl Default for BreakerConfig {
    fn default() -> Self {
        Self {
            failure_threshold: 1,
            open_for: ENDPOINT_RETRY_AFTER,
        }
    }
}

#[derive(Clone, Debug)]
struct Entry {
    url: String,
    failures: u32,
    open_until: Option<Instant>,
}

#[derive(Debug)]
struct Inner {
    entries: Vec<Entry>,
    /// Index of the endpoint that answered last and has not failed since.
    last_good: Option<usize>,
}

/// One endpoint as reported to the dashboard.
#[derive(Clone, Debug, PartialEq)]
pub struct EndpointStatus {
    pub url: String,
    pub state: BreakerState,
    pub retry_in_s: f64,
}

#[derive(Debug)]
pub struct EndpointBreaker {
    cfg: BreakerConfig,
    inner: Mutex<Inner>,
}

fn normalize(endpoint: &str) -> String {
    format!("{}/", endpoint.trim_end_matches('/'))
}

fn state_of(e: &Entry, cfg: &BreakerConfig, now: Instant) -> BreakerState {
    match e.open_until {
        Some(until) if until > now => BreakerState::Open,
        Some(_) => BreakerState::HalfOpen,
        None if e.failures > 0 && e.failures < cfg.failure_threshold => BreakerState::Degraded,
        None => BreakerState::Closed,
    }
}

impl EndpointBreaker {
    pub fn new<S: AsRef<str>>(endpoints: &[S]) -> Self {
        Self::with_config(endpoints, BreakerConfig::default())
    }

    pub fn with_config<S: AsRef<str>>(endpoints: &[S], cfg: BreakerConfig) -> Self {
        let entries = endpoints
            .iter()
            .map(|e| Entry {
                url: normalize(e.as_ref()),
                failures: 0,
                open_until: None,
            })
            .collect();
        Self {
            cfg,
            inner: Mutex::new(Inner {
                entries,
                last_good: None,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn endpoints(&self) -> Vec<String> {
        self.lock().entries.iter().map(|e| e.url.clone()).collect()
    }

    pub fn state(&self, url: &str) -> Option<BreakerState> {
        self.state_at(url, Instant::now())
    }

    pub fn state_at(&self, url: &str, now: Instant) -> Option<BreakerState> {
        let g = self.lock();
        g.entries
            .iter()
            .find(|e| e.url == url)
            .map(|e| state_of(e, &self.cfg, now))
    }

    /// Endpoints to try, in order: the last-known-good one first, then the
    /// rest in configured order. An `Open` endpoint is never returned.
    pub fn candidates(&self) -> Vec<String> {
        self.candidates_at(Instant::now())
    }

    pub fn candidates_at(&self, now: Instant) -> Vec<String> {
        let g = self.lock();
        let usable = |i: usize| state_of(&g.entries[i], &self.cfg, now) != BreakerState::Open;
        let mut out = Vec::new();
        if let Some(i) = g.last_good.filter(|&i| i < g.entries.len() && usable(i)) {
            out.push(g.entries[i].url.clone());
        }
        for (i, e) in g.entries.iter().enumerate() {
            if usable(i) && Some(i) != g.last_good.filter(|_| !out.is_empty()) {
                out.push(e.url.clone());
            }
        }
        out
    }

    /// `healthy_endpoints() or endpoints` of the Python router: when every
    /// endpoint is open the configured ones are probed anyway.
    pub fn candidates_or_all(&self) -> Vec<String> {
        let c = self.candidates();
        if c.is_empty() { self.endpoints() } else { c }
    }

    /// Whole seconds until the soonest open endpoint may be tried, when none can
    /// be now. The value for a 503 `Retry-After` header.
    pub fn retry_after_s(&self) -> Option<u64> {
        let now = Instant::now();
        let g = self.lock();
        if g.entries.is_empty() {
            return None;
        }
        let mut soonest: Option<Duration> = None;
        for e in &g.entries {
            if state_of(e, &self.cfg, now) != BreakerState::Open {
                return None;
            }
            let left = e
                .open_until
                .map_or(Duration::ZERO, |u| u.saturating_duration_since(now));
            soonest = Some(soonest.map_or(left, |s| s.min(left)));
        }
        soonest.map(|d| d.as_secs() + u64::from(d.subsec_nanos() > 0))
    }

    fn index_of(g: &Inner, url: &str) -> Option<usize> {
        g.entries.iter().position(|e| url.starts_with(&e.url))
    }

    pub fn mark_failure(&self, url: &str) {
        self.mark_failure_at(url, Instant::now());
    }

    pub fn mark_failure_at(&self, url: &str, now: Instant) {
        let mut g = self.lock();
        let Some(i) = Self::index_of(&g, url) else {
            return;
        };
        let e = &mut g.entries[i];
        e.failures = e.failures.saturating_add(1);
        if e.failures >= self.cfg.failure_threshold {
            e.open_until = Some(now + self.cfg.open_for);
        }
        if g.last_good == Some(i) {
            g.last_good = None;
        }
    }

    pub fn mark_success(&self, url: &str) {
        let mut g = self.lock();
        let Some(i) = Self::index_of(&g, url) else {
            return;
        };
        g.entries[i].failures = 0;
        g.entries[i].open_until = None;
        g.last_good = Some(i);
    }

    pub fn snapshot(&self) -> Vec<EndpointStatus> {
        self.snapshot_at(Instant::now())
    }

    pub fn snapshot_at(&self, now: Instant) -> Vec<EndpointStatus> {
        let g = self.lock();
        g.entries
            .iter()
            .map(|e| EndpointStatus {
                url: e.url.clone(),
                state: state_of(e, &self.cfg, now),
                retry_in_s: e
                    .open_until
                    .map_or(0.0, |u| u.saturating_duration_since(now).as_secs_f64()),
            })
            .collect()
    }

    /// Port of `EndpointRouter.as_dict`: same keys as the Python dashboard payload.
    pub fn as_dict(&self) -> Value {
        let list: Vec<Value> = self
            .snapshot()
            .into_iter()
            .map(|s| {
                json!({
                    "url": s.url,
                    "healthy": s.state != BreakerState::Open,
                    "retry_in_s": s.retry_in_s,
                })
            })
            .collect();
        json!({ "endpoints": list })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::advance;

    const A: &str = "https://a.example/v1/";
    const B: &str = "https://b.example/v1/";

    #[tokio::test(start_paused = true)]
    async fn failure_opens_for_sixty_seconds_then_half_open() {
        let r = EndpointBreaker::new(&["https://a.example/v1", "https://b.example/v1/"]);
        assert_eq!(r.candidates(), [A, B]);
        r.mark_failure("https://a.example/v1/chat/completions");
        assert_eq!(r.state(A), Some(BreakerState::Open));
        assert_eq!(r.candidates(), [B]);
        advance(Duration::from_secs(59)).await;
        assert_eq!(r.candidates(), [B]);
        advance(Duration::from_secs(1)).await;
        assert_eq!(r.state(A), Some(BreakerState::HalfOpen));
        assert_eq!(r.candidates(), [A, B]);
    }

    #[tokio::test(start_paused = true)]
    async fn half_open_probe_decides() {
        let r = EndpointBreaker::new(&[A]);
        r.mark_failure(A);
        advance(Duration::from_secs(60)).await;
        assert_eq!(r.state(A), Some(BreakerState::HalfOpen));
        r.mark_failure(A);
        assert_eq!(r.state(A), Some(BreakerState::Open));
        advance(Duration::from_secs(60)).await;
        r.mark_success(A);
        assert_eq!(r.state(A), Some(BreakerState::Closed));
    }

    #[tokio::test(start_paused = true)]
    async fn threshold_gives_degraded_before_open() {
        let cfg = BreakerConfig {
            failure_threshold: 3,
            ..BreakerConfig::default()
        };
        let r = EndpointBreaker::with_config(&[A], cfg);
        r.mark_failure(A);
        assert_eq!(r.state(A), Some(BreakerState::Degraded));
        assert_eq!(r.candidates(), [A]);
        r.mark_failure(A);
        r.mark_failure(A);
        assert_eq!(r.state(A), Some(BreakerState::Open));
        r.mark_success(A);
        assert_eq!(r.state(A), Some(BreakerState::Closed));
    }

    /// One endpoint: same as today. No alternative host; callers still probe it
    /// and answer 503 with Retry-After while it is open.
    #[tokio::test(start_paused = true)]
    async fn single_endpoint_matches_python() {
        let r = EndpointBreaker::new(&[A]);
        r.mark_failure(A);
        assert!(r.candidates().is_empty());
        assert_eq!(r.candidates_or_all(), [A]);
        advance(Duration::from_secs(10)).await;
        assert_eq!(r.retry_after_s(), Some(50));
        r.mark_success(A);
        assert_eq!(r.candidates(), [A]);
        assert_eq!(r.retry_after_s(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn unknown_url_is_ignored() {
        let r = EndpointBreaker::new(&[A]);
        r.mark_failure("https://other.example/v1/x");
        r.mark_success("https://other.example/v1/x");
        assert_eq!(r.candidates(), [A]);
    }

    #[tokio::test(start_paused = true)]
    async fn as_dict_keeps_the_python_shape() {
        let r = EndpointBreaker::new(&[A]);
        r.mark_failure(A);
        advance(Duration::from_secs(10)).await;
        assert_eq!(
            r.as_dict(),
            json!({"endpoints":[{"url":A,"healthy":false,"retry_in_s":50.0}]})
        );
    }

    /// Criterion 6: last-known-good first; never an open endpoint.
    #[tokio::test(start_paused = true)]
    async fn last_known_good_goes_first_and_never_open() {
        let r = EndpointBreaker::new(&[A, B]);
        r.mark_success(B);
        assert_eq!(r.candidates(), [B, A]);
        r.mark_failure(B);
        assert_eq!(r.candidates(), [A]);
        advance(Duration::from_secs(60)).await;
        assert_eq!(r.candidates(), [A, B]);
        r.mark_success(B);
        r.mark_success(A);
        assert_eq!(r.candidates(), [A, B]);
        r.mark_failure(A);
        assert!(!r.candidates().contains(&A.to_string()));
    }
}
