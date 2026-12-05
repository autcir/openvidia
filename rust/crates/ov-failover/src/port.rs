//! The Rust port of `openvidia/failover.py`.
//!
//! The honest-fallback product rule is preserved to the letter: a swap targets only a model of
//! the same class or higher, or an explicit `fallback_to` list; unknown classes are never
//! swapped; `X-OpenVidia-Strict-Model: 1` forbids swaps. `Failover` stays Python as the bindings
//! say; `record_failover` reads its fields from a JSON object.

#![forbid(unsafe_code)]

use std::fs;
use std::io::Write;

use serde_json::Value;

use crate::configh;

/// Quality classes, weakest first. Order is the whole policy.
const CLASSES: [&str; 4] = ["small", "fast", "strong", "frontier"];

const NAME_RULES: [(&str, &str); 19] = [
    ("*-small*", "small"),
    ("*-mini*", "small"),
    ("*-nano*", "small"),
    ("*-tiny*", "small"),
    ("*-xs-*", "small"),
    ("*-xs", "small"),
    ("*-flash*", "fast"),
    ("*-lite*", "fast"),
    ("*-fast*", "fast"),
    ("moonshotai/kimi-*", "frontier"),
    ("z-ai/glm-*", "frontier"),
    ("nvidia/nemotron-*-ultra*", "frontier"),
    ("mistralai/mistral-large*", "frontier"),
    ("deepseek-ai/deepseek-v*", "frontier"),
    ("minimaxai/minimax-m*", "frontier"),
    ("nvidia/nemotron-*-super*", "strong"),
    ("stepfun-ai/*", "strong"),
    ("openai/gpt-oss-*", "strong"),
    ("qwen/*", "strong"),
];

const QUEUE_RETRY_AFTER_S: i64 = 15;
const LOG_NAME: &str = "failover.jsonl";
const LOG_MAX_BYTES: u64 = 1_000_000;
const PREFERRED: &str = "nvidia/nemotron-3-ultra-550b-a55b";

fn rank_of(class: &str) -> Option<i64> {
    CLASSES.iter().position(|c| *c == class).map(|i| i as i64)
}

/// `fnmatch.fnmatchcase(name, pattern)` for the glob syntax these tables use (`*`, `?`).
fn fnmatch_case(name: &str, pattern: &str) -> bool {
    glob_match(name.as_bytes(), pattern.as_bytes())
}

fn glob_match(name: &[u8], pat: &[u8]) -> bool {
    let (mut n, mut p) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while n < name.len() {
        if p < pat.len() && (pat[p] == b'?' || pat[p] == name[n]) {
            n += 1;
            p += 1;
        } else if p < pat.len() && pat[p] == b'*' {
            star = Some(p);
            mark = n;
            p += 1;
        } else if let Some(s) = star {
            p = s + 1;
            mark += 1;
            n = mark;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == b'*' {
        p += 1;
    }
    p == pat.len()
}

/// `_SMALL_PARAMS = re.compile(r"-(\d|[12]\d|3[0-2])b(?:-|$)")` — a presence test.
fn small_params(name: &str) -> bool {
    let bytes = name.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'-' {
            let rest = &bytes[i + 1..];
            let (digits, consumed) = take_number(rest);
            if consumed > 0
                && (1..=32).contains(&digits)
                && rest.get(consumed) == Some(&b'b')
                && matches!(rest.get(consumed + 1), None | Some(b'-'))
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn take_number(rest: &[u8]) -> (i64, usize) {
    let mut val: i64 = 0;
    let mut count = 0;
    while let Some(c) = rest.get(count) {
        if c.is_ascii_digit() {
            val = val * 10 + (c - b'0') as i64;
            count += 1;
        } else {
            break;
        }
    }
    (val, count)
}

/// Python truthiness for the values these functions test.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn opt_str(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// Port of `served_headers` (`openvidia/failover.py:85`).
///
/// `failover` defaults to `None` in the source. A Python `Failover` instance arrives as a JSON
/// object with `requested`, `served`, `reason`.
pub fn served_headers(model: String, failover: Option<Value>) -> Result<Value, String> {
    match failover {
        None => {}
        Some(v) if is_undefined(&v) => {}
        Some(Value::Object(obj)) if obj.contains_key("$object") => {
            let attrs = swap_attrs(&obj);
            let requested =
                opt_str(attrs.get("requested").unwrap_or(&Value::Null)).unwrap_or_default();
            let served = opt_str(attrs.get("served").unwrap_or(&Value::Null)).unwrap_or_default();
            let reason = opt_str(attrs.get("reason").unwrap_or(&Value::Null)).unwrap_or_default();
            return Ok(serde_json::json!({
                "X-OpenVidia-Served-Model": served,
                "X-OpenVidia-Failover": format!("{requested} -> {served}; motivo={reason}"),
            }));
        }
        Some(other) => {
            return Err(format!(
                "AttributeError: '{}' object has no attribute 'headers'",
                py_type_name(&other)
            ));
        }
    }
    if model.is_empty() {
        return Ok(serde_json::json!({}));
    }
    Ok(serde_json::json!({ "X-OpenVidia-Served-Model": model }))
}

fn is_undefined(v: &Value) -> bool {
    matches!(v, Value::Object(o) if o.len() == 1 && o.contains_key("$undefined"))
}

/// A Python instance crosses as `{"$object": "Name", "attrs": {...}}`; a plain dict is itself.
fn swap_attrs(obj: &serde_json::Map<String, Value>) -> Value {
    match obj.get("attrs") {
        Some(Value::Object(attrs)) => Value::Object(attrs.clone()),
        _ => Value::Object(obj.clone()),
    }
}

fn py_type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// Port of `model_class` (`openvidia/failover.py:95`).
///
/// `opts` defaults to `None` in the source (then `config.model_options()`).
pub fn model_class(model: String, opts: Option<Value>) -> Result<Option<String>, String> {
    let opts = match opts {
        Some(o) if o.is_object() => o,
        Some(other) => {
            return Err(format!(
                "AttributeError: '{}' object has no attribute 'get'",
                py_type_name(&other)
            ));
        }
        None => configh::model_options()?,
    };
    Ok(model_class_with(&model, &opts))
}

fn model_class_with(model: &str, opts: &Value) -> Option<String> {
    if let Some(Value::Object(classes)) = opts.get("model_classes").cloned() {
        if let Some(configured) = classes.get(model) {
            if let Some(s) = configured.as_str() {
                if CLASSES.contains(&s) {
                    return Some(s.to_string());
                }
            }
        }
    }
    let name = model.to_lowercase();
    for (pattern, cls) in NAME_RULES {
        if fnmatch_case(&name, pattern) {
            return Some(cls.to_string());
        }
    }
    if small_params(&name) {
        return Some("small".to_string());
    }
    None
}

fn rank(model: &str, opts: &Value) -> Option<i64> {
    model_class_with(model, opts).and_then(|c| rank_of(&c))
}

/// Port of `explicit_targets` (`openvidia/failover.py:115`).
fn require_object(v: &Value) -> Result<&Value, String> {
    if v.is_object() || is_undefined(v) {
        Ok(v)
    } else {
        Err(format!(
            "AttributeError: '{}' object has no attribute 'get'",
            py_type_name(v)
        ))
    }
}

pub fn explicit_targets(opts: Value, model: String) -> Result<Option<Vec<String>>, String> {
    let opts = require_object(&opts)?;
    let raw = opts
        .get("per_model")
        .and_then(|v| v.as_object())
        .and_then(|m| m.get(&model))
        .and_then(|v| v.as_object())
        .and_then(|m| m.get("fallback_to"));
    let raw = match raw {
        None => return Ok(None),
        Some(Value::Null) => return Ok(None),
        Some(Value::Array(items)) => items.clone(),
        Some(_) => return Ok(Some(Vec::new())),
    };
    let mut out = Vec::new();
    for item in raw {
        if let Value::String(m) = item {
            if configh::is_valid_model_id(&m)? {
                out.push(m);
            }
        }
    }
    Ok(Some(out))
}

/// Port of `get_fallback_model` (`openvidia/failover.py:130`).
///
/// `state` exposes `is_model_circuit_open(model)` and `validations.load()`. Both stay Python, so
/// they cross as JSON: `state = {"open_circuits": [...]}` and
/// `validations = {"passed": [model, ...]}`.
pub fn get_fallback_model(
    state: Value,
    requested_model: String,
    validations: Option<Value>,
) -> Result<Option<String>, String> {
    let opts = configh::model_options()?;

    let open: Vec<String> = state
        .get("open_circuits")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(opt_str).collect())
        .unwrap_or_default();

    let usable = |m: &str| m != requested_model && !open.iter().any(|o| o == m);

    if let Some(explicit) = explicit_targets(opts.clone(), requested_model.clone())? {
        return Ok(explicit.into_iter().find(|m| usable(m)));
    }

    let floor = match rank(&requested_model, &opts) {
        Some(r) => r,
        None => return Ok(None),
    };
    let allowed = |m: &str| usable(m) && matches!(rank(m, &opts), Some(r) if r >= floor);

    for m in configh::load_saved_presets()? {
        if let Value::String(m) = m {
            if allowed(&m) {
                return Ok(Some(m));
            }
        }
    }

    let passed: Vec<String> = match validations {
        Some(v) => v
            .get("passed")
            .and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(opt_str).collect())
            .unwrap_or_default(),
        None => Vec::new(),
    };
    if passed.iter().any(|m| m == PREFERRED) && allowed(PREFERRED) {
        return Ok(Some(PREFERRED.to_string()));
    }
    Ok(passed.into_iter().find(|m| allowed(m)))
}

/// Port of `fallback_allowed` (`openvidia/failover.py:168`).
pub fn fallback_allowed(
    requested_model: String,
    strict_header: Option<String>,
) -> Result<bool, String> {
    if strict_header.as_deref() == Some("1") {
        return Ok(false);
    }
    let raw_opts = configh::model_options()?;
    let opts = require_object(&raw_opts)?;
    let per = opts
        .get("per_model")
        .and_then(|v| v.as_object())
        .and_then(|m| m.get(&requested_model))
        .cloned()
        .unwrap_or(Value::Object(serde_json::Map::new()));
    let default = opts.get("fallback").filter(|v| truthy(v)).map(str_val);
    let value = per
        .get("fallback")
        .filter(|v| truthy(v))
        .map(str_val)
        .or(default)
        .unwrap_or_else(|| "off".to_string());
    Ok(value != "off")
}

fn str_val(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Port of `circuit_retry_after` (`openvidia/failover.py:180`).
///
/// `state.model_health[model]` has `circuit_opened_at`; the reset window is `ModelHealth`'s
/// `CIRCUIT_RESET_AFTER` (120 s).
pub fn circuit_retry_after(state: Value, model: String) -> Result<i64, String> {
    const CIRCUIT_RESET_AFTER: f64 = 120.0;
    let attrs = match &state {
        Value::Object(obj) if obj.contains_key("$object") => match obj.get("attrs") {
            Some(Value::Object(a)) => Value::Object(a.clone()),
            _ => Value::Object(serde_json::Map::new()),
        },
        other => {
            return Err(format!(
                "AttributeError: '{}' object has no attribute 'model_health'",
                py_type_name(other)
            ));
        }
    };
    let health = attrs
        .get("model_health")
        .and_then(|v| v.as_object())
        .and_then(|m| m.get(&model))
        .map(|v| match v {
            Value::Object(o) if o.contains_key("$object") => {
                o.get("attrs").cloned().unwrap_or(Value::Null)
            }
            other => other.clone(),
        });
    let opened = health
        .as_ref()
        .and_then(|v| v.get("circuit_opened_at"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    if opened == 0.0 {
        return Ok(QUEUE_RETRY_AFTER_S);
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let left = CIRCUIT_RESET_AFTER - (now - opened);
    Ok(1.max(left as i64 + 1))
}

/// Port of `queue_message` (`openvidia/failover.py:189`).
///
/// `retry_after` defaults to `QUEUE_RETRY_AFTER_S` in the source.
pub fn queue_message(model: String, retry_after: Option<i64>) -> Result<String, String> {
    let retry_after = retry_after.unwrap_or(QUEUE_RETRY_AFTER_S);
    Ok(format!(
        "{model} is queued on NVIDIA (queue deadline reached); retry in {retry_after} seconds"
    ))
}

/// Port of `circuit_message` (`openvidia/failover.py:193`).
pub fn circuit_message(model: String, retry_after: i64, reason: String) -> Result<String, String> {
    Ok(format!(
        "{model} is down (circuit open), {reason}; retry in {retry_after} seconds"
    ))
}

fn log_path_buf() -> Result<std::path::PathBuf, String> {
    let dir = configh::data_dir()?;
    let raw = match dir {
        Value::String(s) => s,
        other => str_val(&other),
    };
    Ok(std::path::PathBuf::from(raw).join(LOG_NAME))
}

/// Port of `log_path` (`openvidia/failover.py:200`).
pub fn log_path() -> Result<Value, String> {
    Ok(serde_json::json!({
        "$repr": format!("PosixPath('{}')", log_path_buf()?.to_string_lossy())
    }))
}

/// Port of `record_failover` (`openvidia/failover.py:204`).
pub fn record_failover(swap: Value) -> Result<(), String> {
    let source = match &swap {
        Value::Object(obj) if obj.contains_key("$object") => swap_attrs(obj),
        other => {
            return Err(format!(
                "AttributeError: '{}' object has no attribute 'requested'",
                py_type_name(other)
            ));
        }
    };
    let requested = opt_str(source.get("requested").unwrap_or(&Value::Null)).unwrap_or_default();
    let served = opt_str(source.get("served").unwrap_or(&Value::Null)).unwrap_or_default();
    let reason = opt_str(source.get("reason").unwrap_or(&Value::Null)).unwrap_or_default();
    let row = serde_json::json!({
        "ts": now_isoformat_seconds(),
        "requested": requested,
        "served": served,
        "reason": reason,
    });
    let path = log_path_buf()?;
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if path.exists() {
        if let Ok(meta) = path.metadata() {
            if meta.len() > LOG_MAX_BYTES {
                let rotated = path.with_extension("jsonl.1");
                let _ = fs::rename(&path, rotated);
            }
        }
    }
    if let Ok(mut fh) = fs::OpenOptions::new().append(true).create(true).open(&path) {
        let _ = writeln!(fh, "{row}");
    }
    Ok(())
}

/// Port of `recent_counts` (`openvidia/failover.py:223`).
///
/// `hours` defaults to `24.0` in the source.
pub fn recent_counts(hours: f64) -> Result<Value, String> {
    let path = log_path_buf()?;
    let cutoff = unix_now() - hours * 3600.0;
    let mut counts: serde_json::Map<String, Value> = serde_json::Map::new();
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => return Ok(Value::Object(counts)),
    };
    for line in text.lines() {
        let row: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let when = match row.get("ts").and_then(|v| v.as_str()) {
            Some(ts) => match parse_iso_unix(ts) {
                Some(w) => w,
                None => continue,
            },
            None => continue,
        };
        let model = match row.get("requested").and_then(|v| v.as_str()) {
            Some(m) => m,
            None => continue,
        };
        if when >= cutoff {
            let next = counts.get(model).and_then(|v| v.as_i64()).unwrap_or(0) + 1;
            counts.insert(model.to_string(), Value::from(next));
        }
    }
    Ok(Value::Object(counts))
}

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn now_isoformat_seconds() -> String {
    let now = unix_now();
    iso_from_unix(now, true, 0)
}

/// ISO 8601 for `datetime.fromtimestamp(t, UTC).isoformat()`, seconds precision (`+00:00`).
fn iso_from_unix(ts: f64, utc: bool, _unused: i32) -> String {
    let total = ts.floor() as i64;
    let days = total.div_euclid(86_400);
    let rem = total.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    let tz = if utc { "+00:00" } else { "" };
    format!("{y:04}-{mo:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}{tz}")
}

/// Parse an ISO 8601 timestamp (with timezone or `Z`) to Unix seconds.
fn parse_iso_unix(text: &str) -> Option<f64> {
    let s = text.trim();
    let (date, rest) = if let Some(i) = s.find(['T', ' ']) {
        (&s[..i], &s[i + 1..])
    } else {
        (s, "")
    };
    let mut dparts = date.split('-');
    let year: i64 = dparts.next()?.parse().ok()?;
    let month: i64 = dparts.next()?.parse().ok()?;
    let day: i64 = dparts.next()?.parse().ok()?;

    let mut offset: i64 = 0;
    let mut time_part = rest;
    if let Some(idx) = rest.rfind(['+', '-']) {
        if idx > 0 {
            let sign = if &rest[idx..idx + 1] == "-" { -1 } else { 1 };
            let off = &rest[idx + 1..];
            let mut op = off.split(':');
            let oh: i64 = op.next().unwrap_or("0").parse().ok()?;
            let om: i64 = op.next().unwrap_or("0").parse().unwrap_or(0);
            offset = sign * (oh * 3600 + om * 60);
            time_part = &rest[..idx];
        }
    } else if let Some(stripped) = rest.strip_suffix('Z') {
        time_part = stripped;
    }

    let mut tparts = time_part.split(':');
    let hh: i64 = tparts.next().unwrap_or("0").parse().unwrap_or(0);
    let mm: i64 = tparts.next().unwrap_or("0").parse().unwrap_or(0);
    let sec_field = tparts.next().unwrap_or("0");
    let (ss, frac) = match sec_field.split_once('.') {
        Some((a, b)) => (
            a.parse::<i64>().unwrap_or(0),
            b.parse::<f64>().unwrap_or(0.0),
        ),
        None => (sec_field.parse::<i64>().unwrap_or(0), 0.0),
    };

    let days = days_from_civil(year, month as u32, day as u32);
    let secs = days * 86_400 + hh * 3600 + mm * 60 + ss - offset;
    Some(secs as f64 + frac)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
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

#[cfg(test)]
mod tests {
    use super::*;

    fn swap(requested: &str, served: &str, reason: &str) -> Value {
        serde_json::json!({
            "$object": "Failover",
            "attrs": {"requested": requested, "served": served, "reason": reason}
        })
    }

    #[test]
    fn served_headers_names_the_model_and_the_swap() {
        let headers = served_headers("m".into(), Some(swap("a", "b", "queue"))).unwrap();
        assert_eq!(headers["X-OpenVidia-Served-Model"], "b");
        assert_eq!(headers["X-OpenVidia-Failover"], "a -> b; motivo=queue");
    }

    #[test]
    fn served_headers_without_a_swap_names_only_the_model() {
        let headers = served_headers("m".into(), None).unwrap();
        assert_eq!(headers["X-OpenVidia-Served-Model"], "m");
        assert!(headers.get("X-OpenVidia-Failover").is_none());
        let empty = served_headers(String::new(), None).unwrap();
        assert_eq!(empty, serde_json::json!({}));
    }

    #[test]
    fn builtin_classes_are_weakest_first() {
        let opts = Value::Object(serde_json::Map::new());
        let cls = |m: &str| model_class_with(m, &opts);
        assert_eq!(cls("moonshotai/kimi-k3.1-pro").as_deref(), Some("frontier"));
        assert_eq!(
            cls("nvidia/nemotron-3-ultra-550b-a55b").as_deref(),
            Some("frontier")
        );
        assert_eq!(cls("z-ai/glm-5.3-flash").as_deref(), Some("fast"));
        assert_eq!(
            cls("thinkingmachines/inkling-2-small").as_deref(),
            Some("small")
        );
        assert_eq!(cls("meta/llama-3.1-8b-instruct").as_deref(), Some("small"));
        assert_eq!(cls("vendor/unheard-of"), None);
    }

    #[test]
    fn a_configured_class_beats_the_builtin_and_invalid_is_ignored() {
        let opts = serde_json::json!({"model_classes": {"vendor/x": "strong", "thinkingmachines/inkling-2-small": "godlike"}});
        assert_eq!(
            model_class_with("vendor/x", &opts).as_deref(),
            Some("strong")
        );
        assert_eq!(
            model_class_with("thinkingmachines/inkling-2-small", &opts).as_deref(),
            Some("small")
        );
    }

    #[test]
    fn explicit_targets_only_strings_and_valid_ids() {
        let opts =
            serde_json::json!({"per_model": {"m": {"fallback_to": ["a/b", 3, "x y", "c/d"]}}});
        let got = explicit_targets(opts, "m".into()).unwrap();
        assert_eq!(got, Some(vec!["a/b".to_string(), "c/d".to_string()]));
        let unset = serde_json::json!({"per_model": {"m": {}}});
        assert_eq!(explicit_targets(unset, "m".into()).unwrap(), None);
        let bad_type = serde_json::json!({"per_model": {"m": {"fallback_to": "a/b"}}});
        assert_eq!(
            explicit_targets(bad_type, "m".into()).unwrap(),
            Some(vec![])
        );
    }

    #[test]
    fn unknown_candidate_is_never_swapped() {
        let open = serde_json::json!({"open_circuits": []});
        // A model of unknown class has no implicit fallback.
        assert_eq!(
            get_fallback_model(open, "vendor/unheard-of".into(), None).unwrap(),
            None
        );
    }

    #[test]
    fn strict_header_forbids_any_swap() {
        assert!(!fallback_allowed("m".into(), Some("1".into())).unwrap());
    }

    #[test]
    fn queue_and_circuit_messages() {
        assert_eq!(
            queue_message("m".into(), None).unwrap(),
            "m is queued on NVIDIA (queue deadline reached); retry in 15 seconds"
        );
        assert_eq!(
            circuit_message("m".into(), 30, "queue".into()).unwrap(),
            "m is down (circuit open), queue; retry in 30 seconds"
        );
    }

    #[test]
    fn iso_round_trip() {
        for ts in [0.0_f64, 1_700_000_000.0, 1_796_468_243.0] {
            let text = iso_from_unix(ts, true, 0);
            let back = parse_iso_unix(&text).unwrap();
            assert_eq!(back, ts);
        }
    }
}
