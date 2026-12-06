//! Per-(key, model) and per-model health learned from real traffic.

use std::collections::VecDeque;

use serde_json::{Value, json};

/// Python's `round(x, n)` for the values here (correctly rounded decimal conversion).
fn round_to(x: f64, decimals: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.decimals$}").parse::<f64>().unwrap_or(x)
}

fn median(values: &VecDeque<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut s: Vec<f64> = values.iter().copied().collect();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(s[s.len() / 2])
}

/// Port of `proxy_state.KeyModelHealth`.
#[derive(Clone, Debug, Default)]
pub struct KeyModelHealth {
    pub requests: i64,
    pub success: i64,
    pub ttfts: VecDeque<f64>,
    pub consecutive_failures: i64,
}

impl KeyModelHealth {
    pub fn new() -> Self {
        Self {
            requests: 0,
            success: 0,
            ttfts: VecDeque::with_capacity(20),
            consecutive_failures: 0,
        }
    }

    /// Append a TTFT sample, keeping `deque(maxlen=20)`.
    pub fn push_ttft(&mut self, value: f64) {
        if self.ttfts.len() >= 20 {
            self.ttfts.pop_front();
        }
        self.ttfts.push_back(value);
    }

    /// 0..1, higher is better. No data yet → neutral 0.5 (no bias).
    pub fn score(&self) -> f64 {
        if self.requests == 0 {
            return 0.5;
        }
        let success_rate = self.success as f64 / self.requests as f64;
        let latency_penalty = match median(&self.ttfts) {
            Some(m) => (m / 30.0).min(1.0),
            None => 0.0,
        };
        0.6 * success_rate + 0.4 * (1.0 - latency_penalty)
    }

    /// Port of `as_dict`.
    pub fn as_dict(&self) -> Value {
        json!({
            "requests": self.requests,
            "success": self.success,
            "median_ttft": match median(&self.ttfts) { Some(m) => Value::from(round_to(m, 1)), None => Value::Null },
            "consecutive_failures": self.consecutive_failures,
            "score": round_to(self.score(), 2),
        })
    }
}

/// Port of `proxy_state.ModelHealth` and its circuit breaker.
#[derive(Clone, Debug, Default)]
pub struct ModelHealth {
    pub requests: i64,
    pub success: i64,
    pub gateway_timeouts: i64,
    pub rate_limited: i64,
    pub too_slow: i64,
    pub ttfts: VecDeque<f64>,
    pub warned_at: f64,
    pub consecutive_failures: i64,
    pub circuit_opened_at: f64,
}

/// Circuit breaker: open after this many consecutive failures.
pub const CIRCUIT_OPEN_AFTER: i64 = 3;
/// Auto-reset after this many seconds (allow the model to recover).
pub const CIRCUIT_RESET_AFTER: f64 = 120.0;

impl ModelHealth {
    pub fn new() -> Self {
        Self {
            requests: 0,
            success: 0,
            gateway_timeouts: 0,
            rate_limited: 0,
            too_slow: 0,
            ttfts: VecDeque::with_capacity(20),
            warned_at: 0.0,
            consecutive_failures: 0,
            circuit_opened_at: 0.0,
        }
    }

    /// Port of the `is_circuit_open` property. Like the Python property it may reset the
    /// breaker when the cooldown has elapsed, so it takes `&mut self`.
    pub fn is_circuit_open(&mut self, now: f64) -> bool {
        if self.consecutive_failures < CIRCUIT_OPEN_AFTER {
            return false;
        }
        if now - self.circuit_opened_at > CIRCUIT_RESET_AFTER {
            self.consecutive_failures = 0;
            self.circuit_opened_at = 0.0;
            return false;
        }
        true
    }

    /// Append a TTFT sample, keeping `deque(maxlen=20)`.
    pub fn push_ttft(&mut self, value: f64) {
        if self.ttfts.len() >= 20 {
            self.ttfts.pop_front();
        }
        self.ttfts.push_back(value);
    }

    pub fn record_failure(&mut self, now: f64) {
        self.consecutive_failures += 1;
        if self.consecutive_failures == CIRCUIT_OPEN_AFTER {
            self.circuit_opened_at = now;
        }
    }

    pub fn record_success_reset(&mut self) {
        self.consecutive_failures = 0;
        self.circuit_opened_at = 0.0;
    }

    pub fn median_ttft(&self) -> f64 {
        median(&self.ttfts).unwrap_or(0.0)
    }

    pub fn failure_rate(&self) -> f64 {
        if self.requests == 0 {
            return 0.0;
        }
        1.0 - (self.success as f64 / self.requests as f64)
    }

    /// Port of `as_dict`. May reset the breaker, like the Python property it reads.
    pub fn as_dict(&mut self, now: f64) -> Value {
        let circuit_open = self.is_circuit_open(now);
        json!({
            "requests": self.requests,
            "success": self.success,
            "gateway_timeouts": self.gateway_timeouts,
            "rate_limited": self.rate_limited,
            "too_slow": self.too_slow,
            "median_ttft": round_to(self.median_ttft(), 1),
            "failure_rate": round_to(self.failure_rate(), 2),
            "circuit_open": circuit_open,
            "consecutive_failures": self.consecutive_failures,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_model_score_is_neutral_without_data() {
        let h = KeyModelHealth::new();
        assert_eq!(h.score(), 0.5);
    }

    #[test]
    fn key_model_score_folds_success_and_latency() {
        let mut h = KeyModelHealth::new();
        h.requests = 2;
        h.success = 1;
        h.ttfts.push_back(3.0);
        // 0.6 * 0.5 + 0.4 * (1 - 3/30) = 0.3 + 0.36 = 0.66
        assert!((h.score() - 0.66).abs() < 1e-12);
    }

    #[test]
    fn circuit_opens_after_three_failures_and_resets() {
        let mut h = ModelHealth::new();
        h.record_failure(100.0);
        h.record_failure(101.0);
        h.record_failure(102.0);
        assert!(h.is_circuit_open(103.0));
        assert!(!h.is_circuit_open(102.0 + 121.0));
        assert_eq!(h.consecutive_failures, 0);
    }
}
