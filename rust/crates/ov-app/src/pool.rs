//! Native key pool: the slice of `ProxyState` the front door needs, implementing
//! `ov_rotation::engine::KeyPool`. Constants and rules follow `proxy_state.py`
//! (cooldown table, adaptive 429 ceiling, account-wide throttle, model circuit).
//!
//! This is the product implementation. The PyO3 bridge crates were removed at lift
//! (ADR-016). Redis sync, the log fan-out buffers and the per-key usage history are
//! out of scope.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use ov_rotation::engine::{KeyPool, ModelResult};
use tokio::time::Instant;

pub const MAX_RPM: usize = 28;
pub const RPM_WINDOW: Duration = Duration::from_secs(60);
pub const DEFAULT_COOLDOWN: f64 = 30.0;
pub const ADAPTIVE_COOLDOWN_MAX: f64 = 1.5;
pub const ADAPTIVE_429_FACTOR: f64 = 0.5;
pub const ADAPTIVE_FLOOR_RPM: usize = 14;
pub const ADAPTIVE_REHAB_STEP: usize = 10;
pub const POOL_429_WINDOW: Duration = Duration::from_secs(10);
pub const POOL_429_DISTINCT_KEYS: usize = 3;
pub const POOL_THROTTLE_PAUSE: Duration = Duration::from_secs(15);
pub const CIRCUIT_OPEN_AFTER: u32 = 3;
pub const CIRCUIT_RESET_AFTER: Duration = Duration::from_secs(120);
/// How long a model rests after the provider said it does not serve it, or after it used up its
/// time in silence. The rest doubles while it keeps failing and ends with the first answer.
pub const REST_NOT_SERVED: Duration = Duration::from_secs(600);
pub const REST_SLOW: Duration = Duration::from_secs(300);
pub const REST_MAX: Duration = Duration::from_secs(3600);
/// Outcomes kept for the failure-rate rule, and the minimum sample count.
pub const RATE_WINDOW: usize = 20;
pub const RATE_MIN_SAMPLES: usize = 5;
const COOLDOWNS: [(u16, f64); 5] = [
    (400, 60.0),
    (401, 3600.0),
    (403, 3600.0),
    (404, 60.0),
    (429, 45.0),
];

#[derive(Debug)]
struct KeyState {
    in_flight: u32,
    failures: u32,
    cooldown_until: Option<Instant>,
    cooldown_reason: String,
    sent: VecDeque<Instant>,
    /// 0 = inherit `MAX_RPM`.
    max_rpm: usize,
    requests: u64,
    success: u64,
    failed: u64,
    /// A 401/403 from the provider; the key stays out until a success revives it.
    invalid: bool,
    last_served_model: Option<String>,
}

#[derive(Debug, Default, Clone)]
struct Pair {
    requests: u32,
    success: u32,
}

#[derive(Debug, Default)]
struct ModelState {
    failures: u32,
    opened_at: Option<Instant>,
    /// Last outcomes, oldest first: `true` when the request succeeded.
    recent: VecDeque<bool>,
    requests: u64,
    success: u64,
    gateway_timeouts: u64,
    rate_limited: u64,
    too_slow: u64,
    ttfts: VecDeque<f64>,
    resting_until: Option<Instant>,
    /// Rests in a row, without an answer between them.
    rests: u32,
    /// Times in a row the provider said it does not serve the model.
    not_served: u32,
}

impl ModelState {
    /// At least half of the recent window failed, over enough samples.
    fn rate_tripped(&self) -> bool {
        let failures = self.recent.iter().filter(|ok| !**ok).count();
        self.recent.len() >= RATE_MIN_SAMPLES && failures * 2 >= self.recent.len()
    }

    fn tripped(&self) -> bool {
        self.failures >= CIRCUIT_OPEN_AFTER || self.rate_tripped()
    }

    /// A clean slate, so the next request is an honest probe.
    fn reset_circuit(&mut self) {
        self.failures = 0;
        self.opened_at = None;
        self.recent.clear();
    }
}

struct Inner {
    keys: Vec<String>,
    states: HashMap<String, KeyState>,
    models: HashMap<String, ModelState>,
    pairs: HashMap<(String, String), Pair>,
    recent_429: VecDeque<(Instant, String)>,
    throttled_until: Option<Instant>,
    jitter: u64,
    rotations: u64,
    last_used: Option<usize>,
}

pub struct NativePool {
    inner: Mutex<Inner>,
    log: Box<dyn Fn(&str) + Send + Sync>,
}

/// One key as shown by `/ops/keys`.
#[derive(Clone, Debug)]
pub struct KeyView {
    pub index: usize,
    pub in_flight: u32,
    pub failures: u32,
    pub cooldown_remaining_s: f64,
    pub cooldown_reason: String,
    pub rpm: usize,
    pub rpm_ceiling: Option<usize>,
    pub requests: u64,
    pub success: u64,
    pub failed: u64,
    pub invalid: bool,
    pub last_served_model: Option<String>,
}

impl NativePool {
    pub fn new(keys: Vec<String>, log: Box<dyn Fn(&str) + Send + Sync>) -> Self {
        let states = keys
            .iter()
            .map(|k| {
                (
                    k.clone(),
                    KeyState {
                        in_flight: 0,
                        failures: 0,
                        cooldown_until: None,
                        cooldown_reason: String::new(),
                        sent: VecDeque::new(),
                        max_rpm: 0,
                        requests: 0,
                        success: 0,
                        failed: 0,
                        invalid: false,
                        last_served_model: None,
                    },
                )
            })
            .collect();
        Self {
            inner: Mutex::new(Inner {
                keys,
                states,
                models: HashMap::new(),
                pairs: HashMap::new(),
                recent_429: VecDeque::new(),
                throttled_until: None,
                jitter: 0x9e37_79b9_7f4a_7c15,
                rotations: 0,
                last_used: None,
            }),
            log,
        }
    }

    fn g(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replace the key list, keeping the state of keys that stay (dashboard add/remove).
    pub fn set_keys(&self, keys: Vec<String>) {
        let mut g = self.g();
        let mut old = std::mem::take(&mut g.states);
        for k in &keys {
            let st = old.remove(k).unwrap_or(KeyState {
                in_flight: 0,
                failures: 0,
                cooldown_until: None,
                cooldown_reason: String::new(),
                sent: VecDeque::new(),
                max_rpm: 0,
                requests: 0,
                success: 0,
                failed: 0,
                invalid: false,
                last_served_model: None,
            });
            g.states.insert(k.clone(), st);
        }
        g.keys = keys;
    }

    pub fn keys(&self) -> Vec<String> {
        self.g().keys.clone()
    }

    pub fn key_count(&self) -> usize {
        self.g().keys.len()
    }

    pub fn is_model_circuit_open(&self, model: &str) -> bool {
        let mut g = self.g();
        let Some(m) = g.models.get_mut(model) else {
            return false;
        };
        if !m.tripped() {
            return false;
        }
        match m.opened_at {
            Some(t) if t.elapsed() <= CIRCUIT_RESET_AFTER => true,
            _ => {
                m.reset_circuit();
                false
            }
        }
    }

    /// Leave `model` aside for a while: returns for how long.
    pub fn rest_model(&self, model: &str, base: Duration) -> Duration {
        let mut g = self.g();
        let m = g.models.entry(model.to_string()).or_default();
        let rest = base.saturating_mul(1 << m.rests.min(6)).min(REST_MAX);
        m.rests += 1;
        m.resting_until = Some(Instant::now() + rest);
        rest
    }

    /// The provider answered that it does not serve `model`. That is a fact about the model and
    /// not a failure, so the circuit stays closed.
    pub fn note_not_served(&self, model: &str) {
        self.g()
            .models
            .entry(model.to_string())
            .or_default()
            .not_served += 1;
    }

    /// Whether the provider keeps saying it does not serve `model`: once can be a mistake.
    pub fn is_withdrawn(&self, model: &str) -> bool {
        self.g()
            .models
            .get(model)
            .is_some_and(|m| m.not_served >= CIRCUIT_OPEN_AFTER)
    }

    /// Whether another model should be tried first. It never refuses a request: a resting model
    /// is still used when nothing else can answer.
    pub fn is_resting(&self, model: &str) -> bool {
        self.g()
            .models
            .get(model)
            .and_then(|m| m.resting_until)
            .is_some_and(|until| until > Instant::now())
    }

    /// Whole seconds until an open circuit resets (0 when closed).
    pub fn circuit_retry_after_s(&self, model: &str) -> u64 {
        let g = self.g();
        g.models
            .get(model)
            .filter(|m| m.tripped())
            .and_then(|m| m.opened_at)
            .filter(|t| t.elapsed() <= CIRCUIT_RESET_AFTER)
            .map(|t| CIRCUIT_RESET_AFTER.saturating_sub(t.elapsed()).as_secs() + 1)
            .unwrap_or(0)
    }

    /// Whether this model answered a request recently, so the short probe deadline
    /// would cut a working model. A known model gets its own profile timeout.
    pub fn answered_recently(&self, model: &str) -> bool {
        let g = self.g();
        g.models
            .get(model)
            .is_some_and(|m| m.success > 0 && m.failures == 0)
    }

    /// `(live, valid)`: keys with no cooldown and RPM headroom, and keys that are
    /// not invalidated. A key the provider called dead is in neither count.
    pub fn count_live(&self) -> (usize, usize) {
        let g = self.g();
        let now = Instant::now();
        let mut live = 0;
        let mut valid = 0;
        for key in &g.keys {
            let Some(s) = g.states.get(key) else {
                continue;
            };
            if is_dead(s, now) {
                continue;
            }
            valid += 1;
            if s.cooldown_until.is_none_or(|u| u <= now) && rpm_ok(s, now) {
                live += 1;
            }
        }
        (live, valid)
    }

    pub fn key_views(&self) -> Vec<KeyView> {
        let g = self.g();
        let now = Instant::now();
        g.keys
            .iter()
            .enumerate()
            .filter_map(|(i, k)| {
                let s = g.states.get(k)?;
                Some(KeyView {
                    index: i,
                    in_flight: s.in_flight,
                    failures: s.failures,
                    cooldown_remaining_s: s
                        .cooldown_until
                        .map_or(0.0, |u| u.saturating_duration_since(now).as_secs_f64()),
                    cooldown_reason: s.cooldown_reason.clone(),
                    rpm: s
                        .sent
                        .iter()
                        .filter(|t| now.duration_since(**t) < RPM_WINDOW)
                        .count(),
                    rpm_ceiling: (s.max_rpm > 0).then_some(s.max_rpm),
                    requests: s.requests,
                    success: s.success,
                    failed: s.failed,
                    invalid: s.invalid,
                    last_served_model: s.last_served_model.clone(),
                })
            })
            .collect()
    }

    /// Rotations from one key to another, measured from live traffic.
    pub fn rotations(&self) -> u64 {
        self.g().rotations
    }

    /// Index of the key used by the latest attempt, `None` before the first one.
    pub fn active_index(&self) -> Option<usize> {
        self.g().last_used
    }

    pub fn model_ttft_p50(&self, model: &str) -> Option<f64> {
        let g = self.g();
        let mut v: Vec<f64> = g.models.get(model)?.ttfts.iter().copied().collect();
        if v.is_empty() {
            return None;
        }
        v.sort_by(|a, b| a.total_cmp(b));
        v.get(v.len() / 2).copied()
    }

    pub fn model_stats(&self) -> Vec<(String, u64, u64)> {
        let g = self.g();
        let mut out: Vec<_> = g
            .models
            .iter()
            .map(|(m, s)| (m.clone(), s.requests, s.success))
            .collect();
        out.sort();
        out
    }

    /// `ModelHealth.as_dict()` for every model that served or failed a request.
    /// Reading it also auto-resets a circuit whose 120 s window has passed, as the
    /// Python property does.
    pub fn model_health(&self) -> Vec<(String, serde_json::Value)> {
        let mut g = self.g();
        let mut out = Vec::with_capacity(g.models.len());
        for (model, s) in g.models.iter_mut() {
            if s.tripped() {
                let expired = s
                    .opened_at
                    .is_none_or(|t| t.elapsed() > CIRCUIT_RESET_AFTER);
                if expired {
                    s.reset_circuit();
                }
            }
            let circuit_open = s.tripped();
            let mut sorted: Vec<f64> = s.ttfts.iter().copied().collect();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
            let rate = if s.requests == 0 {
                0.0
            } else {
                1.0 - (s.success as f64 / s.requests as f64)
            };
            out.push((
                model.clone(),
                serde_json::json!({
                    "requests": s.requests,
                    "success": s.success,
                    "gateway_timeouts": s.gateway_timeouts,
                    "rate_limited": s.rate_limited,
                    "too_slow": s.too_slow,
                    "median_ttft": round_to(median, 1),
                    "failure_rate": round_to(rate, 2),
                    "circuit_open": circuit_open,
                    "consecutive_failures": s.failures,
                    "resting_s": s.resting_until.map_or(0, |until| {
                        until.saturating_duration_since(Instant::now()).as_secs()
                    }),
                }),
            ));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

/// `round(value, decimals)` as JSON clients see it; Rust's decimal formatting
/// rounds ties to even like Python's `round`, without a float multiply.
fn round_to(value: f64, decimals: usize) -> f64 {
    let text = match decimals {
        1 => format!("{value:.1}"),
        _ => format!("{value:.2}"),
    };
    text.parse().unwrap_or(value)
}

fn rpm_ok(s: &KeyState, now: Instant) -> bool {
    let ceiling = if s.max_rpm > 0 {
        s.max_rpm.min(MAX_RPM)
    } else {
        MAX_RPM
    };
    s.sent
        .iter()
        .filter(|t| now.duration_since(**t) < RPM_WINDOW)
        .count()
        < ceiling
}

fn score(p: &Pair) -> f64 {
    if p.requests == 0 {
        0.0
    } else {
        f64::from(p.success) / f64::from(p.requests)
    }
}

/// A key refused with 401 or 403 sits out its cooldown, then gets one more try: nothing
/// else can revive it, because a success only comes to a key that is offered.
fn is_dead(s: &KeyState, now: Instant) -> bool {
    s.invalid && s.cooldown_until.is_none_or(|u| u > now)
}

impl KeyPool for NativePool {
    fn candidates(&self, model: &str) -> Vec<(usize, String)> {
        let g = self.g();
        let now = Instant::now();
        let mut scored: Vec<(f64, f64, usize, String)> = Vec::new();
        let mut cooling: Vec<(f64, usize, String)> = Vec::new();
        for (i, k) in g.keys.iter().enumerate() {
            let Some(s) = g.states.get(k) else { continue };
            if is_dead(s, now) {
                continue;
            }
            if let Some(u) = s.cooldown_until.filter(|u| *u > now) {
                cooling.push((u.saturating_duration_since(now).as_secs_f64(), i, k.clone()));
                continue;
            }
            let rpm = s
                .sent
                .iter()
                .filter(|t| now.duration_since(**t) < RPM_WINDOW)
                .count();
            let cost = f64::from(s.in_flight) * 4.0 + rpm as f64 + f64::from(s.failures) * 8.0;
            let ms = g
                .pairs
                .get(&(k.clone(), model.to_string()))
                .map_or(0.0, score);
            scored.push((cost, -ms, i, k.clone()));
        }
        scored.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.cmp(&b.2))
        });
        if scored.is_empty() && !cooling.is_empty() {
            cooling.sort_by(|a, b| a.0.total_cmp(&b.0));
            return cooling.into_iter().map(|(_, i, k)| (i, k)).collect();
        }
        scored.into_iter().map(|(_, _, i, k)| (i, k)).collect()
    }

    fn is_pool_throttled(&self) -> bool {
        self.g().throttled_until.is_some_and(|u| u > Instant::now())
    }

    fn key_can_send_rpm(&self, key: &str) -> bool {
        let g = self.g();
        g.states.get(key).is_none_or(|s| rpm_ok(s, Instant::now()))
    }

    fn is_key_on_cooldown(&self, key: &str) -> bool {
        let g = self.g();
        g.states
            .get(key)
            .and_then(|s| s.cooldown_until)
            .is_some_and(|u| u > Instant::now())
    }

    fn record_request(&self, key: &str) {
        let mut g = self.g();
        let now = Instant::now();
        if let Some(i) = g.keys.iter().position(|k| k == key) {
            g.last_used = Some(i);
        }
        if let Some(s) = g.states.get_mut(key) {
            while s
                .sent
                .front()
                .is_some_and(|t| now.duration_since(*t) >= RPM_WINDOW)
            {
                s.sent.pop_front();
            }
            s.sent.push_back(now);
            s.requests += 1;
        }
    }

    fn record_rotation(&self) {
        let mut g = self.g();
        if g.last_used.is_some() {
            g.rotations = g.rotations.saturating_add(1);
        }
        g.last_used = None;
    }

    fn begin_in_flight(&self, key: &str) {
        if let Some(s) = self.g().states.get_mut(key) {
            s.in_flight += 1;
        }
    }

    fn end_in_flight(&self, key: &str) {
        if let Some(s) = self.g().states.get_mut(key) {
            s.in_flight = s.in_flight.saturating_sub(1);
        }
    }

    fn record_model_result(&self, model: &str, r: ModelResult) {
        if model.is_empty() {
            return;
        }
        let mut g = self.g();
        let m = g.models.entry(model.to_string()).or_default();
        m.requests += 1;
        if m.recent.len() == RATE_WINDOW {
            m.recent.pop_front();
        }
        m.recent.push_back(r.ok);
        if r.ok {
            m.success += 1;
            m.failures = 0;
            m.rests = 0;
            m.not_served = 0;
            m.resting_until = None;
            if !m.tripped() {
                m.opened_at = None;
            }
            if let Some(t) = r.ttft {
                if m.ttfts.len() == 20 {
                    m.ttfts.pop_front();
                }
                m.ttfts.push_back(t);
            }
            return;
        }
        m.failures += 1;
        if m.opened_at.is_none() && m.tripped() {
            m.opened_at = Some(Instant::now());
        }
        if r.too_slow {
            m.too_slow += 1;
        } else if matches!(r.status, 502..=504) {
            m.gateway_timeouts += 1;
        } else if r.status == 429 {
            m.rate_limited += 1;
        }
    }

    fn record_key_model_result(&self, key: &str, model: &str, ok: bool, _ttft: Option<f64>) {
        if key.is_empty() || model.is_empty() {
            return;
        }
        let mut g = self.g();
        let p = g
            .pairs
            .entry((key.to_string(), model.to_string()))
            .or_default();
        p.requests += 1;
        if ok {
            p.success += 1;
            if let Some(s) = g.states.get_mut(key) {
                s.success += 1;
                s.failures = 0;
                if s.invalid {
                    s.invalid = false;
                    s.cooldown_until = None;
                    s.cooldown_reason.clear();
                }
                s.last_served_model = Some(model.to_string());
                if s.max_rpm > 0 {
                    s.max_rpm = (s.max_rpm + ADAPTIVE_REHAB_STEP).min(MAX_RPM);
                    if s.max_rpm >= MAX_RPM {
                        s.max_rpm = 0;
                    }
                }
            }
        }
    }

    fn mark_key_failed(
        &self,
        key: &str,
        status: Option<u16>,
        body: Option<&str>,
        retry_after: Option<&str>,
    ) {
        let mut g = self.g();
        let now = Instant::now();
        g.jitter ^= g.jitter << 13;
        g.jitter ^= g.jitter >> 7;
        g.jitter ^= g.jitter << 17;
        let jitter = (g.jitter % 10_000) as f64 / 1000.0;
        let Some(s) = g.states.get_mut(key) else {
            return;
        };
        s.failures += 1;
        s.failed += 1;
        let status = status.unwrap_or(0);
        if matches!(status, 401 | 403) {
            s.invalid = true;
        }
        let explicit = retry_after.and_then(|r| r.trim().parse::<f64>().ok());
        let table = COOLDOWNS
            .iter()
            .find(|(c, _)| *c == status)
            .map(|(_, d)| *d);
        let mut note_429 = false;
        let (duration, reason) = if status == 429 {
            let mult = if s.failures <= 1 {
                1.0
            } else {
                ADAPTIVE_COOLDOWN_MAX
            };
            let d = explicit.unwrap_or(45.0 + jitter) * if explicit.is_some() { 1.0 } else { mult };
            let cur = if s.max_rpm > 0 { s.max_rpm } else { MAX_RPM };
            s.max_rpm = ((cur as f64 * ADAPTIVE_429_FACTOR) as usize).max(ADAPTIVE_FLOOR_RPM);
            note_429 = true;
            (d, "429 rate-limited".to_string())
        } else if let Some(d) = explicit {
            (d, format!("HTTP {status}"))
        } else if let Some(base) = table {
            let mult = if !matches!(status, 401 | 403) && s.failures > 1 {
                ADAPTIVE_COOLDOWN_MAX
            } else {
                1.0
            };
            (base * mult, format!("HTTP {status}"))
        } else {
            (
                DEFAULT_COOLDOWN,
                if status == 0 {
                    "network".to_string()
                } else {
                    format!("HTTP {status}")
                },
            )
        };
        s.cooldown_until = Some(now + Duration::from_secs_f64(duration.max(0.0)));
        s.cooldown_reason = reason;
        let _ = body; // bodies are never stored: they can echo request content
        if note_429 {
            g.recent_429.push_back((now, key.to_string()));
            while g
                .recent_429
                .front()
                .is_some_and(|(t, _)| now.duration_since(*t) > POOL_429_WINDOW)
            {
                g.recent_429.pop_front();
            }
            let distinct: HashSet<&String> = g.recent_429.iter().map(|(_, k)| k).collect();
            let already = g.throttled_until.is_some_and(|u| u > now);
            if !already && distinct.len() >= POOL_429_DISTINCT_KEYS {
                let n = distinct.len();
                g.throttled_until = Some(now + POOL_THROTTLE_PAUSE);
                drop(g);
                (self.log)(&format!(
                    "⏸ {n} keys rate-limited within 10s — account-wide limit, pausing 15s"
                ));
            }
        }
    }

    fn record_key_exhausted(&self, _key: &str) {}

    fn note_deterministic(&self, _model: &str, body: &str) -> Option<u64> {
        ov_protocol::compaction::parse_context_limit(body)
    }

    fn log(&self, line: &str) {
        (self.log)(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(n: usize) -> NativePool {
        NativePool::new((0..n).map(|i| format!("k{i}")).collect(), Box::new(|_| {}))
    }

    #[tokio::test(start_paused = true)]
    async fn least_loaded_key_goes_first() {
        let p = pool(3);
        p.begin_in_flight("k0");
        p.record_request("k1");
        let order: Vec<String> = p.candidates("m").into_iter().map(|(_, k)| k).collect();
        assert_eq!(order, ["k2", "k1", "k0"]);
    }

    #[tokio::test(start_paused = true)]
    async fn failure_cools_a_key_down_and_it_returns_after() {
        let p = pool(2);
        p.mark_key_failed("k0", Some(500), None, None);
        assert!(p.is_key_on_cooldown("k0"));
        assert_eq!(p.candidates("m")[0].1, "k1");
        tokio::time::advance(Duration::from_secs(3601)).await;
        assert!(!p.is_key_on_cooldown("k0"));
    }

    #[tokio::test(start_paused = true)]
    async fn three_keys_in_429_throttle_the_whole_pool_and_halve_ceilings() {
        let p = pool(4);
        for k in ["k0", "k1", "k2"] {
            p.mark_key_failed(k, Some(429), None, None);
        }
        assert!(p.is_pool_throttled());
        assert_eq!(p.key_views()[0].rpm_ceiling, Some(14));
        tokio::time::advance(Duration::from_secs(16)).await;
        assert!(!p.is_pool_throttled());
    }

    #[tokio::test(start_paused = true)]
    async fn rpm_window_blocks_at_the_ceiling() {
        let p = pool(1);
        for _ in 0..MAX_RPM {
            p.record_request("k0");
        }
        assert!(!p.key_can_send_rpm("k0"));
        tokio::time::advance(Duration::from_secs(61)).await;
        assert!(p.key_can_send_rpm("k0"));
    }

    #[test]
    fn a_rest_doubles_until_an_answer() {
        let p = pool(1);
        let rest = |p: &NativePool| p.rest_model("m", REST_SLOW).as_secs();
        assert_eq!([rest(&p), rest(&p), rest(&p)], [300, 600, 1200]);
        for _ in 0..10 {
            assert!(rest(&p) <= REST_MAX.as_secs());
        }
        p.record_model_result(
            "m",
            ModelResult {
                ok: true,
                ..ModelResult::default()
            },
        );
        assert!(!p.is_resting("m"));
        assert_eq!(rest(&p), 300);
    }

    #[tokio::test(start_paused = true)]
    async fn model_circuit_opens_after_three_failures_and_resets() {
        let p = pool(1);
        for _ in 0..3 {
            p.record_model_result(
                "m",
                ModelResult {
                    status: 503,
                    ..ModelResult::default()
                },
            );
        }
        assert!(p.is_model_circuit_open("m"));
        assert!(p.circuit_retry_after_s("m") > 0);
        tokio::time::advance(Duration::from_secs(121)).await;
        assert!(!p.is_model_circuit_open("m"));
        p.record_model_result(
            "m",
            ModelResult {
                ok: true,
                ..ModelResult::default()
            },
        );
        assert!(!p.is_model_circuit_open("m"));
    }

    #[tokio::test(start_paused = true)]
    async fn failure_rate_opens_the_circuit_and_a_reset_gives_a_clean_probe() {
        let p = pool(1);
        for ok in [false, true, false, true, false] {
            p.record_model_result(
                "m",
                ModelResult {
                    ok,
                    status: if ok { 200 } else { 503 },
                    ..ModelResult::default()
                },
            );
        }
        assert!(
            p.is_model_circuit_open("m"),
            "3 failures in 5 outcomes, no run of 3"
        );
        assert!(p.circuit_retry_after_s("m") > 0);
        tokio::time::advance(Duration::from_secs(121)).await;
        assert!(!p.is_model_circuit_open("m"));
        p.record_model_result(
            "m",
            ModelResult {
                status: 503,
                ..ModelResult::default()
            },
        );
        assert!(
            !p.is_model_circuit_open("m"),
            "the reset must clear the window, not reopen on the next failure"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_success_counts_on_the_key() {
        let p = pool(2);
        p.record_request("k0");
        p.record_key_model_result("k0", "vendor/m", true, Some(0.2));
        let v = p.key_views().into_iter().find(|v| v.index == 0).unwrap();
        assert_eq!((v.requests, v.success), (1, 1));
        assert!(!v.invalid);
    }

    #[tokio::test(start_paused = true)]
    async fn a_403_key_is_tried_again_after_its_cooldown() {
        let p = pool(1);
        p.mark_key_failed("k0", Some(403), None, None);
        assert!(p.candidates("m").is_empty());
        tokio::time::advance(Duration::from_secs(3601)).await;
        assert_eq!(p.candidates("m").len(), 1, "the hour is over");
        assert_eq!(p.count_live(), (1, 1));
        p.mark_key_failed("k0", Some(403), None, None);
        assert!(p.candidates("m").is_empty(), "refused again, out again");
    }

    #[tokio::test(start_paused = true)]
    async fn a_403_key_leaves_the_pool_until_a_success_revives_it() {
        let p = pool(2);
        p.mark_key_failed("k0", Some(403), None, None);
        let invalid = p.key_views().into_iter().find(|v| v.index == 0).unwrap();
        assert!(invalid.invalid);
        assert!(p.candidates("m").iter().all(|(_, k)| k != "k0"));
        assert_eq!(p.count_live(), (1, 1));

        p.record_key_model_result("k0", "vendor/m", true, None);
        assert!(p.candidates("m").iter().any(|(_, k)| k == "k0"));
        let revived = p.key_views().into_iter().find(|v| v.index == 0).unwrap();
        assert!(!revived.invalid);
        assert_eq!(p.count_live(), (2, 2));
    }

    #[test]
    fn rotations_and_active_key_come_from_live_traffic() {
        let p = pool(2);
        assert_eq!(p.rotations(), 0);
        assert_eq!(p.active_index(), None);
        p.record_request("k1");
        assert_eq!(p.active_index(), Some(1));
        p.record_rotation();
        assert_eq!(p.rotations(), 1);
        assert_eq!(p.active_index(), None);
        p.record_request("k0");
        p.record_key_model_result("k0", "vendor/model", true, Some(0.4));
        let view = p.key_views().into_iter().find(|v| v.index == 0).unwrap();
        assert_eq!(p.active_index(), Some(0));
        assert_eq!(view.last_served_model.as_deref(), Some("vendor/model"));
    }

    #[tokio::test(start_paused = true)]
    async fn all_cooling_keys_are_reused_soonest_first() {
        let p = pool(2);
        p.mark_key_failed("k0", Some(400), None, None);
        p.mark_key_failed("k1", Some(429), None, Some("5"));
        assert_eq!(p.candidates("m")[0].1, "k1");
    }
}
