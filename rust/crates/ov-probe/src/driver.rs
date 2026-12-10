//! One live-catalog cycle: probe the API models, record the evidence, let
//! [`LiveCatalog`](crate::live::LiveCatalog) decide who enters and who leaves.
//!
//! Files written (never a user configuration file): `model-validation.json` (same schema as
//! Python), `model-proof.json` (the extended proof: context, output, vision, speed) and
//! `live-catalog.jsonl` (one line per entry or exit, with the reason).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::clock;
use crate::live::{Change, LiveCatalog};
use crate::net::{ProbeOptions, ProbeReport, Transport, probe_model};
use crate::proof::{ProbeClass, Proof};
use crate::validation::{Outcome, ValidationStore};

const PROOF_FILE: &str = "model-proof.json";
const EVENT_LOG: &str = "live-catalog.jsonl";
const EVENT_LOG_MAX_BYTES: u64 = 1_000_000;

/// Cheaper limits for the daily cycle: the full climb is for an explicit check.
pub fn cycle_options() -> ProbeOptions {
    ProbeOptions {
        extended: true,
        context_steps: vec![8_000, 32_000],
        context_budget_tokens: 40_000,
        output_steps: vec![1_024, 4_096, 16_384],
    }
}

/// `model-proof.json`: the extended proof per model, expiring like the validation (6 h).
pub struct ProofStore {
    pub path: PathBuf,
}

impl ProofStore {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(PROOF_FILE),
        }
    }

    /// Proofs that have not expired at `now`.
    pub fn load(&self, now: u64) -> BTreeMap<String, Proof> {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return BTreeMap::new();
        };
        let Ok(Value::Object(doc)) = serde_json::from_str::<Value>(&text) else {
            return BTreeMap::new();
        };
        let Some(Value::Object(models)) = doc.get("models") else {
            return BTreeMap::new();
        };
        models
            .iter()
            .filter_map(|(m, v)| {
                let p: Proof = serde_json::from_value(v.clone()).ok()?;
                (!p.expired(now)).then(|| (m.clone(), p))
            })
            .collect()
    }

    pub fn save(&self, proofs: &BTreeMap<String, Proof>) -> std::io::Result<()> {
        let doc = json!({"schema_version": 1, "models": proofs});
        let text = serde_json::to_string_pretty(&doc).map_err(std::io::Error::other)?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Unique temporary + lock: two probe cycles or a dashboard-triggered check
        // must never truncate the file or replace each other's partial write.
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path.with_extension("json.lock"))?;
        lock.lock()?;
        let tmp = self.path.with_file_name(format!(
            ".model-proof-{}-{}.tmp",
            std::process::id(),
            clock::now() as u64
        ));
        let result = std::fs::write(&tmp, text)
            .and_then(|()| std::fs::rename(&tmp, &self.path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp);
            });
        let _ = lock.unlock();
        result
    }
}

/// What one cycle did, for the log and the dashboard.
#[derive(Debug, Default)]
pub struct CycleSummary {
    pub probed: usize,
    pub reused: usize,
    pub entered: Vec<String>,
    pub left: Vec<String>,
}

fn append_events(data_dir: &Path, rows: &[Value]) {
    if rows.is_empty() {
        return;
    }
    let path = data_dir.join(EVENT_LOG);
    let _ = std::fs::create_dir_all(data_dir);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > EVENT_LOG_MAX_BYTES) {
        let _ = std::fs::rename(&path, data_dir.join(format!("{EVENT_LOG}.1")));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write;
        for r in rows {
            let _ = writeln!(f, "{r}");
        }
    }
}

/// Probe every API id (a model with a fresh passing proof is not probed again), then apply
/// the classes to the catalog. `config_dir` holds the two evidence files, `data_dir` the log.
pub async fn run_cycle(
    catalog: &mut LiveCatalog,
    api_ids: &[String],
    transport: &dyn Transport,
    opts: &ProbeOptions,
    config_dir: &Path,
    data_dir: &Path,
) -> CycleSummary {
    let now = clock::now();
    let proofs = ProofStore::new(config_dir);
    let validations = ValidationStore::new(config_dir);
    let mut known = proofs.load(now as u64);
    let mut classes: BTreeMap<String, ProbeClass> = BTreeMap::new();
    let mut summary = CycleSummary::default();
    let mut observed: Vec<(String, Outcome)> = Vec::new();

    for id in api_ids {
        // A fresh passing proof stands: one probe a day is the point of the cycle.
        if catalog.contains(id) && known.get(id).is_some_and(|p| p.reply == Some(true)) {
            classes.insert(id.clone(), ProbeClass::Passed);
            summary.reused += 1;
            continue;
        }
        let report: ProbeReport = probe_model(transport, id, opts, now as u64).await;
        summary.probed += 1;
        observed.push((id.clone(), report.outcome));
        if report.class == ProbeClass::Passed {
            known.insert(id.clone(), report.proof.clone());
        }
        classes.insert(id.clone(), report.class);
    }
    // One write for the whole cycle, after the probes: no read-print-rename round per model.
    let _ = validations.record_all(&observed, now);
    let _ = proofs.save(&known);

    let cursor = catalog.events_cursor();
    catalog.apply_cycle(api_ids, &mut |m| {
        classes.get(m).copied().unwrap_or(ProbeClass::Inconclusive)
    });
    let ts = clock::iso_utc(now.floor());
    let rows: Vec<Value> = catalog
        .events_since(cursor)
        .iter()
        .map(|e| {
            match e.change {
                Change::Entered => summary.entered.push(e.model.clone()),
                Change::Left => summary.left.push(e.model.clone()),
            }
            json!({
                "ts": ts,
                "model": e.model,
                "change": match e.change { Change::Entered => "entered", Change::Left => "left" },
                "reason": e.reason,
            })
        })
        .collect();
    append_events(data_dir, &rows);
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{BoxFuture, NetError, Reply};
    use std::sync::atomic::{AtomicU16, Ordering};

    /// A transport whose answer for every model is the current value of `status`.
    struct Switch(AtomicU16);

    impl Transport for Switch {
        fn chat(&self, payload: Value) -> BoxFuture<'_, Result<Reply, NetError>> {
            let status = self.0.load(Ordering::Relaxed);
            Box::pin(async move {
                if status != 200 {
                    return Ok(Reply {
                        status,
                        body: b"{}".to_vec(),
                        ..Reply::default()
                    });
                }
                let message = |c: &str| json!({"choices": [{"message": {"role": "assistant", "content": c}}]});
                if payload.get("stream") == Some(&json!(true)) {
                    let text = format!(
                        "data: {}\n\ndata: [DONE]\n\n",
                        json!({"choices": [{"delta": {"content": "SOAK_OK"}}]})
                    );
                    return Ok(Reply {
                        status: 200,
                        body: text.into_bytes(),
                        ttft_ms: Some(100.0),
                        elapsed_ms: 500.0,
                        ..Reply::default()
                    });
                }
                let body = match payload.get("tool_choice").and_then(Value::as_str) {
                    Some("required") => json!({"choices": [{"message": {
                        "role": "assistant", "content": null,
                        "tool_calls": [{"id": "c1", "type": "function",
                            "function": {"name": "soak_echo",
                                         "arguments": "{\"value\":\"SOAK_TOOL_OK\"}"}}]}}]}),
                    Some("none") => message("SOAK_TOOL_OK"),
                    _ => message("SOAK_OK"),
                };
                Ok(Reply {
                    status: 200,
                    body: body.to_string().into_bytes(),
                    ..Reply::default()
                })
            })
        }
    }

    async fn cycle(
        cat: &mut LiveCatalog,
        api: &[String],
        t: &dyn Transport,
        cfg: &Path,
        data: &Path,
    ) -> CycleSummary {
        run_cycle(cat, api, t, &cycle_options(), cfg, data).await
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_string()).collect()
    }

    /// A transport that notes, at every probe call, how many rows the validation file
    /// already holds.
    struct Watching {
        inner: Switch,
        dir: PathBuf,
        seen: std::sync::Arc<std::sync::Mutex<Vec<usize>>>,
    }

    impl Transport for Watching {
        fn chat(&self, payload: Value) -> BoxFuture<'_, Result<Reply, NetError>> {
            let rows = ValidationStore::new(&self.dir).load().len();
            if let Ok(mut v) = self.seen.lock() {
                v.push(rows);
            }
            self.inner.chat(payload)
        }
    }

    // R4-sonde D10: the cycle writes model-validation.json once, after the probes, instead
    // of a read-print-rename round before every probe.
    #[tokio::test]
    async fn evidence_is_written_once_after_the_probes() {
        let cfg = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let t = Watching {
            inner: Switch(AtomicU16::new(200)),
            dir: cfg.path().to_path_buf(),
            seen: seen.clone(),
        };
        let mut cat = LiveCatalog::new();
        let s = cycle(
            &mut cat,
            &ids(&["a/x", "b/y", "c/z"]),
            &t,
            cfg.path(),
            data.path(),
        )
        .await;
        assert_eq!(s.probed, 3);
        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty(), "the probes ran");
        assert!(
            seen.iter().all(|&rows| rows == 0),
            "no row of this cycle is on disk during the probes: {seen:?}"
        );
        let passed = ValidationStore::new(cfg.path()).passed();
        assert_eq!(passed.len(), 3, "{passed:?}");
    }

    // 9.2 point 2: a new model enters within one cycle; 200 -> 404 leaves within N=2 cycles
    // (REMOVE_AFTER) and comes back on a 200; a 503 member stays.
    #[tokio::test]
    async fn enters_leaves_and_returns() {
        let cfg = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let t = Switch(AtomicU16::new(200));
        let mut cat = LiveCatalog::new();
        let api = ids(&["a/x"]);

        let s = cycle(&mut cat, &api, &t, cfg.path(), data.path()).await;
        assert!(cat.contains("a/x"));
        assert_eq!(s.entered, ["a/x"]);

        t.0.store(503, Ordering::Relaxed);
        for _ in 0..4 {
            // Drop the proof so that the member is really probed each time.
            std::fs::remove_file(cfg.path().join(PROOF_FILE)).ok();
            cycle(&mut cat, &api, &t, cfg.path(), data.path()).await;
        }
        assert!(cat.contains("a/x"), "a 503 never removes a member");

        t.0.store(404, Ordering::Relaxed);
        cycle(&mut cat, &api, &t, cfg.path(), data.path()).await;
        assert!(cat.contains("a/x"), "one 404 is not enough");
        let s = cycle(&mut cat, &api, &t, cfg.path(), data.path()).await;
        assert!(!cat.contains("a/x"));
        assert_eq!(s.left, ["a/x"]);

        t.0.store(200, Ordering::Relaxed);
        cycle(&mut cat, &api, &t, cfg.path(), data.path()).await;
        assert!(cat.contains("a/x"), "back on a 200");

        let log = std::fs::read_to_string(data.path().join(EVENT_LOG)).unwrap();
        assert_eq!(log.lines().count(), 3, "entered, left, entered: {log}");
        assert!(log.contains("\"reason\""));
    }

    // The cycle writes the Python-schema validation file and never touches other config files.
    #[test]
    fn concurrent_proof_saves_never_truncate_the_file() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ProofStore::new(dir.path()));
        let stop = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();
        for n in 0..4 {
            let store = store.clone();
            let stop = stop.clone();
            handles.push(std::thread::spawn(move || {
                let mut i = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    let mut proofs = BTreeMap::new();
                    proofs.insert(
                        format!("vendor/model-{n}"),
                        Proof {
                            checked_at: i,
                            vision: Some(true),
                            ..Proof::default()
                        },
                    );
                    store.save(&proofs).unwrap();
                    i += 1;
                }
            }));
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
        while std::time::Instant::now() < deadline {
            let text = std::fs::read_to_string(&store.path).unwrap_or_default();
            if !text.is_empty() {
                assert!(serde_json::from_str::<Value>(&text).is_ok(), "{text}");
            }
        }
        stop.store(true, Ordering::Relaxed);
        for h in handles {
            h.join().unwrap();
        }
        let text = std::fs::read_to_string(&store.path).unwrap();
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert!(parsed["models"].is_object(), "{text}");
    }

    #[tokio::test]
    async fn evidence_files_are_written_and_nothing_else() {
        let cfg = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        std::fs::write(cfg.path().join("presets.json"), "[\"keep/me\"]").unwrap();
        let t = Switch(AtomicU16::new(200));
        let mut cat = LiveCatalog::new();
        run_cycle(
            &mut cat,
            &ids(&["a/x"]),
            &t,
            &cycle_options(),
            cfg.path(),
            data.path(),
        )
        .await;
        assert_eq!(ValidationStore::new(cfg.path()).passed(), ["a/x"]);
        assert!(
            ProofStore::new(cfg.path())
                .load(clock::now() as u64)
                .contains_key("a/x")
        );
        assert_eq!(
            std::fs::read_to_string(cfg.path().join("presets.json")).unwrap(),
            "[\"keep/me\"]"
        );
    }

    // A fresh passing proof stands: the second cycle sends nothing.
    #[tokio::test]
    async fn a_fresh_proof_is_not_probed_again() {
        let cfg = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let t = Switch(AtomicU16::new(200));
        let mut cat = LiveCatalog::new();
        let api = ids(&["a/x"]);
        let first = run_cycle(
            &mut cat,
            &api,
            &t,
            &cycle_options(),
            cfg.path(),
            data.path(),
        )
        .await;
        assert_eq!(first.probed, 1);
        let second = run_cycle(
            &mut cat,
            &api,
            &t,
            &cycle_options(),
            cfg.path(),
            data.path(),
        )
        .await;
        assert_eq!((second.probed, second.reused), (0, 1));
    }
}
