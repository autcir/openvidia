//! Python bindings for the Rust port of `openvidia/proxy_state.py`, `embedding_cache.py` and
//! `redis_sync.py`. The native logic lives in `port.rs` and its modules; this file only adapts
//! values at the Python edge.

use pyo3::prelude::*;

pub mod cooldown;
pub mod embedding;
pub mod health;
pub mod js;
pub mod port;
pub mod pyconv;
pub mod pynum;
pub mod redact;
pub mod redis_sync;
pub mod rpm;
pub mod state;

pub use cooldown::KeyCooldown;
pub use embedding::{EmbeddingCache, Inputs, embedding_key};
pub use health::{KeyModelHealth, ModelHealth};
pub use port::{
    ADAPTIVE_429_FACTOR, ADAPTIVE_COOLDOWN_MAX, ADAPTIVE_FLOOR_RPM, ADAPTIVE_REHAB_STEP,
    COOLDOWN_DURATIONS, DEFAULT_COOLDOWN, MAX_RPM, POOL_429_DISTINCT_KEYS, POOL_429_WINDOW,
    POOL_THROTTLE_PAUSE, RPM_WINDOW, cooldown_for_status, real_now,
};
pub use redact::redact_all;
pub use redis_sync::RedisSync;
pub use rpm::RpmTracker;
pub use state::{KeyState, KeyUsage, ProxyState, ProxyStats};

/// Redact API keys, bearer tokens and query-string tokens from a log line.
#[pyfunction]
#[pyo3(name = "redact", signature = (message))]
fn redact_py(message: String) -> String {
    redact_all(&message)
}

#[pymodule]
#[pyo3(name = "_native")]
fn native_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(redact_py, m)?)?;
    m.add_class::<NativeState>()?;
    Ok(())
}

// ── Recordable class surface ──────────────────────────────────────────────────────────
//
// `rust-anything record` replays class cases by calling a method on an instance, so the
// deterministic part of each Python class is exposed as a single `NativeState` that owns the
// native value and dispatches `(method, args-json)` to it. The Python package in
// `python/ov_state/__init__.py` wraps it with the original constructor and method names.

use std::cell::RefCell;

use serde_json::{Value, json};

enum Handle {
    Rpm(RpmTracker),
    KeyModel(KeyModelHealth),
    Model(ModelHealth),
    Stats(ProxyStats),
    Proxy(Box<ProxyState>),
    Embedding(EmbeddingCache),
    Redis(RedisSync),
    Cooldown(KeyCooldown),
}

#[pyclass(unsendable)]
struct NativeState {
    handle: RefCell<Handle>,
    /// The original's `log_cb`; `None` reproduces the `TypeError` it raises when it logs.
    log_cb: Option<Py<PyAny>>,
}

/// A number as `python/ov_state/__init__.py` encodes it: plain JSON, or a marker for the
/// values JSON cannot carry (`$float`, `$int`, `$num` for NaN and the infinities).
fn decode_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::Object(map) if map.len() == 1 => {
            if let Some(text) = map.get("$int").and_then(Value::as_str) {
                return text.parse::<f64>().ok();
            }
            if let Some(text) = map.get("$float").and_then(Value::as_str) {
                return text.parse::<f64>().ok();
            }
            match map.get("$num").and_then(Value::as_str) {
                Some("NaN") => Some(f64::NAN),
                Some("Infinity") => Some(f64::INFINITY),
                Some("-Infinity") => Some(f64::NEG_INFINITY),
                Some("-0") => Some(-0.0),
                _ => None,
            }
        }
        _ => None,
    }
}

fn arg_f64(args: &[Value], i: usize) -> Option<f64> {
    args.get(i).and_then(decode_number)
}

fn arg_i64(args: &[Value], i: usize) -> Option<i64> {
    decode_number(args.get(i)?).map(|value| value as i64)
}

fn arg_str(args: &[Value], i: usize) -> String {
    args.get(i)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn parse_json_array(text: &str) -> PyResult<Vec<Value>> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(items)) => Ok(items),
        Ok(_) => Err(pyo3::exceptions::PyValueError::new_err(
            "arguments must be a JSON array",
        )),
        Err(_) => Err(pyo3::exceptions::PyValueError::new_err(
            "arguments are not valid JSON",
        )),
    }
}

fn parse_inputs(value: &Value) -> Option<Inputs> {
    match value {
        Value::String(text) => Some(Inputs::Single(text.clone())),
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(item.as_str()?.to_string());
            }
            Some(Inputs::Many(out))
        }
        _ => None,
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let hi = (bytes[i] as char).to_digit(16)?;
        let lo = (bytes[i + 1] as char).to_digit(16)?;
        out.push((hi * 16 + lo) as u8);
        i += 2;
    }
    Some(out)
}

#[pymethods]
impl NativeState {
    #[staticmethod]
    #[pyo3(signature = (class, ctor_json, log_cb=None))]
    fn create(class: &str, ctor_json: &str, log_cb: Option<Py<PyAny>>) -> PyResult<Self> {
        let args = parse_json_array(ctor_json)?;
        let handle = match class {
            "RpmTracker" => Handle::Rpm(RpmTracker::new(
                arg_f64(&args, 0).unwrap_or(RPM_WINDOW),
                arg_f64(&args, 1).unwrap_or(0.0),
            )),
            "KeyModelHealth" => Handle::KeyModel(KeyModelHealth::new()),
            "ModelHealth" => Handle::Model(ModelHealth::new()),
            "ProxyStats" => Handle::Stats(ProxyStats::new(arg_i64(&args, 0).unwrap_or(0))),
            "ProxyState" => {
                let keys = args
                    .first()
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let port = arg_i64(&args, 1).unwrap_or(1919);
                let redis_enabled = args.get(2).and_then(Value::as_bool).unwrap_or(false);
                Handle::Proxy(Box::new(ProxyState::new(keys, 0, port, redis_enabled)))
            }
            "EmbeddingCache" => Handle::Embedding(EmbeddingCache::new(
                arg_i64(&args, 0).unwrap_or(1000).max(0) as usize,
                arg_f64(&args, 1).unwrap_or(300.0),
            )),
            "RedisSync" => {
                let enabled = args.get(1).and_then(Value::as_bool).unwrap_or(false);
                Handle::Redis(RedisSync::new(arg_str(&args, 0), enabled))
            }
            "KeyCooldown" => Handle::Cooldown(KeyCooldown::new(
                arg_f64(&args, 0).unwrap_or(0.0),
                arg_str(&args, 1),
                arg_i64(&args, 2).unwrap_or(0),
            )),
            other => {
                return Err(pyo3::exceptions::PyValueError::new_err(format!(
                    "unknown class: {other}"
                )));
            }
        };
        Ok(Self {
            handle: RefCell::new(handle),
            log_cb,
        })
    }

    fn call(&self, py: Python<'_>, method: &str, args_json: &str) -> PyResult<String> {
        let args = parse_json_array(args_json)?;
        let mut handle = self.handle.borrow_mut();
        let value = dispatch(py, &mut handle, self.log_cb.as_ref(), method, &args)?;
        serde_json::to_string(&value)
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))
    }
}

fn dispatch(
    py: Python<'_>,
    handle: &mut Handle,
    log_cb: Option<&Py<PyAny>>,
    method: &str,
    args: &[Value],
) -> PyResult<Value> {
    let unknown =
        || pyo3::exceptions::PyAttributeError::new_err(format!("unknown method: {method}"));
    match handle {
        Handle::Rpm(tracker) => match method {
            "record" => {
                tracker.record();
                Ok(Value::Null)
            }
            "count" => Ok(json!(tracker.count())),
            "can_send" => Ok(json!(
                tracker.can_send(arg_f64(args, 0).unwrap_or(MAX_RPM as f64))
            )),
            "learn_from_retry_after" => {
                tracker.learn_from_retry_after(arg_f64(args, 0).unwrap_or(0.0));
                Ok(Value::Null)
            }
            _ => Err(unknown()),
        },
        Handle::KeyModel(health) => match method {
            "score" => Ok(json!(health.score())),
            "as_dict" => Ok(health.as_dict()),
            _ => Err(unknown()),
        },
        Handle::Model(health) => match method {
            "record_failure" => {
                health.record_failure(real_now());
                Ok(Value::Null)
            }
            "record_success_reset" => {
                health.record_success_reset();
                Ok(Value::Null)
            }
            "as_dict" => Ok(health.as_dict(real_now())),
            _ => Err(unknown()),
        },
        Handle::Stats(stats) => match method {
            "record_key_usage" => {
                let key = arg_str(args, 0);
                let ok = args.get(1).and_then(Value::as_bool).unwrap_or(true);
                let error = arg_str(args, 2);
                stats.record_key_usage(&key, ok, &error, real_now());
                Ok(Value::Null)
            }
            _ => Err(unknown()),
        },
        Handle::Proxy(state) => dispatch_proxy(py, state, log_cb, method, args),
        Handle::Embedding(cache) => dispatch_embedding(cache, method, args),
        Handle::Redis(sync) => match method {
            "broadcast" => {
                if let Some(payload) = args.first() {
                    sync.broadcast(payload.clone());
                }
                Ok(Value::Null)
            }
            _ => Err(unknown()),
        },
        Handle::Cooldown(cd) => match method {
            "remaining" => Ok(json!(cd.remaining())),
            "active" => Ok(json!(cd.active())),
            _ => Err(unknown()),
        },
    }
}

/// Runs one method and replays the log lines it produced into the recorded `log_cb`.
///
/// The original's `log_cb` is a Python callable; when it is `None` (the recorded cases never
/// pass one) `log_cb(msg)` raises `TypeError`. The id boundary says where that raise happens.
fn dispatch_proxy(
    py: Python<'_>,
    state: &mut ProxyState,
    log_cb: Option<&Py<PyAny>>,
    method: &str,
    args: &[Value],
) -> PyResult<Value> {
    let before = state.log_sequence();
    let value = proxy_method(state, method, args)?;
    for message in state.logs_since(before) {
        match log_cb {
            Some(callback) => {
                callback.call1(py, (message,))?;
            }
            None => {
                return Err(pyo3::exceptions::PyTypeError::new_err(
                    "'NoneType' object is not callable",
                ));
            }
        }
    }
    Ok(value)
}

fn proxy_method(state: &mut ProxyState, method: &str, args: &[Value]) -> PyResult<Value> {
    let unknown =
        || pyo3::exceptions::PyAttributeError::new_err(format!("unknown method: {method}"));
    match method {
        "set_cooldown" => {
            let key = arg_str(args, 0);
            let reason = arg_str(args, 1);
            let duration = arg_f64(args, 2).unwrap_or(DEFAULT_COOLDOWN);
            let status = arg_i64(args, 3).unwrap_or(0);
            state.set_cooldown(&key, &reason, duration, status, real_now());
            Ok(Value::Null)
        }
        "is_key_on_cooldown" => Ok(json!(
            state.is_key_on_cooldown(&arg_str(args, 0), real_now())
        )),
        "cooldown_remaining" => Ok(json!(
            state.cooldown_remaining(&arg_str(args, 0), real_now())
        )),
        "cooldown_reason" => Ok(json!(state.cooldown_reason(&arg_str(args, 0)))),
        "cooldown_status" => Ok(json!(state.cooldown_status(&arg_str(args, 0)))),
        "clear_cooldown" => {
            state.clear_cooldown(&arg_str(args, 0));
            Ok(Value::Null)
        }
        "note_rate_limited" => Ok(json!(
            state.note_rate_limited(&arg_str(args, 0), real_now())
        )),
        "is_pool_throttled" => Ok(json!(state.is_pool_throttled(real_now()))),
        "pool_throttle_remaining" => Ok(json!(state.pool_throttle_remaining(real_now()))),
        "record_request" => {
            state.record_request(&arg_str(args, 0), real_now());
            Ok(Value::Null)
        }
        "key_rpm" => Ok(json!(state.key_rpm(&arg_str(args, 0), real_now()))),
        "key_can_send_rpm" => Ok(json!(state.key_can_send_rpm(&arg_str(args, 0), real_now()))),
        "is_key_healthy" => Ok(json!(state.is_key_healthy(&arg_str(args, 0), real_now()))),
        "count_live_candidates" => {
            let (live, valid) = state.count_live_candidates(real_now());
            Ok(json!([live, valid]))
        }
        "decay_stale_failures" => {
            let older = arg_f64(args, 0).unwrap_or(180.0);
            Ok(json!(state.decay_stale_failures(older, real_now())))
        }
        "key_cooldown_info" => {
            let (remaining, reason) = state.key_cooldown_info(&arg_str(args, 0), real_now());
            Ok(json!([remaining, reason]))
        }
        "begin_in_flight" => {
            state.begin_in_flight(&arg_str(args, 0));
            Ok(Value::Null)
        }
        "end_in_flight" => {
            state.end_in_flight(&arg_str(args, 0));
            Ok(Value::Null)
        }
        "mark_key_failed" => {
            let key = arg_str(args, 0);
            let status = arg_i64(args, 1).unwrap_or(0);
            let retry_after = args.get(2).and_then(Value::as_str);
            let error_body = args.get(3).and_then(Value::as_str);
            state.mark_key_failed(&key, status, retry_after, error_body, real_now());
            Ok(Value::Null)
        }
        "restore_key" => {
            state.restore_key(&arg_str(args, 0), true, real_now());
            Ok(Value::Null)
        }
        "key_model_score" => Ok(json!(
            state.key_model_score(&arg_str(args, 0), &arg_str(args, 1))
        )),
        "is_model_circuit_open" => Ok(json!(
            state.is_model_circuit_open(&arg_str(args, 0), real_now())
        )),
        "set_upstream_status" => {
            state.set_upstream_status(
                &arg_str(args, 0),
                arg_f64(args, 1).unwrap_or(0.0),
                &arg_str(args, 2),
                real_now(),
            );
            Ok(Value::Null)
        }
        "apply_remote_event" => {
            let event = args.first().cloned().unwrap_or(Value::Null);
            state.apply_remote_event(&event, real_now());
            Ok(Value::Null)
        }
        _ => Err(unknown()),
    }
}

fn dispatch_embedding(cache: &mut EmbeddingCache, method: &str, args: &[Value]) -> PyResult<Value> {
    let bad_inputs =
        || pyo3::exceptions::PyTypeError::new_err("inputs must be a string or a list of strings");
    match method {
        "_key" => {
            let model = arg_str(args, 0);
            let inputs = args.get(1).and_then(parse_inputs).ok_or_else(bad_inputs)?;
            Ok(json!(embedding_key(&model, &inputs)))
        }
        "get" => {
            let model = arg_str(args, 0);
            let inputs = args.get(1).and_then(parse_inputs).ok_or_else(bad_inputs)?;
            match cache.get(&model, &inputs) {
                Some(body) => Ok(json!(hex_encode(&body))),
                None => Ok(Value::Null),
            }
        }
        "set" => {
            let model = arg_str(args, 0);
            let inputs = args.get(1).and_then(parse_inputs).ok_or_else(bad_inputs)?;
            let body = args
                .get(2)
                .and_then(Value::as_str)
                .and_then(hex_decode)
                .ok_or_else(|| pyo3::exceptions::PyTypeError::new_err("body must be hex text"))?;
            cache.set(&model, &inputs, body);
            Ok(Value::Null)
        }
        "clear" => {
            cache.clear();
            Ok(Value::Null)
        }
        "as_dict" => Ok(cache.as_dict()),
        _ => Err(pyo3::exceptions::PyAttributeError::new_err(format!(
            "unknown method: {method}"
        ))),
    }
}
