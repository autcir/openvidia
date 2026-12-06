//! Native Rust port of `openvidia/proxy_state.py`.
//!
//! The Python class is asyncio- and threading-bound, so the logic lives here as plain Rust
//! values with an explicit clock (`now: f64`, seconds since the Unix epoch). The PyO3 layer in
//! `lib.rs` wraps the deterministic parts for the recorded cases and the drop-in shadow.
//!
//! Every constant keeps the Python name and value. Where the Python code reads `time.time()`
//! inside a method, the Rust method takes `now` (or has a `_at` variant) so tests are
//! deterministic.

#![forbid(unsafe_code)]

use std::time::{SystemTime, UNIX_EPOCH};

// ── Cooldown / RPM constants (same names and values as the Python module) ──────────────

pub const MAX_RPM: i64 = 28;
pub const RPM_WINDOW: f64 = 60.0;
pub const DEFAULT_COOLDOWN: f64 = 30.0;
pub const ADAPTIVE_COOLDOWN_MAX: f64 = 1.5;
pub const ADAPTIVE_429_FACTOR: f64 = 0.5;
pub const ADAPTIVE_FLOOR_RPM: i64 = 14;
pub const ADAPTIVE_REHAB_STEP: i64 = 10;
pub const POOL_429_WINDOW: f64 = 10.0;
pub const POOL_429_DISTINCT_KEYS: usize = 3;
pub const POOL_THROTTLE_PAUSE: f64 = 15.0;

/// `COOLDOWN_DURATIONS`: the per-status base durations, in the Python order.
pub const COOLDOWN_DURATIONS: &[(i64, f64)] = &[
    (400, 60.0),
    (401, 3600.0),
    (403, 3600.0),
    (404, 60.0),
    (429, 45.0),
];

/// `COOLDOWN_DURATIONS.get(status)`, without a map lookup.
pub fn cooldown_for_status(status: i64) -> Option<f64> {
    COOLDOWN_DURATIONS
        .iter()
        .find(|(code, _)| *code == status)
        .map(|(_, seconds)| *seconds)
}

/// `time.time()` in seconds. Python and Rust both count from the Unix epoch.
pub fn real_now() -> f64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs_f64(),
        // A clock before 1970 is not a state the proxy can run in; behave like time 0.
        Err(_) => 0.0,
    }
}
