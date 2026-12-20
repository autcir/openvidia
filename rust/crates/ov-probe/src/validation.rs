//! `model-validation.json`: local, expiring evidence of streaming and tool checks.
//! Same schema as the Python store (`openvidia/model_validation.py`): schema_version 1,
//! per model `status`, `tested_at`, `expires_at`, `stream`, `tool_call`, `tool_result`,
//! `opencode` and an optional `reason`. The extended proof (context, output, vision,
//! speed) is kept in a separate sidecar so the Python loader, which drops unknown
//! keys, never loses it.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::clock;

/// `TTL = timedelta(hours=6)` (`model_validation.py:14`).
pub const TTL_SECS: f64 = 6.0 * 3600.0;
/// `MAX_MODELS = 200` (`model_validation.py:15`).
pub const MAX_MODELS: usize = 200;
/// `CHECKS` (`model_validation.py:16`).
pub const CHECKS: [&str; 3] = ["stream", "tool_call", "tool_result"];
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// `ProbeError.REASONS` (`soak.py:29-42`) plus the extras `load` accepts
/// (`model_validation.py:63-73`).
pub const REASONS: [&str; 15] = [
    "health_identity",
    "invalid_response",
    "provider_fallback",
    "stream_error",
    "stream_contract",
    "tool_call_count",
    "tool_call_id",
    "tool_call_name",
    "tool_arguments",
    "tool_result_contract",
    "timeout",
    "http_error",
    "opencode_failed",
    "probe_failed",
    "probe_contract",
];

/// `config.is_valid_model_id`: `^[A-Za-z0-9][A-Za-z0-9._/:-]{0,127}$` (provider prefixes may add `:`).
pub fn is_valid_model_id(s: &str) -> bool {
    let mut it = s.chars();
    match it.next() {
        Some(c) if c.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    let mut n = 0;
    for c in it {
        if !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-' | ':')) {
            return false;
        }
        n += 1;
        if n > 127 {
            return false;
        }
    }
    true
}

pub fn path_in(dir: &Path) -> PathBuf {
    dir.join("model-validation.json")
}

/// What `record` needs from one probe run (`outcome` in `ValidationStore.record`).
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub ok: bool,
    pub stream: bool,
    pub tool_call: bool,
    pub tool_result: bool,
    /// A `REASONS` entry when the probe named one.
    pub reason: Option<String>,
    /// `Some("timeout")`/`Some("http_error")` style hint when no reason was named.
    pub error_kind: Option<String>,
}

/// One row of `model-validation.json` for `model`. `Err` for an id that is not an explicit
/// `provider/model`.
fn make_row(model: &str, outcome: &Outcome, now: f64) -> std::io::Result<Map<String, Value>> {
    if !is_valid_model_id(model) || !model.contains('/') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "explicit model ID required",
        ));
    }
    let passed = outcome.ok && outcome.stream && outcome.tool_call && outcome.tool_result;
    let mut row = Map::new();
    row.insert(
        "status".into(),
        json!(if passed { "passed" } else { "failed" }),
    );
    row.insert("tested_at".into(), json!(clock::iso_utc(now)));
    row.insert("expires_at".into(), json!(clock::iso_utc(now + TTL_SECS)));
    row.insert("stream".into(), json!(outcome.stream));
    row.insert("tool_call".into(), json!(outcome.tool_call));
    row.insert("tool_result".into(), json!(outcome.tool_result));
    row.insert("opencode".into(), json!(false));
    let named = outcome
        .reason
        .as_deref()
        .filter(|r| REASONS.contains(r))
        .map(str::to_string);
    if let Some(r) = named {
        row.insert("reason".into(), json!(r));
    } else if !passed {
        let r = match outcome.error_kind.as_deref() {
            Some("timeout") => "timeout",
            Some("http_error") => "http_error",
            _ => "probe_failed",
        };
        row.insert("reason".into(), json!(r));
    }
    Ok(row)
}

pub struct ValidationStore {
    pub path: PathBuf,
}

impl ValidationStore {
    pub fn new(dir: &Path) -> Self {
        Self { path: path_in(dir) }
    }

    /// `load()` (`model_validation.py:35-83`) as ordered `(model, row)` pairs, `now` in unix seconds.
    pub fn load_at(&self, now: f64) -> Vec<(String, Map<String, Value>)> {
        let Ok(meta) = std::fs::metadata(&self.path) else {
            return Vec::new();
        };
        if meta.len() > MAX_FILE_BYTES {
            return Vec::new();
        }
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let Ok(Value::Object(raw)) = serde_json::from_str::<Value>(&text) else {
            return Vec::new();
        };
        let Some(Value::Object(models)) = raw.get("models") else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (model, row) in models.iter().take(MAX_MODELS) {
            if !is_valid_model_id(model) {
                continue;
            }
            let Value::Object(row) = row else { continue };
            let status = row.get("status").and_then(Value::as_str);
            if !matches!(status, Some("passed" | "failed")) {
                continue;
            }
            let (Some(tested), Some(expires)) = (
                row.get("tested_at")
                    .and_then(Value::as_str)
                    .and_then(clock::parse_iso),
                row.get("expires_at")
                    .and_then(Value::as_str)
                    .and_then(clock::parse_iso),
            ) else {
                continue;
            };
            if tested > now + 60.0 || !(tested < expires && expires <= tested + TTL_SECS) {
                continue;
            }
            let mut clean = Map::new();
            let mut status = status.unwrap_or("failed").to_string();
            clean.insert("tested_at".into(), json!(clock::iso_utc(tested)));
            clean.insert("expires_at".into(), json!(clock::iso_utc(expires)));
            let mut all = true;
            for key in CHECKS.iter().chain(["opencode"].iter()) {
                let v = row.get(*key) == Some(&Value::Bool(true));
                if CHECKS.contains(key) && !v {
                    all = false;
                }
                clean.insert((*key).into(), json!(v));
            }
            let mut reason = row
                .get("reason")
                .and_then(Value::as_str)
                .filter(|r| REASONS.contains(r))
                .map(str::to_string);
            if status == "passed" && !all {
                status = "failed".into();
                reason = Some("invalid_response".into());
            }
            let mut ordered = Map::new();
            ordered.insert("status".into(), json!(status));
            for (k, v) in clean {
                ordered.insert(k, v);
            }
            if let Some(r) = reason {
                ordered.insert("reason".into(), json!(r));
            }
            out.push((model.clone(), ordered));
        }
        out
    }

    pub fn load(&self) -> Vec<(String, Map<String, Value>)> {
        self.load_at(clock::now())
    }

    /// Models whose evidence is `passed` and has not expired, in file order. `load` keeps
    /// expired rows like the Python does; a swap must not rely on them.
    pub fn passed(&self) -> Vec<String> {
        let now = clock::now();
        self.load_at(now)
            .into_iter()
            .filter(|(_, r)| r.get("status").and_then(Value::as_str) == Some("passed"))
            .filter(|(_, r)| {
                r.get("expires_at")
                    .and_then(Value::as_str)
                    .and_then(clock::parse_iso)
                    .is_some_and(|e| e > now)
            })
            .map(|(m, _)| m)
            .collect()
    }

    /// The lock file `ProofStore::save` also uses: one writer at a time on the evidence
    /// file, even from another thread or another task of this process.
    fn lock_file(&self) -> std::io::Result<std::fs::File> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path.with_extension("json.lock"))
    }

    /// Writes the whole file. The caller holds the store lock.
    fn save(&self, mut models: Vec<(String, Map<String, Value>)>) -> std::io::Result<()> {
        models.sort_by(|a, b| {
            let t = |r: &Map<String, Value>| {
                r.get("tested_at")
                    .and_then(Value::as_str)
                    .and_then(clock::parse_iso)
                    .unwrap_or(0.0)
            };
            t(&b.1)
                .partial_cmp(&t(&a.1))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut latest = Map::new();
        for (m, r) in models.into_iter().take(MAX_MODELS) {
            latest.insert(m, Value::Object(r));
        }
        let doc = json!({"schema_version": 1, "models": Value::Object(latest)});
        let text = serde_json::to_string_pretty(&doc).map_err(std::io::Error::other)?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_file_name(format!(
            ".model-validation-{}-{}.tmp",
            std::process::id(),
            clock::now() as u64
        ));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &self.path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    /// `record()` (`model_validation.py:104-135`). `Err` for an id that is not an explicit
    /// `provider/model`, or when the file cannot be written.
    pub fn record(&self, model: &str, outcome: &Outcome) -> std::io::Result<Map<String, Value>> {
        self.record_at(model, outcome, clock::now())
    }

    pub fn record_at(
        &self,
        model: &str,
        outcome: &Outcome,
        now: f64,
    ) -> std::io::Result<Map<String, Value>> {
        let row = make_row(model, outcome, now)?;
        let lock = self.lock_file()?;
        lock.lock()?;
        let mut models: Vec<_> = self
            .load_at(now)
            .into_iter()
            .filter(|(m, _)| m != model)
            .collect();
        models.push((model.to_string(), row.clone()));
        let result = self.save(models);
        let _ = lock.unlock();
        result?;
        Ok(row)
    }

    /// `record` for a whole probe cycle: one lock, one read and one write of the file
    /// instead of a full round per model. Ids that `record` would refuse are skipped.
    pub fn record_all(&self, entries: &[(String, Outcome)], now: f64) -> std::io::Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let lock = self.lock_file()?;
        lock.lock()?;
        let mut models = self.load_at(now);
        for (model, outcome) in entries {
            let Ok(row) = make_row(model, outcome, now) else {
                continue;
            };
            models.retain(|(m, _)| m != model);
            models.push((model.clone(), row));
        }
        let result = self.save(models);
        let _ = lock.unlock();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok() -> Outcome {
        Outcome {
            ok: true,
            stream: true,
            tool_call: true,
            tool_result: true,
            ..Outcome::default()
        }
    }

    // tests/test_model_validation.py — a passed record round-trips through load.
    #[test]
    fn record_then_load_round_trips() {
        let d = tempfile::tempdir().unwrap();
        let s = ValidationStore::new(d.path());
        let row = s.record_at("a/b", &ok(), clock::now()).unwrap();
        assert_eq!(row["status"], json!("passed"));
        assert_eq!(s.passed(), vec!["a/b".to_string()]);
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(&s.path).unwrap()).unwrap();
        assert_eq!(doc["schema_version"], json!(1));
    }

    // model_validation.py:111-112 — an id without a provider prefix is refused.
    #[test]
    fn bare_model_id_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let s = ValidationStore::new(d.path());
        assert!(s.record_at("plain", &ok(), clock::now()).is_err());
    }

    // model_validation.py:121-131 — a failure gets a reason; unknown kinds are probe_failed.
    #[test]
    fn failure_reasons() {
        let d = tempfile::tempdir().unwrap();
        let s = ValidationStore::new(d.path());
        let o = Outcome {
            error_kind: Some("timeout".into()),
            ..Outcome::default()
        };
        let r = s.record_at("a/b", &o, clock::now()).unwrap();
        assert_eq!(r["status"], json!("failed"));
        assert_eq!(r["reason"], json!("timeout"));
        let o = Outcome {
            reason: Some("stream_contract".into()),
            ..Outcome::default()
        };
        let r = s.record_at("a/b", &o, clock::now()).unwrap();
        assert_eq!(r["reason"], json!("stream_contract"));
    }

    // model_validation.py:14 — evidence older than six hours is not used for a swap.
    #[test]
    fn expired_evidence_is_dropped() {
        let d = tempfile::tempdir().unwrap();
        let s = ValidationStore::new(d.path());
        let then = clock::now() - TTL_SECS - 10.0;
        s.record_at("a/b", &ok(), then).unwrap();
        assert!(s.passed().is_empty());
    }

    // model_validation.py:74-76 — "passed" with a missing check is loaded as failed.
    #[test]
    fn passed_without_all_checks_loads_as_failed() {
        let d = tempfile::tempdir().unwrap();
        let s = ValidationStore::new(d.path());
        let now = clock::now();
        let doc = json!({"schema_version": 1, "models": {"a/b": {
            "status": "passed", "tested_at": clock::iso_utc(now - 5.0),
            "expires_at": clock::iso_utc(now + 100.0),
            "stream": true, "tool_call": true, "tool_result": false}}});
        std::fs::write(&s.path, doc.to_string()).unwrap();
        let rows = s.load();
        assert_eq!(rows[0].1["status"], json!("failed"));
        assert_eq!(rows[0].1["reason"], json!("invalid_response"));
    }

    // model_validation.py:38-39 — a file over 1 MiB is ignored.
    #[test]
    fn oversized_file_is_ignored() {
        let d = tempfile::tempdir().unwrap();
        let s = ValidationStore::new(d.path());
        std::fs::write(&s.path, vec![b' '; 1024 * 1024 + 1]).unwrap();
        assert!(s.load().is_empty());
    }

    // R4-sonde D6: a cycle and `/api/validate-model` writing at the same moment must both
    // land. The read-modify-write runs under the proof store's lock-file scheme.
    #[test]
    fn concurrent_records_keep_every_row() {
        use std::sync::Arc;

        let d = tempfile::tempdir().unwrap();
        let store = Arc::new(ValidationStore::new(d.path()));
        let now = clock::now();
        let mut handles = Vec::new();
        for n in 0..4 {
            let s = store.clone();
            handles.push(std::thread::spawn(move || {
                for _ in 0..10 {
                    s.record_at(&format!("a/m{n}"), &ok(), now).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let mut names: Vec<String> = store.load_at(now).into_iter().map(|(m, _)| m).collect();
        names.sort();
        assert_eq!(names, ["a/m0", "a/m1", "a/m2", "a/m3"]);
    }
    #[test]
    fn colon_is_valid_for_provider_model_ids() {
        assert!(is_valid_model_id("on-exp/gpt-6-luna:free"));
        assert!(is_valid_model_id(
            "on-opr/nvidia/nemotron-3.5-super-vl:free"
        ));
        assert!(is_valid_model_id(
            "on-tkr/deepseek/deepseek-v4.1-flash-1214-free"
        ));
        assert!(!is_valid_model_id(":leading"));
        assert!(!is_valid_model_id("vendor/bad: id"));
    }
}
