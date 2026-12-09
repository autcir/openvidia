//! Automatic model swap, without PyO3. Port of `openvidia/failover.py`.
//!
//! The honest-fallback rule is kept to the letter: a swap goes only to a model of the same
//! class or a higher one, or to the user's explicit `fallback_to` list; a model of unknown
//! class is never swapped implicitly; `X-OpenVidia-Strict-Model: 1` and `fallback: "off"`
//! forbid swaps. The decision logic is pure (it takes closures), so it is testable
//! without a pool.

use std::io::Write;
use std::path::Path;

use ov_probe::validation::{ValidationStore, is_valid_model_id};
use serde_json::{Value, json};

use crate::model_options;

/// Quality classes, weakest first. Order is the whole policy (`failover.py` `CLASS_RANK`).
const CLASSES: [&str; 4] = ["small", "fast", "strong", "frontier"];

/// `_NAME_RULES` (`failover.py:20-45`), first match wins.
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

/// Seconds a client waits after a queue deadline (`failover.py:56`).
pub const QUEUE_RETRY_AFTER_S: u64 = 15;
const PREFERRED: &str = "nvidia/nemotron-3-ultra-550b-a55b";
const LOG_NAME: &str = "failover.jsonl";
const LOG_MAX_BYTES: u64 = 1_000_000;

/// One model swap: what the client asked for and what answers instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failover {
    pub requested: String,
    pub served: String,
    /// `queue`, `circuit` or `rotation`.
    pub reason: &'static str,
}

impl Failover {
    /// `Failover.headers` (`failover.py:68-72`).
    pub fn headers(&self) -> Vec<(&'static str, String)> {
        vec![
            ("x-openvidia-served-model", self.served.clone()),
            (
                "x-openvidia-failover",
                format!(
                    "{} -> {}; motivo={}",
                    self.requested, self.served, self.reason
                ),
            ),
        ]
    }
}

/// `served_headers` (`failover.py:75-79`).
pub fn served_headers(model: &str, swap: Option<&Failover>) -> Vec<(&'static str, String)> {
    match swap {
        Some(s) => s.headers(),
        None if model.is_empty() => Vec::new(),
        None => vec![("x-openvidia-served-model", model.to_string())],
    }
}

/// `fnmatch.fnmatchcase` for `*` and `?`.
fn glob(name: &[u8], pat: &[u8]) -> bool {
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

/// `_SMALL_PARAMS = -(\d|[12]\d|3[0-2])b(?:-|$)`: a 1-32 B parameter count in the name.
fn small_params(name: &str) -> bool {
    let b = name.as_bytes();
    for i in 0..b.len() {
        if b[i] != b'-' {
            continue;
        }
        let rest = &b[i + 1..];
        let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        if !(1..=2).contains(&digits) {
            continue;
        }
        let value: u32 = std::str::from_utf8(&rest[..digits])
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(99);
        if value <= 32
            && rest.get(digits) == Some(&b'b')
            && matches!(rest.get(digits + 1), None | Some(b'-'))
        {
            return true;
        }
    }
    false
}

/// `model_class` (`failover.py:95-107`).
pub fn model_class(model: &str, opts: &Value) -> Option<&'static str> {
    if let Some(c) = opts
        .get("model_classes")
        .and_then(|m| m.get(model))
        .and_then(Value::as_str)
        && let Some(found) = CLASSES.iter().find(|k| **k == c)
    {
        return Some(found);
    }
    let name = model.to_lowercase();
    for (pattern, class) in NAME_RULES {
        if glob(name.as_bytes(), pattern.as_bytes()) {
            return Some(class);
        }
    }
    small_params(&name).then_some("small")
}

fn rank(model: &str, opts: &Value) -> Option<usize> {
    let c = model_class(model, opts)?;
    CLASSES.iter().position(|k| *k == c)
}

/// `explicit_targets` (`failover.py:115-122`): the ordered `fallback_to` list, or `None` if unset.
pub fn explicit_targets(opts: &Value, model: &str) -> Option<Vec<String>> {
    let raw = opts
        .get("per_model")
        .and_then(|m| m.get(model))
        .and_then(|m| m.get("fallback_to"))?;
    match raw {
        Value::Null => None,
        Value::Array(items) => Some(
            items
                .iter()
                .filter_map(Value::as_str)
                .filter(|m| is_valid_model_id(m))
                .map(str::to_string)
                .collect(),
        ),
        _ => Some(Vec::new()),
    }
}

/// `config.load_saved_presets` (`config.py:430-443`).
pub fn load_presets(dir: &Path) -> Vec<String> {
    let Some(Value::Array(items)) = std::fs::read_to_string(dir.join("presets.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(Value::as_str)
        .filter(|m| is_valid_model_id(m))
        .map(str::to_string)
        .collect()
}

/// `get_fallback_model` (`failover.py:130-165`). `circuit_open` says whether a model's
/// circuit is open; `passed` lists the models with fresh passing evidence.
pub fn get_fallback_model(
    opts: &Value,
    presets: &[String],
    passed: &[String],
    circuit_open: &dyn Fn(&str) -> bool,
    requested: &str,
) -> Option<String> {
    let usable = |m: &str| m != requested && !circuit_open(m);
    if let Some(explicit) = explicit_targets(opts, requested) {
        return explicit.into_iter().find(|m| usable(m));
    }
    let floor = rank(requested, opts)?;
    let allowed = |m: &str| usable(m) && rank(m, opts).is_some_and(|r| r >= floor);
    if let Some(m) = presets.iter().find(|m| allowed(m)) {
        return Some(m.clone());
    }
    if passed.iter().any(|m| m == PREFERRED) && allowed(PREFERRED) {
        return Some(PREFERRED.to_string());
    }
    passed.iter().find(|m| allowed(m)).cloned()
}

/// Same as [`get_fallback_model`], reading presets, options and validations from `dir`.
pub fn pick_fallback(
    dir: &Path,
    circuit_open: &dyn Fn(&str) -> bool,
    requested: &str,
) -> Option<String> {
    let opts = model_options::load(dir);
    let passed = ValidationStore::new(dir).passed();
    get_fallback_model(&opts, &load_presets(dir), &passed, circuit_open, requested)
}

/// `fallback_allowed` (`failover.py:168-177`): whether the user's settings permit a swap.
pub fn fallback_allowed(opts: &Value, requested: &str, strict_header: Option<&str>) -> bool {
    if strict_header == Some("1") {
        return false;
    }
    let per = opts.get("per_model").and_then(|m| m.get(requested));
    let value = per
        .and_then(|p| p.get("fallback"))
        .or_else(|| opts.get("fallback"))
        .and_then(Value::as_str)
        .unwrap_or("off");
    value != "off"
}

pub fn queue_message(model: &str, retry_after: u64) -> String {
    format!("{model} is queued on NVIDIA (queue deadline reached); retry in {retry_after} seconds")
}

/// `record_failover` (`failover.py:204-220`): one line per served swap. Never fails a request.
pub fn record(data_dir: &Path, swap: &Failover) {
    let row = json!({
        "ts": ov_probe::clock::iso_utc(ov_probe::clock::now().floor()),
        "requested": swap.requested,
        "served": swap.served,
        "reason": swap.reason,
    });
    let path = data_dir.join(LOG_NAME);
    let _ = std::fs::create_dir_all(data_dir);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX_BYTES) {
        let _ = std::fs::rename(&path, data_dir.join(format!("{LOG_NAME}.1")));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{row}");
    }
}

/// `recent_counts` (`failover.py:223-241`): swaps per requested model in the
/// last `hours` hours. A missing log is zero, never an error.
pub fn recent_counts(data_dir: &Path, hours: f64) -> std::collections::HashMap<String, i64> {
    let cutoff = ov_probe::clock::now() - hours * 3600.0;
    let mut counts = std::collections::HashMap::new();
    let Ok(text) = std::fs::read_to_string(data_dir.join(LOG_NAME)) else {
        return counts;
    };
    for line in text.lines() {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let (Some(ts), Some(model)) = (
            row.get("ts").and_then(Value::as_str),
            row.get("requested").and_then(Value::as_str),
        ) else {
            continue;
        };
        let Some(when) = ov_probe::clock::parse_iso(ts) else {
            continue;
        };
        if when >= cutoff {
            *counts.entry(model.to_string()).or_insert(0) += 1;
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none_open(_: &str) -> bool {
        false
    }

    fn opts() -> Value {
        model_options::defaults()
    }

    // failover.py:95-107 — class by name rule, by size, and by user override.
    #[test]
    fn classes_by_name_size_and_override() {
        let o = opts();
        assert_eq!(model_class("z-ai/glm-5.3-flash", &o), Some("fast"));
        assert_eq!(
            model_class("moonshotai/kimi-k3.1-pro", &o),
            Some("frontier")
        );
        assert_eq!(
            model_class("thinkingmachines/inkling-2-small", &o),
            Some("small")
        );
        assert_eq!(model_class("google/gemma-3-12b-it", &o), Some("small"));
        assert_eq!(model_class("vendor/unknown-model", &o), None);
        assert_eq!(model_class("vendor/model-8b-instruct", &o), Some("small"));
        assert_eq!(model_class("vendor/model-70b", &o), None);
        let o = json!({"model_classes": {"vendor/x": "strong"}});
        assert_eq!(model_class("vendor/x", &o), Some("strong"));
    }

    // failover.py:168-177 — the shipped default is "off"; strict header always forbids.
    #[test]
    fn fallback_allowed_follows_settings() {
        let mut o = opts();
        assert!(!fallback_allowed(&o, "a/b", None));
        o["fallback"] = json!("auto");
        assert!(fallback_allowed(&o, "a/b", None));
        assert!(!fallback_allowed(&o, "a/b", Some("1")));
        o["per_model"] = json!({"a/b": {"fallback": "off"}});
        assert!(!fallback_allowed(&o, "a/b", None));
    }

    // failover.py:130-165 — an explicit list is the only source, in order, skipping open circuits.
    #[test]
    fn explicit_list_is_used_in_order() {
        let o = json!({"per_model": {"a/dead": {"fallback_to": ["b/open", "c/ok", "d/ok"]}}});
        let open = |m: &str| m == "b/open";
        assert_eq!(
            get_fallback_model(&o, &[], &[], &open, "a/dead"),
            Some("c/ok".into())
        );
        let none = json!({"per_model": {"a/dead": {"fallback_to": []}}});
        assert_eq!(
            get_fallback_model(&none, &[], &[], &none_open, "a/dead"),
            None
        );
    }

    // failover.py:130-165 — never a weaker class, never an unknown one.
    #[test]
    fn honest_fallback_never_weaker() {
        let o = opts();
        let presets = vec![
            "z-ai/glm-5.3-flash".to_string(), // fast < frontier
            "mistralai/mistral-large-4".to_string(),
        ];
        assert_eq!(
            get_fallback_model(
                &o,
                &presets,
                &[],
                &none_open,
                "deepseek-ai/deepseek-v4-flash"
            ),
            // deepseek-v4-flash matches "*-flash*" first => fast; glm-5.3-flash is fast too.
            Some("z-ai/glm-5.3-flash".into())
        );
        assert_eq!(
            get_fallback_model(&o, &presets, &[], &none_open, "moonshotai/kimi-k3.2"),
            Some("mistralai/mistral-large-4".into())
        );
        // unknown class for the requested model: no implicit swap.
        assert_eq!(
            get_fallback_model(&o, &presets, &[], &none_open, "vendor/unknown-model"),
            None
        );
    }

    // failover.py:158-165 — the preferred model wins among passed validations.
    #[test]
    fn preferred_validated_model_wins() {
        let o = opts();
        let passed = vec![
            "stepfun-ai/step-5-preview".to_string(),
            PREFERRED.to_string(),
        ];
        assert_eq!(
            get_fallback_model(&o, &[], &passed, &none_open, "qwen/qwen4"),
            Some(PREFERRED.into())
        );
    }

    // failover.py:75-79 — served headers name the swap.
    #[test]
    fn headers_name_the_swap() {
        let s = Failover {
            requested: "a/x".into(),
            served: "b/y".into(),
            reason: "circuit",
        };
        let h = served_headers("b/y", Some(&s));
        assert_eq!(h[1].1, "a/x -> b/y; motivo=circuit");
        assert_eq!(served_headers("m/n", None).len(), 1);
        assert!(served_headers("", None).is_empty());
    }

    // failover.py:204-220 — a swap is appended to failover.jsonl.
    #[test]
    fn swap_is_logged() {
        let d = tempfile::tempdir().unwrap();
        let s = Failover {
            requested: "a/x".into(),
            served: "b/y".into(),
            reason: "queue",
        };
        record(d.path(), &s);
        let text = std::fs::read_to_string(d.path().join(LOG_NAME)).unwrap();
        let row: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(row["requested"], json!("a/x"));
        assert_eq!(row["reason"], json!("queue"));
    }
}
