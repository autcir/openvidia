//! `ProxyState`, `ProxyStats`, `KeyState` and `KeyUsage`: the in-memory state of one proxy node.
//!
//! The port keeps every constant and every branch of `openvidia/proxy_state.py`. The Python
//! object is bound to an asyncio loop and an SSE listener set; those two live in the PyO3 layer
//! (`lib.rs`), not here. Time is always an explicit `now` so the logic is deterministic.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{Value, json};

use crate::cooldown::KeyCooldown;
use crate::health::{KeyModelHealth, ModelHealth};
use crate::redact::redact_all;
use crate::rpm::RpmTracker;
use crate::{
    ADAPTIVE_429_FACTOR, ADAPTIVE_COOLDOWN_MAX, ADAPTIVE_FLOOR_RPM, ADAPTIVE_REHAB_STEP,
    DEFAULT_COOLDOWN, MAX_RPM, POOL_429_DISTINCT_KEYS, POOL_429_WINDOW, POOL_THROTTLE_PAUSE,
    cooldown_for_status,
};

const LOG_CAPACITY: usize = 500;

/// Per-key validity, cooldown and weighted-load tracking.
#[derive(Clone, Debug)]
pub struct KeyState {
    pub key: String,
    pub is_valid: bool,
    pub cooldown_until: f64,
    pub last_error: String,
    pub in_flight: i64,
    pub last_success_at: f64,
    pub last_failure_at: f64,
    pub consecutive_failures: i64,
}

impl KeyState {
    pub fn new(key: String) -> Self {
        Self {
            key,
            is_valid: true,
            cooldown_until: 0.0,
            last_error: String::new(),
            in_flight: 0,
            last_success_at: 0.0,
            last_failure_at: 0.0,
            consecutive_failures: 0,
        }
    }
}

/// Per-key usage counters for the dashboard.
#[derive(Clone, Debug, Default)]
pub struct KeyUsage {
    pub requests: i64,
    pub success: i64,
    pub failed: i64,
    pub last_used: f64,
    pub last_error: String,
}

/// Aggregate counters, mirroring `proxy_state.ProxyStats`.
#[derive(Clone, Debug)]
pub struct ProxyStats {
    pub requests: i64,
    pub rotations: i64,
    pub success: i64,
    pub current_index: i64,
    pub active_key_index: i64,
    pub key_usage: BTreeMap<String, KeyUsage>,
}

impl Default for ProxyStats {
    fn default() -> Self {
        Self::new(0)
    }
}

impl ProxyStats {
    pub fn new(current_index: i64) -> Self {
        Self {
            requests: 0,
            rotations: 0,
            success: 0,
            current_index,
            active_key_index: current_index,
            key_usage: BTreeMap::new(),
        }
    }

    /// Port of `record_key_usage`.
    pub fn record_key_usage(&mut self, key: &str, ok: bool, error: &str, now: f64) {
        let usage = self.key_usage.entry(key.to_string()).or_default();
        usage.requests += 1;
        usage.last_used = now;
        if ok {
            usage.success += 1;
        } else {
            usage.failed += 1;
            usage.last_error = error.to_string();
        }
    }
}

/// The upstream (NVIDIA) reachability snapshot.
#[derive(Clone, Debug)]
pub struct Upstream {
    pub status: String,
    pub latency_ms: f64,
    pub last_check: f64,
    pub detail: String,
}

impl Default for Upstream {
    fn default() -> Self {
        Self {
            status: "unknown".into(),
            latency_ms: 0.0,
            last_check: 0.0,
            detail: String::new(),
        }
    }
}

/// The whole shared state of one node, ported from `proxy_state.ProxyState`.
pub struct ProxyState {
    keys: Vec<String>,
    key_states: BTreeMap<String, KeyState>,
    pub stats: ProxyStats,
    pub port: i64,
    pub log_buffer: VecDeque<String>,
    pub log_events: VecDeque<Value>,
    log_sequence: i64,
    pub active_model: Option<String>,
    pub running: bool,
    pub cooldowns: BTreeMap<String, KeyCooldown>,
    pub rpm: BTreeMap<String, RpmTracker>,
    recent_429: VecDeque<(f64, String)>,
    pub pool_throttled_until: f64,
    pub model_health: BTreeMap<String, ModelHealth>,
    pub key_model_health: BTreeMap<(String, String), KeyModelHealth>,
    pub upstream: Upstream,
    /// True when the caller configured a Redis bus; `pending_events` then carries `_emit` output.
    pub redis_enabled: bool,
    pending_events: Vec<Value>,
}

impl ProxyState {
    /// Build the state. The Python `stats` and `log_cb` arguments are handled by the PyO3
    /// wrapper; here only the values the logic needs are kept.
    pub fn new(keys: Vec<String>, current_index: i64, port: i64, redis_enabled: bool) -> Self {
        let key_states = keys
            .iter()
            .cloned()
            .map(|k| (k.clone(), KeyState::new(k)))
            .collect();
        Self {
            keys: keys.clone(),
            key_states,
            stats: ProxyStats::new(current_index),
            port,
            log_buffer: VecDeque::with_capacity(LOG_CAPACITY),
            log_events: VecDeque::with_capacity(LOG_CAPACITY),
            log_sequence: 0,
            active_model: None,
            running: true,
            cooldowns: BTreeMap::new(),
            rpm: BTreeMap::new(),
            recent_429: VecDeque::new(),
            pool_throttled_until: 0.0,
            model_health: BTreeMap::new(),
            key_model_health: BTreeMap::new(),
            upstream: Upstream::default(),
            redis_enabled,
            pending_events: Vec::new(),
        }
    }

    pub fn keys(&self) -> &[String] {
        &self.keys
    }

    pub fn key_state(&self, key: &str) -> Option<&KeyState> {
        self.key_states.get(key)
    }

    pub fn key_state_mut(&mut self, key: &str) -> Option<&mut KeyState> {
        self.key_states.get_mut(key)
    }

    /// Snapshot of `_key_states`, matching the read-only `key_states` property.
    pub fn key_states(&self) -> BTreeMap<String, KeyState> {
        self.key_states.clone()
    }

    /// Port of the `keys` setter: replace the pool, carrying over state for keys that remain,
    /// and prune every map keyed by the API string.
    pub fn set_keys(&mut self, new_keys: Vec<String>) {
        let mut updated: BTreeMap<String, KeyState> = BTreeMap::new();
        for key in &new_keys {
            let state = match self.key_states.get(key) {
                Some(existing) => existing.clone(),
                None => KeyState::new(key.clone()),
            };
            updated.insert(key.clone(), state);
        }
        self.keys = new_keys;
        self.key_states = updated;
        let live: BTreeSet<String> = self.keys.iter().cloned().collect();
        self.cooldowns.retain(|k, _| live.contains(k));
        self.rpm.retain(|k, _| live.contains(k));
        self.stats.key_usage.retain(|k, _| live.contains(k));
    }

    /// Port of `set_upstream_status`.
    pub fn set_upstream_status(&mut self, status: &str, latency_ms: f64, detail: &str, now: f64) {
        self.upstream = Upstream {
            status: status.to_string(),
            latency_ms: (latency_ms * 10.0).round() / 10.0,
            last_check: now,
            detail: detail.to_string(),
        };
    }

    /// Port of `log_cb` minus the SSE listener fan-out. Returns the redacted line so the PyO3
    /// wrapper can call the user's callback.
    pub fn log(&mut self, message: &str, now: f64) -> String {
        let msg = redact_all(message);
        self.log_sequence += 1;
        let event = json!({
            "id": self.log_sequence,
            "msg": msg,
            "timestamp": now,
        });
        self.log_buffer.push_back(msg.clone());
        if self.log_buffer.len() > LOG_CAPACITY {
            self.log_buffer.pop_front();
        }
        self.log_events.push_back(event);
        if self.log_events.len() > LOG_CAPACITY {
            self.log_events.pop_front();
        }
        msg
    }

    /// Number of log lines produced so far; the PyO3 edge flushes the new ones to `log_cb`.
    pub fn log_sequence(&self) -> i64 {
        self.log_sequence
    }

    /// Redacted messages with a sequence id greater than `since`, oldest first.
    pub fn logs_since(&self, since: i64) -> Vec<String> {
        self.log_events
            .iter()
            .filter(|event| event["id"].as_i64().is_some_and(|id| id > since))
            .filter_map(|event| event["msg"].as_str().map(str::to_string))
            .collect()
    }

    /// Port of `set_cooldown`.
    pub fn set_cooldown(&mut self, key: &str, reason: &str, duration: f64, status: i64, now: f64) {
        let until = now + duration;
        self.cooldowns.insert(
            key.to_string(),
            KeyCooldown::new(until, reason.to_string(), status),
        );
        self.emit(
            "cooldown",
            json!({"key": key, "until": until, "reason": reason, "status": status}),
        );
    }

    fn emit(&mut self, kind: &str, data: Value) {
        if !self.redis_enabled {
            return;
        }
        let mut event = data;
        if let Value::Object(ref mut map) = event {
            map.insert("kind".into(), Value::from(kind));
        }
        self.pending_events.push(event);
    }

    /// Drain the events `_emit` produced, for the Redis bus.
    pub fn take_pending_events(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.pending_events)
    }

    // ── Cooldown API ───────────────────────────────────────────────────────────────────

    pub fn is_key_on_cooldown(&self, key: &str, now: f64) -> bool {
        self.cooldowns.get(key).is_some_and(|cd| cd.active_at(now))
    }

    pub fn cooldown_remaining(&self, key: &str, now: f64) -> f64 {
        self.cooldowns
            .get(key)
            .map_or(0.0, |cd| cd.remaining_at(now))
    }

    pub fn cooldown_reason(&self, key: &str) -> &str {
        self.cooldowns.get(key).map_or("", |cd| cd.reason.as_str())
    }

    pub fn cooldown_status(&self, key: &str) -> i64 {
        self.cooldowns.get(key).map_or(0, |cd| cd.status)
    }

    pub fn clear_cooldown(&mut self, key: &str) {
        self.cooldowns.remove(key);
    }

    // ── Aggregate throttle ─────────────────────────────────────────────────────────────

    /// Port of `note_rate_limited`. Returns true when the pool has just been put on pause.
    pub fn note_rate_limited(&mut self, key: &str, now: f64) -> bool {
        self.recent_429.push_back((now, key.to_string()));
        let cutoff = now - POOL_429_WINDOW;
        while let Some((ts, _)) = self.recent_429.front() {
            if *ts < cutoff {
                self.recent_429.pop_front();
            } else {
                break;
            }
        }
        if now < self.pool_throttled_until {
            return false;
        }
        let distinct_count = {
            let distinct: BTreeSet<&str> =
                self.recent_429.iter().map(|(_, k)| k.as_str()).collect();
            distinct.len()
        };
        if distinct_count < POOL_429_DISTINCT_KEYS {
            return false;
        }
        self.pool_throttled_until = now + POOL_THROTTLE_PAUSE;
        self.emit("pool_throttle", json!({"until": self.pool_throttled_until}));
        let line = format!(
            "⏸ {} keys rate-limited within {:.0}s — this is an account-wide limit, not \
             per-key. Pausing {:.0}s instead of rotating (rotation cannot beat a shared quota).",
            distinct_count, POOL_429_WINDOW, POOL_THROTTLE_PAUSE
        );
        self.log(&line, now);
        true
    }

    pub fn pool_throttle_remaining(&self, now: f64) -> f64 {
        let r = self.pool_throttled_until - now;
        if r > 0.0 { r } else { 0.0 }
    }

    pub fn is_pool_throttled(&self, now: f64) -> bool {
        self.pool_throttle_remaining(now) > 0.0
    }

    // ── Failure handling ───────────────────────────────────────────────────────────────

    /// Port of `mark_key_failed`: set the cooldown and, on 429, tighten the RPM ceiling.
    pub fn mark_key_failed(
        &mut self,
        key: &str,
        status: i64,
        retry_after: Option<&str>,
        error_body: Option<&str>,
        now: f64,
    ) {
        let failures = {
            let ks = self.key_states.get_mut(key);
            match ks {
                Some(ks) => {
                    ks.last_failure_at = now;
                    ks.consecutive_failures += 1;
                    ks.consecutive_failures
                }
                None => 1,
            }
        };

        let mut error_details = if status != 0 {
            format!("HTTP {status}")
        } else {
            "connection error".to_string()
        };
        if let Some(body) = error_body {
            error_details.push_str(&format!(" (body: {})", first_chars(body, 100)));
        }

        let retry_text = retry_after.filter(|s| !s.is_empty());
        let mut learned_retry_after: Option<f64> = None;
        let duration: f64;
        let reason: String;

        if status == 429 {
            let mut multiplier: Option<f64> = None;
            let mut base_duration;
            if let Some(ra) = retry_text {
                match parse_float(ra) {
                    Some(value) => {
                        base_duration = value;
                        multiplier = Some(1.0);
                        learned_retry_after = Some(value);
                    }
                    None => base_duration = cooldown_for_status(429).unwrap_or(DEFAULT_COOLDOWN),
                }
            } else {
                base_duration = cooldown_for_status(429).unwrap_or(DEFAULT_COOLDOWN);
            }
            if multiplier.is_none() {
                base_duration =
                    cooldown_for_status(429).unwrap_or(DEFAULT_COOLDOWN) + jitter(now, key);
            }
            let failures_for_multiplier = if failures > 0 { failures } else { 1 };
            if multiplier.is_none() {
                multiplier = Some(if failures_for_multiplier <= 1 {
                    1.0
                } else {
                    ADAPTIVE_COOLDOWN_MAX
                });
            }
            duration = base_duration * multiplier.unwrap_or(1.0);
            let mut text = format!(
                "429 rate-limited (cooldown {duration:.0}s, attempt {failures_for_multiplier})"
            );
            if let Some(body) = error_body {
                text.push_str(&format!(" - {}", first_chars(body, 50)));
            }
            reason = text;
            self.note_rate_limited(key, now);
            let idx = key_index(&self.keys, key);
            let line = format!("⚠ key[{idx}] {reason}");
            self.log(&line, now);
            if self.key_states.contains_key(key) {
                let tracker = self.rpm.entry(key.to_string()).or_default();
                let ceil = if tracker.max_rpm != 0.0 {
                    tracker.max_rpm
                } else {
                    MAX_RPM as f64
                };
                tracker.max_rpm =
                    (ADAPTIVE_FLOOR_RPM as f64).max((ceil * ADAPTIVE_429_FACTOR).trunc());
                if let Some(learned) = learned_retry_after {
                    tracker.learn_from_retry_after(learned);
                }
            }
        } else if let Some(ra) = retry_text {
            duration = match parse_float(ra) {
                Some(value) => value,
                None => cooldown_for_status(status).unwrap_or(DEFAULT_COOLDOWN),
            };
            reason = format!("{error_details} (cooldown {duration:.0}s)");
        } else if let Some(base) = cooldown_for_status(status) {
            if !(status == 401 || status == 403) && failures > 1 {
                duration = base * ADAPTIVE_COOLDOWN_MAX;
                reason = format!("{error_details} (cooldown {duration:.0}s, attempt {failures})");
            } else {
                duration = base;
                reason = format!("{error_details} (cooldown {duration:.0}s)");
            }
        } else {
            duration = DEFAULT_COOLDOWN;
            reason = error_details.clone();
        }

        self.set_cooldown(key, &reason, duration, status, now);

        if matches!(status, 400 | 404 | 500 | 502 | 503) {
            let prefix = if status >= 500 {
                "⧉ error"
            } else {
                "⚠ error"
            };
            let idx = key_index(&self.keys, key);
            let line = format!("{prefix}: key[{idx}] {reason}");
            self.log(&line, now);
            if let Some(body) = error_body {
                let line = format!("  └─ Response body: {}", first_chars(body, 200));
                self.log(&line, now);
            }
        }

        if status == 401 || status == 403 {
            if let Some(ks) = self.key_states.get_mut(key) {
                ks.is_valid = false;
                ks.last_error = error_details.clone();
            }
            self.emit("key_invalid", json!({"key": key}));
            let line = format!("⚠ key marked INVALID ({error_details})");
            self.log(&line, now);
        } else {
            if let Some(ks) = self.key_states.get_mut(key) {
                ks.cooldown_until = now + duration;
                ks.last_error = reason;
            }
        }
    }

    /// Port of `restore_key`.
    pub fn restore_key(&mut self, key: &str, rehab_rpm: bool, now: f64) {
        self.clear_cooldown(key);
        if let Some(ks) = self.key_states.get_mut(key) {
            ks.cooldown_until = 0.0;
            ks.is_valid = true;
            ks.consecutive_failures = 0;
            ks.last_success_at = now;
        }
        if !rehab_rpm {
            return;
        }
        let tracker = match self.rpm.get_mut(key) {
            Some(t) => t,
            None => return,
        };
        if tracker.max_rpm != 0.0 && tracker.max_rpm < MAX_RPM as f64 {
            let new_ceiling = (MAX_RPM as f64).min(tracker.max_rpm + ADAPTIVE_REHAB_STEP as f64);
            tracker.max_rpm = if new_ceiling >= MAX_RPM as f64 {
                0.0
            } else {
                new_ceiling
            };
        }
    }
}

fn first_chars(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

fn parse_float(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok()
}

fn key_index(keys: &[String], key: &str) -> String {
    match keys.iter().position(|k| k == key) {
        Some(index) => index.to_string(),
        None => "?".to_string(),
    }
}

fn key_hash(key: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// `random.Random(int(now) ^ (hash(key) & 0xFFFFFFFF)).uniform(0.0, 10.0)`, with a stable hash
/// instead of Python's process-salted one. Only the 0..10 bound is contractual.
fn jitter(now: f64, key: &str) -> f64 {
    let seed = (now as i64 as u64) ^ (key_hash(key) & 0xFFFF_FFFF);
    let mut x = seed | 1;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    (x as f64 / u64::MAX as f64) * 10.0
}

impl ProxyState {
    // ── Per-(key, model) and per-model health ──────────────────────────────────────────

    /// Port of `record_key_model_result`.
    pub fn record_key_model_result(&mut self, key: &str, model: &str, ok: bool, ttft: Option<f64>) {
        if key.is_empty() || model.is_empty() {
            return;
        }
        let pair = (key.to_string(), model.to_string());
        let h = self.key_model_health.entry(pair).or_default();
        h.requests += 1;
        if ok {
            h.success += 1;
            if let Some(value) = ttft {
                h.push_ttft(value);
            }
        } else {
            h.consecutive_failures += 1;
        }
    }

    pub fn key_model_score(&self, key: &str, model: &str) -> f64 {
        let pair = (key.to_string(), model.to_string());
        self.key_model_health.get(&pair).map_or(0.5, |h| h.score())
    }

    /// Port of `apply_remote_event`.
    pub fn apply_remote_event(&mut self, event: &Value, now: f64) {
        let kind = event.get("kind").and_then(Value::as_str).unwrap_or("");
        let malformed = match kind {
            "cooldown" => {
                // `float(event.get("until") or 0)`: a falsy `until` becomes 0, and only then is
                // the key read, so an event without both keys is not malformed.
                let until = match event.get("until") {
                    None | Some(Value::Null) => Some(0.0),
                    Some(value) if !truthy(value) => Some(0.0),
                    other => value_to_f64(other),
                };
                match until {
                    None => true,
                    Some(until) if until > now => match event.get("key").and_then(Value::as_str) {
                        Some(key) => {
                            let reason = event
                                .get("reason")
                                .and_then(Value::as_str)
                                .unwrap_or("remote")
                                .to_string();
                            let status = value_to_i64(event.get("status")).unwrap_or(0);
                            self.cooldowns
                                .insert(key.to_string(), KeyCooldown::new(until, reason, status));
                            let short: String = key.chars().take(6).collect();
                            let line =
                                format!("🌐 remote cooldown: key[{short}…] until {until:.0}");
                            self.log(&line, now);
                            false
                        }
                        None => true,
                    },
                    Some(_) => false,
                }
            }
            "key_invalid" => {
                let key = event.get("key").and_then(Value::as_str).unwrap_or("");
                if let Some(ks) = self.key_states.get_mut(key) {
                    ks.is_valid = false;
                }
                false
            }
            "pool_throttle" => {
                let until = value_to_f64(event.get("until")).unwrap_or(0.0);
                if until > self.pool_throttled_until {
                    self.pool_throttled_until = until;
                }
                false
            }
            "model_circuit" => {
                let model = event.get("model").and_then(Value::as_str).unwrap_or("");
                let opened = event.get("opened").is_some_and(truthy);
                if opened {
                    let h = self.model_health.entry(model.to_string()).or_default();
                    h.consecutive_failures = h
                        .consecutive_failures
                        .max(crate::health::CIRCUIT_OPEN_AFTER);
                    h.circuit_opened_at = now;
                } else if let Some(h) = self.model_health.get_mut(model) {
                    h.record_success_reset();
                }
                false
            }
            _ => false,
        };
        if malformed {
            let text = serde_json::to_string(event).unwrap_or_default();
            let line = format!(
                "🌐 dropped malformed remote event: {}",
                first_chars(&text, 120)
            );
            self.log(&line, now);
        }
    }

    /// Port of `record_model_result`.
    pub fn record_model_result(
        &mut self,
        model: &str,
        ok: bool,
        status: i64,
        ttft: Option<f64>,
        too_slow: bool,
        now: f64,
    ) {
        if model.is_empty() {
            return;
        }
        let mut warn_line: Option<String> = None;
        let mut circuit_opened = false;
        {
            let h = self.model_health.entry(model.to_string()).or_default();
            h.requests += 1;
            if ok {
                h.success += 1;
                h.record_success_reset();
                if let Some(value) = ttft {
                    h.push_ttft(value);
                }
            } else {
                h.record_failure(now);
                circuit_opened = h.consecutive_failures == crate::health::CIRCUIT_OPEN_AFTER;
                if too_slow {
                    h.too_slow += 1;
                } else if matches!(status, 502..=504) {
                    h.gateway_timeouts += 1;
                } else if status == 429 {
                    h.rate_limited += 1;
                }
                if h.requests >= 4 && h.failure_rate() >= 0.5 && now - h.warned_at > 120.0 {
                    h.warned_at = now;
                    let mut detail: Vec<String> = Vec::new();
                    if h.gateway_timeouts != 0 {
                        detail.push(format!("{}× 503/504 provider down", h.gateway_timeouts));
                    }
                    if h.too_slow != 0 {
                        detail.push(format!("{}× timeout", h.too_slow));
                    }
                    if h.rate_limited != 0 {
                        detail.push(format!("{}× 429", h.rate_limited));
                    }
                    if h.median_ttft() != 0.0 {
                        detail.push(format!("TTFT ~{:.0}s", h.median_ttft()));
                    }
                    let suffix = if detail.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", detail.join(", "))
                    };
                    let circuit = if h.is_circuit_open(now) {
                        " 🔴 CIRCUIT OPEN"
                    } else {
                        ""
                    };
                    warn_line = Some(format!(
                        "⚠ {model}: {}/{} OK{}{}",
                        h.success, h.requests, suffix, circuit
                    ));
                }
            }
        }
        if circuit_opened {
            self.emit("model_circuit", json!({"model": model, "opened": true}));
        }
        if let Some(line) = warn_line {
            self.log(&line, now);
        }
    }

    pub fn is_model_circuit_open(&mut self, model: &str, now: f64) -> bool {
        match self.model_health.get_mut(model) {
            Some(h) => h.is_circuit_open(now),
            None => false,
        }
    }

    // ── RPM API ────────────────────────────────────────────────────────────────────────

    pub fn record_request(&mut self, key: &str, now: f64) {
        let tracker = self.rpm.entry(key.to_string()).or_default();
        tracker.record_at(now);
    }

    pub fn key_rpm(&mut self, key: &str, now: f64) -> i64 {
        self.rpm.get_mut(key).map_or(0, |t| t.count_at(now))
    }

    pub fn key_can_send_rpm(&mut self, key: &str, now: f64) -> bool {
        match self.rpm.get_mut(key) {
            Some(t) => t.can_send_at(MAX_RPM as f64, now),
            None => true,
        }
    }

    pub fn begin_in_flight(&mut self, key: &str) {
        if let Some(ks) = self.key_states.get_mut(key) {
            ks.in_flight += 1;
        }
    }

    pub fn end_in_flight(&mut self, key: &str) {
        if let Some(ks) = self.key_states.get_mut(key) {
            ks.in_flight = (ks.in_flight - 1).max(0);
        }
    }

    // ── Composite helpers ──────────────────────────────────────────────────────────────

    pub fn is_key_healthy(&self, key: &str, now: f64) -> bool {
        if let Some(ks) = self.key_states.get(key) {
            if !ks.is_valid {
                return false;
            }
        }
        !self.is_key_on_cooldown(key, now)
    }

    /// Port of `get_candidate_keys`: least-loaded-first, with the model score as a tie-break.
    pub fn get_candidate_keys(&mut self, model: Option<&str>, now: f64) -> Vec<(usize, String)> {
        let keys = self.keys.clone();
        let mut scored: Vec<(f64, f64, usize, String)> = Vec::new();
        let mut cooldown: Vec<(usize, String, f64)> = Vec::new();
        for (idx, key) in keys.iter().enumerate() {
            let valid = self.key_states.get(key).is_some_and(|ks| ks.is_valid);
            if !valid {
                continue;
            }
            if self.is_key_on_cooldown(key, now) {
                cooldown.push((idx, key.clone(), self.cooldown_remaining(key, now)));
                continue;
            }
            let (in_flight, failures) = match self.key_states.get(key) {
                Some(ks) => (ks.in_flight, ks.consecutive_failures),
                None => (0, 0),
            };
            let cost =
                (in_flight * 4) as f64 + self.key_rpm(key, now) as f64 + (failures * 8) as f64;
            let model_score = model.map_or(0.0, |m| self.key_model_score(key, m));
            scored.push((cost, -model_score, idx, key.clone()));
        }
        scored.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.cmp(&b.2))
        });
        let mut available: Vec<(usize, String)> = scored
            .into_iter()
            .map(|(_, _, idx, key)| (idx, key))
            .collect();
        if available.is_empty() && !cooldown.is_empty() {
            cooldown.sort_by(|a, b| a.2.total_cmp(&b.2));
            available = cooldown
                .into_iter()
                .map(|(idx, key, _)| (idx, key))
                .collect();
            self.log(
                "⚠ No active keys outside cooldown, reusing cooldown keys",
                now,
            );
        }
        if available.is_empty() {
            return Vec::new();
        }
        let next_index = available[0].0;
        self.stats.current_index = ((next_index as i64) + 1) % self.keys.len() as i64;
        self.stats.active_key_index = next_index as i64;
        available
    }

    /// Port of `count_live_candidates`.
    pub fn count_live_candidates(&mut self, now: f64) -> (i64, i64) {
        let keys = self.keys.clone();
        let mut live = 0;
        let mut valid = 0;
        for key in &keys {
            let is_valid = self.key_states.get(key).is_some_and(|ks| ks.is_valid);
            if !is_valid {
                continue;
            }
            valid += 1;
            if self.is_key_on_cooldown(key, now) {
                continue;
            }
            if !self.key_can_send_rpm(key, now) {
                continue;
            }
            live += 1;
        }
        (live, valid)
    }

    /// Port of `decay_stale_failures`.
    pub fn decay_stale_failures(&mut self, older_than: f64, now: f64) -> i64 {
        let mut decayed = 0;
        for ks in self.key_states.values_mut() {
            if ks.consecutive_failures != 0 && now - ks.last_failure_at > older_than {
                ks.consecutive_failures -= 1;
                decayed += 1;
            }
        }
        decayed
    }

    /// Port of `key_cooldown_info`.
    pub fn key_cooldown_info(&self, key: &str, now: f64) -> (f64, String) {
        if self.is_key_on_cooldown(key, now) {
            (
                self.cooldown_remaining(key, now),
                self.cooldown_reason(key).to_string(),
            )
        } else {
            (0.0, String::new())
        }
    }
}

fn value_to_f64(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => parse_float(s),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn value_to_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        Value::Bool(b) => Some(if *b { 1 } else { 0 }),
        _ => None,
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(keys: &[&str]) -> ProxyState {
        ProxyState::new(keys.iter().map(|k| k.to_string()).collect(), 0, 3940, false)
    }

    #[test]
    fn cooldown_by_status_and_adaptive_growth() {
        let mut s = state(&["a", "b", "c"]);
        s.mark_key_failed("a", 401, None, None, 100.0);
        assert!(s.cooldown_remaining("a", 100.0) > 3500.0);

        s.mark_key_failed("b", 429, None, None, 100.0);
        let b = s.cooldown_remaining("b", 100.0);
        assert!(b > 44.0 && b <= 75.0);

        s.mark_key_failed("c", 400, None, None, 100.0);
        assert!((s.cooldown_remaining("c", 100.0) - 60.0).abs() < 1e-9);

        let mut s = state(&["x", "y"]);
        s.mark_key_failed("x", 400, None, None, 100.0);
        let once = s.cooldown_remaining("x", 100.0);
        for _ in 0..3 {
            s.mark_key_failed("y", 400, None, None, 100.0);
        }
        let thrice = s.cooldown_remaining("y", 100.0);
        assert!(thrice > once);
        assert!(thrice <= 90.0 + 1e-9);
    }

    #[test]
    fn clear_and_restore() {
        let mut s = state(&["a"]);
        s.mark_key_failed("a", 429, None, None, 100.0);
        assert!(s.is_key_on_cooldown("a", 100.0));
        s.clear_cooldown("a");
        assert!(!s.is_key_on_cooldown("a", 100.0));
        assert_eq!(s.cooldown_remaining("a", 100.0), 0.0);

        s.mark_key_failed("a", 429, None, None, 100.0);
        s.key_state_mut("a").unwrap().consecutive_failures = 5;
        s.restore_key("a", true, 100.0);
        assert!(!s.is_key_on_cooldown("a", 100.0));
        let ks = s.key_state("a").unwrap();
        assert_eq!(ks.consecutive_failures, 0);
        assert!(ks.is_valid);
    }

    #[test]
    fn rpm_and_in_flight_tracking() {
        let mut s = state(&["a"]);
        assert_eq!(s.key_rpm("a", 100.0), 0);
        s.record_request("a", 100.0);
        s.record_request("a", 101.0);
        assert_eq!(s.key_rpm("a", 102.0), 2);
        assert!(s.key_can_send_rpm("a", 102.0));
        for _ in 0..MAX_RPM {
            s.record_request("a", 102.0);
        }
        assert!(!s.key_can_send_rpm("a", 102.0));

        s.begin_in_flight("a");
        s.begin_in_flight("a");
        assert_eq!(s.key_state("a").unwrap().in_flight, 2);
        s.end_in_flight("a");
        assert_eq!(s.key_state("a").unwrap().in_flight, 1);
        s.end_in_flight("a");
        assert_eq!(s.key_state("a").unwrap().in_flight, 0);
        s.end_in_flight("a");
        assert_eq!(s.key_state("a").unwrap().in_flight, 0);
    }

    #[test]
    fn candidate_selection_excludes_invalid_and_cooldown() {
        let mut s = state(&["a", "b", "c"]);
        assert_eq!(s.get_candidate_keys(None, 100.0).len(), 3);
        s.key_state_mut("a").unwrap().is_valid = false;
        let keys: Vec<String> = s
            .get_candidate_keys(None, 100.0)
            .into_iter()
            .map(|(_, k)| k)
            .collect();
        assert_eq!(keys.len(), 2);
        assert!(!keys.contains(&"a".to_string()));

        let mut s = state(&["a", "b"]);
        s.mark_key_failed("a", 429, None, None, 100.0);
        let keys: Vec<String> = s
            .get_candidate_keys(None, 100.0)
            .into_iter()
            .map(|(_, k)| k)
            .collect();
        assert_eq!(keys, vec!["b".to_string()]);
        assert!(s.is_key_on_cooldown("a", 100.0));
    }

    #[test]
    fn concurrent_selection_spreads_and_release_restores() {
        let mut s = state(&["a", "b", "c"]);
        let mut chosen = Vec::new();
        for _ in 0..3 {
            let (_, key) = s.get_candidate_keys(None, 100.0)[0].clone();
            s.begin_in_flight(&key);
            chosen.push(key);
        }
        let unique: BTreeSet<&String> = chosen.iter().collect();
        assert_eq!(unique.len(), 3);

        let mut s = state(&["a", "b"]);
        let first = s.get_candidate_keys(None, 100.0)[0].1.clone();
        s.begin_in_flight(&first);
        assert_ne!(s.get_candidate_keys(None, 100.0)[0].1, first);
        s.end_in_flight(&first);
        assert_eq!(s.get_candidate_keys(None, 100.0)[0].1, first);
    }

    #[test]
    fn health_and_consecutive_failures() {
        let mut s = state(&["a"]);
        assert!(s.is_key_healthy("a", 100.0));
        s.key_state_mut("a").unwrap().is_valid = false;
        assert!(!s.is_key_healthy("a", 100.0));
        s.key_state_mut("a").unwrap().is_valid = true;
        s.mark_key_failed("a", 500, None, None, 100.0);
        assert_eq!(s.key_state("a").unwrap().consecutive_failures, 1);
        assert_eq!(s.decay_stale_failures(180.0, 100.0 + 181.0), 1);
        assert_eq!(s.key_state("a").unwrap().consecutive_failures, 0);
    }

    #[test]
    fn unknown_keys_never_panic() {
        let mut s = state(&["a"]);
        for status in [0, 400, 401, 404, 429, 500] {
            s.mark_key_failed("missing", status, None, None, 100.0);
        }
    }

    #[test]
    fn empty_and_single_key_pools() {
        let mut empty = state(&[]);
        assert!(empty.get_candidate_keys(None, 100.0).is_empty());
        let mut one = state(&["only"]);
        assert_eq!(one.get_candidate_keys(None, 100.0).len(), 1);
    }

    #[test]
    fn stats_record_usage() {
        let mut stats = ProxyStats::new(0);
        stats.record_key_usage("a", true, "", 100.0);
        stats.record_key_usage("a", false, "429", 101.0);
        let usage = stats.key_usage.get("a").unwrap();
        assert_eq!((usage.requests, usage.success, usage.failed), (2, 1, 1));
        assert_eq!(usage.last_error, "429");
    }

    #[test]
    fn pool_throttle_needs_three_distinct_keys() {
        let mut s = state(&["a", "b", "c", "d"]);
        assert!(!s.note_rate_limited("a", 100.0));
        assert!(!s.note_rate_limited("b", 100.0));
        assert!(s.note_rate_limited("c", 100.0));
        assert!(s.is_pool_throttled(101.0));
        assert!(!s.note_rate_limited("d", 102.0));
        assert!(!s.is_pool_throttled(200.0));
    }

    #[test]
    fn logs_are_redacted_and_capped() {
        let mut s = state(&["a"]);
        let line = s.log("using nvapi-secret now", 100.0);
        assert_eq!(line, "using [REDACTED] now");
        assert_eq!(s.log_buffer.back().unwrap(), &line);
        for i in 0..LOG_CAPACITY + 5 {
            s.log(&format!("line {i}"), 100.0);
        }
        assert_eq!(s.log_buffer.len(), LOG_CAPACITY);
        assert_eq!(s.log_events.len(), LOG_CAPACITY);
    }

    #[test]
    fn keys_setter_prunes_maps_and_carries_state() {
        let mut s = state(&["a", "b"]);
        s.mark_key_failed("a", 429, None, None, 100.0);
        s.record_request("b", 100.0);
        s.stats.record_key_usage("b", true, "", 100.0);
        s.record_key_model_result("b", "m", false, None);
        s.set_keys(vec!["b".to_string(), "c".to_string()]);
        assert!(!s.cooldowns.contains_key("a"));
        assert!(s.rpm.contains_key("b"));
        assert!(s.stats.key_usage.contains_key("b"));
        assert!(!s.stats.key_usage.contains_key("a"));
        assert!(
            s.key_model_health
                .contains_key(&("b".to_string(), "m".to_string()))
        );
    }
}
