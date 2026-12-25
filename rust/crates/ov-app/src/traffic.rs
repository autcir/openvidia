//! Privacy-preserving measurements of completed client traffic. Samples contain no
//! prompts, response content, headers or keys. The bounded JSONL log survives restarts;
//! the in-memory window powers `/ops/traffic` and route ordering.

use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::caller::Caller;

const WINDOW: usize = 256;
const ORDER_WINDOW: usize = 20;
const MIN_ORDER_SAMPLES: usize = 5;
const MAX_LOG_BYTES: u64 = 1_000_000;
/// How long a run of failures speaks for a model. After it, one request tries the model again.
const SILENT_FOR_S: u64 = 2 * 60 * 60;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Complete,
    /// The stream ended without `[DONE]`: not a failure, not a completed answer.
    Incomplete,
    HttpError,
    UpstreamError,
    InvalidResponse,
    ClientDisconnected,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TrafficSample {
    pub ts: u64,
    pub requested_model: String,
    pub served_model: String,
    pub provider: Option<String>,
    pub ttft_s: Option<f64>,
    pub total_s: f64,
    pub completion_tokens: Option<u64>,
    pub outcome: Outcome,
    pub status: Option<u16>,
    /// The user agent the client sent, when it sent one: who is asking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// The peer address the router saw for that request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_addr: Option<String>,
    /// Why this proxy refused without an answer from upstream: `slots_full`, `keys_resting` or
    /// `account_throttled`. The three ask for different cures and all read 429 without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug)]
pub struct TrafficStore {
    samples: Mutex<HashMap<String, VecDeque<TrafficSample>>>,
    /// Serialises the whole append (buffer, rotation, write). Two concurrent requests
    /// sharing the file used to interleave and corrupt a line of the JSONL log.
    write: Mutex<()>,
    path: PathBuf,
}

impl TrafficStore {
    pub fn load(data_dir: &Path) -> Self {
        // The data directory may not exist on a fresh install; without it every append
        // would fail silently and the measurements would live only in memory.
        let _ = std::fs::create_dir_all(data_dir);
        let path = data_dir.join("traffic.jsonl");
        let mut samples: HashMap<String, VecDeque<TrafficSample>> = HashMap::new();
        if let Ok(text) = std::fs::read_to_string(&path) {
            for sample in text
                .lines()
                .filter_map(|line| serde_json::from_str::<TrafficSample>(line).ok())
            {
                push_sample(&mut samples, sample);
            }
        }
        Self {
            samples: Mutex::new(samples),
            write: Mutex::new(()),
            path,
        }
    }

    pub fn record(&self, sample: TrafficSample) {
        if sample.served_model.is_empty() {
            return;
        }
        {
            let mut all = self.samples.lock().unwrap_or_else(PoisonError::into_inner);
            push_sample(&mut all, sample.clone());
        }
        self.append(&sample);
    }

    /// Append one line to the JSONL log. The line is built in memory and written with a
    /// single `write_all`, inside a lock that also covers the rotation, so concurrent
    /// requests cannot interleave two lines or rename the file at the same time.
    /// A measurement must never fail a client request: every error is dropped.
    fn append(&self, sample: &TrafficSample) {
        let Ok(mut line) = serde_json::to_vec(sample) else {
            return;
        };
        line.push(b'\n');
        let _guard = self.write.lock().unwrap_or_else(PoisonError::into_inner);
        if std::fs::metadata(&self.path).is_ok_and(|m| m.len() >= MAX_LOG_BYTES) {
            let previous = self.path.with_file_name("traffic.previous.jsonl");
            let _ = std::fs::rename(&self.path, previous);
        }
        let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        else {
            return;
        };
        let _ = file.write_all(&line);
    }

    /// Reorder only the candidates admitted by the route. Transport reliability comes
    /// first, then median TTFT. Unknown models keep their relative order after measured ones.
    ///
    /// Only samples that say something about the model count: a client closing its
    /// connection is not a model failure, so `ClientDisconnected` leaves both the
    /// numerator and the denominator of the reliability. A model left without enough
    /// usable recent samples is unmeasured, not unreliable.
    pub fn order(&self, mut models: Vec<String>) -> Vec<String> {
        let all = self.samples.lock().unwrap_or_else(PoisonError::into_inner);
        let metric = |model: &String| {
            all.get(model).and_then(|series| {
                let recent: Vec<&TrafficSample> = series
                    .iter()
                    .rev()
                    .take(ORDER_WINDOW)
                    .filter(|sample| sample.outcome != Outcome::ClientDisconnected)
                    .collect();
                (recent.len() >= MIN_ORDER_SAMPLES).then(|| {
                    let complete = recent
                        .iter()
                        .filter(|sample| sample.outcome == Outcome::Complete)
                        .count();
                    let reliability = complete as f64 / recent.len() as f64;
                    let mut ttft: Vec<f64> =
                        recent.iter().filter_map(|sample| sample.ttft_s).collect();
                    let latency = percentile(&mut ttft, 0.50).unwrap_or(f64::INFINITY);
                    (reliability, latency)
                })
            })
        };
        models.sort_by(|a, b| match (metric(a), metric(b)) {
            (Some((ar, at)), Some((br, bt))) => br.total_cmp(&ar).then_with(|| at.total_cmp(&bt)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        });
        models
    }

    /// Whether every recent request to this model failed. A circuit resets after two minutes, so a
    /// model that has been down for hours kept taking a request and holding it until the timeout.
    ///
    /// A rate limit is about the key and a closed connection about the client: neither counts.
    pub fn is_silent(&self, model: &str) -> bool {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.is_silent_at(model, now)
    }

    fn is_silent_at(&self, model: &str, now: u64) -> bool {
        let all = self.samples.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(series) = all.get(model) else {
            return false;
        };
        let recent: Vec<&TrafficSample> = series
            .iter()
            .rev()
            .filter(|s| s.outcome != Outcome::ClientDisconnected && s.status != Some(429))
            .take(ORDER_WINDOW)
            .collect();
        recent.len() >= MIN_ORDER_SAMPLES
            && recent[0].ts.saturating_add(SILENT_FOR_S) >= now
            && !recent
                .iter()
                .any(|s| matches!(s.outcome, Outcome::Complete | Outcome::Incomplete))
    }

    pub fn snapshot(&self) -> Value {
        let all = self.samples.lock().unwrap_or_else(PoisonError::into_inner);
        let mut models: Vec<_> = all.iter().collect();
        models.sort_by(|a, b| a.0.cmp(b.0));
        let rows: Vec<Value> = models
            .into_iter()
            .map(|(model, series)| {
                let samples: Vec<&TrafficSample> = series.iter().collect();
                let recent: Vec<&TrafficSample> = series.iter().rev().take(ORDER_WINDOW).collect();
                let mut ttft: Vec<f64> = samples.iter().filter_map(|sample| sample.ttft_s).collect();
                let mut total: Vec<f64> = samples.iter().map(|sample| sample.total_s).collect();
                let mut ttft_for_p50 = ttft.clone();
                let complete = count(series, Outcome::Complete);
                let tokens: u64 = samples.iter().filter_map(|sample| sample.completion_tokens).sum();
                let token_seconds: f64 = samples
                    .iter()
                    .filter(|sample| sample.completion_tokens.is_some())
                    .map(|sample| sample.total_s)
                    .sum();
                let mut recent_ttft: Vec<f64> =
                    recent.iter().filter_map(|sample| sample.ttft_s).collect();
                let mut recent_ttft_for_p50 = recent_ttft.clone();
                let mut recent_total: Vec<f64> =
                    recent.iter().map(|sample| sample.total_s).collect();
                let recent_complete = recent
                    .iter()
                    .filter(|sample| sample.outcome == Outcome::Complete)
                    .count();
                let recent_tokens: u64 = recent
                    .iter()
                    .filter_map(|sample| sample.completion_tokens)
                    .sum();
                let recent_token_seconds: f64 = recent
                    .iter()
                    .filter(|sample| sample.completion_tokens.is_some())
                    .map(|sample| sample.total_s)
                    .sum();
                json!({
                    "model": model,
                    "samples": series.len(),
                    "complete": complete,
                    "incomplete": count(series, Outcome::Incomplete),
                    "http_error": count(series, Outcome::HttpError),
                    "upstream_error": count(series, Outcome::UpstreamError),
                    "invalid_response": count(series, Outcome::InvalidResponse),
                    "client_disconnected": count(series, Outcome::ClientDisconnected),
                    "reliability": if series.is_empty() { 0.0 } else { complete as f64 / series.len() as f64 },
                    "ttft_p50_s": percentile(&mut ttft_for_p50, 0.50),
                    "ttft_p95_s": percentile(&mut ttft, 0.95),
                    "total_p50_s": percentile(&mut total, 0.50),
                    "completion_tokens": tokens,
                    "tokens_per_s": (token_seconds > 0.0).then_some(tokens as f64 / token_seconds),
                    // The latest window reflects the current policy; the full window
                    // still carries the history for p95 and reliability.
                    "recent": {
                        "samples": recent.len(),
                        "reliability": if recent.is_empty() { 0.0 } else { recent_complete as f64 / recent.len() as f64 },
                        "ttft_p50_s": percentile(&mut recent_ttft_for_p50, 0.50),
                        "ttft_p95_s": percentile(&mut recent_ttft, 0.95),
                        "total_p50_s": percentile(&mut recent_total, 0.50),
                        "tokens_per_s": (recent_token_seconds > 0.0).then_some(recent_tokens as f64 / recent_token_seconds),
                    },
                })
            })
            .collect();
        json!({"window_per_model": WINDOW, "order_min_samples": MIN_ORDER_SAMPLES, "models": rows})
    }
}

fn push_sample(samples: &mut HashMap<String, VecDeque<TrafficSample>>, sample: TrafficSample) {
    let series = samples.entry(sample.served_model.clone()).or_default();
    if series.len() == WINDOW {
        series.pop_front();
    }
    series.push_back(sample);
}

fn count(series: &VecDeque<TrafficSample>, outcome: Outcome) -> usize {
    series
        .iter()
        .filter(|sample| sample.outcome == outcome)
        .count()
}

fn percentile(values: &mut [f64], quantile: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let rank = (values.len() as f64 * quantile).ceil() as usize;
    values.get(rank.saturating_sub(1)).copied()
}

/// One observation per client request. Dropping an unfinished body is evidence of a
/// disconnected client, not a successful response.
#[derive(Debug)]
pub struct Observation {
    store: Arc<TrafficStore>,
    caller: Caller,
    requested_model: String,
    served_model: Option<String>,
    provider: Option<String>,
    started: Instant,
    ttft_s: Option<f64>,
    completion_tokens: Option<u64>,
    reason: Option<String>,
    finished: bool,
}

impl Observation {
    pub fn new(store: &Arc<TrafficStore>, requested_model: &str, caller: Caller) -> Self {
        Self {
            store: store.clone(),
            caller,
            requested_model: requested_model.to_string(),
            served_model: None,
            provider: None,
            started: Instant::now(),
            ttft_s: None,
            completion_tokens: None,
            reason: None,
            finished: false,
        }
    }

    pub fn served(&mut self, model: &str, provider: Option<&str>, first_frame_ready: bool) {
        self.served_model = Some(model.to_string());
        self.provider = provider.map(str::to_string);
        if first_frame_ready {
            self.mark_ttft();
        }
    }

    pub fn mark_ttft(&mut self) {
        if self.ttft_s.is_none() {
            self.ttft_s = Some(self.started.elapsed().as_secs_f64());
        }
    }

    pub fn on_json(&mut self, value: &Value) {
        let usage = value.get("usage");
        let tokens = usage
            .and_then(|u| u.get("completion_tokens"))
            .or_else(|| usage.and_then(|u| u.get("output_tokens")))
            .or_else(|| {
                value
                    .get("usageMetadata")
                    .and_then(|u| u.get("candidatesTokenCount"))
            })
            .and_then(Value::as_u64);
        if tokens.is_some() {
            self.completion_tokens = tokens;
        }
    }

    pub fn complete(&mut self) {
        self.finish_with(Outcome::Complete, None);
    }

    /// End the observation once, with the outcome the transport actually showed.
    pub fn finish(&mut self, outcome: Outcome) {
        self.finish_with(outcome, None);
    }

    pub fn fail(&mut self, outcome: Outcome, status: Option<u16>) {
        self.finish_with(outcome, status);
    }

    /// End with the refusal the client is about to read, keeping the reason its body carries.
    pub fn refused(&mut self, status: u16, body: &Value) {
        self.reason = body
            .get("reason")
            .and_then(Value::as_str)
            .map(str::to_string);
        self.finish_with(Outcome::HttpError, Some(status));
    }

    fn finish_with(&mut self, outcome: Outcome, status: Option<u16>) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.record(outcome, status);
    }

    fn record(&self, outcome: Outcome, status: Option<u16>) {
        let Some(served_model) = self.served_model.clone() else {
            return;
        };
        self.store.record(TrafficSample {
            ts: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_secs()),
            requested_model: self.requested_model.clone(),
            served_model,
            provider: self.provider.clone(),
            ttft_s: self.ttft_s,
            total_s: self.started.elapsed().as_secs_f64(),
            completion_tokens: self.completion_tokens,
            outcome,
            status,
            client: self.caller.user_agent.clone(),
            client_addr: self.caller.peer.map(|peer| peer.to_string()),
            reason: self.reason.clone(),
        });
    }
}

impl Drop for Observation {
    fn drop(&mut self) {
        if !self.finished {
            self.record(Outcome::ClientDisconnected, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caller::Peer;
    use axum::http::HeaderMap;

    fn sample(model: &str, ttft: f64, outcome: Outcome) -> TrafficSample {
        TrafficSample {
            ts: 1,
            requested_model: model.into(),
            served_model: model.into(),
            provider: None,
            ttft_s: Some(ttft),
            total_s: ttft + 1.0,
            completion_tokens: Some(10),
            outcome,
            status: None,
            client: None,
            client_addr: None,
            reason: None,
        }
    }

    #[test]
    fn five_real_samples_flip_the_order_and_reliability_wins() {
        let dir = tempfile::tempdir().unwrap();
        let store = TrafficStore::load(dir.path());
        for _ in 0..5 {
            store.record(sample("slow/ok", 2.0, Outcome::Complete));
            store.record(sample("fast/flaky", 0.2, Outcome::UpstreamError));
        }
        let models = vec!["unknown/new".into(), "slow/ok".into(), "fast/flaky".into()];
        assert_eq!(
            store.order(models),
            ["slow/ok", "fast/flaky", "unknown/new"]
        );
        for _ in 0..5 {
            store.record(sample("fast/flaky", 0.2, Outcome::Complete));
        }
        let models = vec!["slow/ok".into(), "fast/flaky".into()];
        assert_eq!(store.order(models), ["slow/ok", "fast/flaky"]);
    }

    #[test]
    fn a_model_that_only_failed_is_silent_until_it_answers_or_time_passes() {
        let dir = tempfile::tempdir().unwrap();
        let store = TrafficStore::load(dir.path());
        for _ in 0..4 {
            store.record(sample("vendor/down", 1.0, Outcome::HttpError));
        }
        assert!(!store.is_silent_at("vendor/down", 1), "too few to say");
        store.record(sample("vendor/down", 1.0, Outcome::HttpError));
        store.record(sample("vendor/down", 1.0, Outcome::ClientDisconnected));
        assert!(store.is_silent_at("vendor/down", 1));
        assert!(!store.is_silent_at("vendor/down", 2 + SILENT_FOR_S));
        store.record(sample("vendor/down", 1.0, Outcome::Complete));
        assert!(!store.is_silent_at("vendor/down", 1));

        for _ in 0..9 {
            let mut limited = sample("vendor/busy", 1.0, Outcome::HttpError);
            limited.status = Some(429);
            store.record(limited);
        }
        assert!(!store.is_silent_at("vendor/busy", 1), "a limit of the key");
        assert!(!store.is_silent_at("vendor/new", 1));
    }

    #[test]
    fn samples_survive_restart_and_api_reports_percentiles() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = TrafficStore::load(dir.path());
            for i in 1..=5 {
                store.record(sample("vendor/model", i as f64, Outcome::Complete));
            }
        }
        let store = TrafficStore::load(dir.path());
        let snapshot = store.snapshot();
        assert_eq!(snapshot["models"][0]["samples"], 5);
        assert_eq!(snapshot["models"][0]["ttft_p50_s"], 3.0);
        assert_eq!(snapshot["models"][0]["ttft_p95_s"], 5.0);
        assert_eq!(snapshot["models"][0]["completion_tokens"], 50);
    }

    #[test]
    fn snapshot_reports_a_recent_window_next_to_the_full_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = TrafficStore::load(dir.path());
        for _ in 0..30 {
            store.record(sample("vendor/model", 5.0, Outcome::Complete));
        }
        for _ in 0..20 {
            store.record(sample("vendor/model", 0.5, Outcome::Complete));
        }
        let snapshot = store.snapshot();
        let row = &snapshot["models"][0];
        assert_eq!(row["samples"], 50);
        assert_eq!(row["ttft_p50_s"], 5.0);
        assert_eq!(row["recent"]["samples"], 20);
        assert_eq!(row["recent"]["ttft_p50_s"], 0.5);
        assert_eq!(row["recent"]["total_p50_s"], 1.5);
        assert_eq!(row["recent"]["reliability"], 1.0);
        assert_eq!(row["recent"]["tokens_per_s"], json!(10.0 / 1.5));
    }

    #[test]
    fn dropped_observation_is_not_a_success() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(TrafficStore::load(dir.path()));
        let mut observation = Observation::new(&store, "alias", Caller::default());
        observation.served("vendor/model", None, false);
        drop(observation);
        assert_eq!(store.snapshot()["models"][0]["client_disconnected"], 1);
        assert_eq!(store.snapshot()["models"][0]["complete"], 0);
    }

    #[test]
    fn requested_and_served_models_are_separate_in_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(TrafficStore::load(dir.path()));
        let mut observation = Observation::new(&store, "openvidia", Caller::default());
        observation.served("vendor/model", None, false);
        observation.complete();
        let text = std::fs::read_to_string(dir.path().join("traffic.jsonl")).unwrap();
        let sample: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(sample["requested_model"], "openvidia");
        assert_eq!(sample["served_model"], "vendor/model");
    }

    #[test]
    fn the_jsonl_row_names_the_client_that_asked() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(TrafficStore::load(dir.path()));
        let caller = Caller::new(
            &HeaderMap::from_iter([(
                axum::http::header::USER_AGENT,
                "opencode/2.5.1".parse().unwrap(),
            )]),
            Peer(Some("127.0.0.1:51234".parse().unwrap())),
        );
        let mut observation = Observation::new(&store, "openvidia", caller);
        observation.served("vendor/model", None, false);
        observation.complete();
        let text = std::fs::read_to_string(dir.path().join("traffic.jsonl")).unwrap();
        let sample: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(sample["client"], "opencode/2.5.1");
        assert_eq!(sample["client_addr"], "127.0.0.1:51234");
    }

    #[test]
    fn an_unidentified_request_leaves_the_client_fields_out() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(TrafficStore::load(dir.path()));
        let mut observation = Observation::new(&store, "openvidia", Caller::default());
        observation.served("vendor/model", None, false);
        observation.complete();
        let text = std::fs::read_to_string(dir.path().join("traffic.jsonl")).unwrap();
        let sample: Value = serde_json::from_str(text.trim()).unwrap();
        assert!(sample.get("client").is_none());
        assert!(sample.get("client_addr").is_none());
    }

    #[test]
    fn a_missing_data_directory_is_created_before_persisting() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("not").join("yet");
        let store = TrafficStore::load(&nested);
        store.record(sample("vendor/model", 1.0, Outcome::Complete));
        let lines = std::fs::read_to_string(nested.join("traffic.jsonl")).unwrap();
        assert_eq!(lines.lines().count(), 1);
    }

    #[test]
    fn concurrent_records_leave_every_line_of_the_log_parseable() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(TrafficStore::load(dir.path()));
        let writers: Vec<_> = (0..2)
            .map(|_| {
                let store = store.clone();
                std::thread::spawn(move || {
                    for _ in 0..200 {
                        store.record(sample("vendor/model", 1.0, Outcome::Complete));
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let text = std::fs::read_to_string(dir.path().join("traffic.jsonl")).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 400);
        for line in lines {
            serde_json::from_str::<TrafficSample>(line).unwrap();
        }
    }

    #[test]
    fn client_disconnects_do_not_demote_a_healthy_model_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = TrafficStore::load(dir.path());
        for _ in 0..5 {
            store.record(sample("healthy/model", 1.0, Outcome::Complete));
        }
        for _ in 0..20 {
            store.record(sample("dropped/model", 0.1, Outcome::ClientDisconnected));
        }
        let ranked = store.order(vec![
            "dropped/model".into(),
            "never/seen".into(),
            "healthy/model".into(),
        ]);
        assert_eq!(ranked, ["healthy/model", "dropped/model", "never/seen"]);
        // A series of only client disconnects carries no measurement, exactly like a model
        // never seen: neither one is pushed above the other.
        assert_eq!(
            store.order(vec!["dropped/model".into(), "never/seen".into()]),
            ["dropped/model", "never/seen"]
        );
        assert_eq!(
            store.order(vec!["never/seen".into(), "dropped/model".into()]),
            ["never/seen", "dropped/model"]
        );
    }

    #[test]
    fn client_disconnects_are_not_counted_against_reliability_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = TrafficStore::load(dir.path());
        // 6 complete answers against 12 dropped clients: the model is reliable and fast.
        for _ in 0..6 {
            store.record(sample("vendor/fast", 0.2, Outcome::Complete));
        }
        for _ in 0..12 {
            store.record(sample("vendor/fast", 0.1, Outcome::ClientDisconnected));
        }
        for _ in 0..5 {
            store.record(sample("vendor/slow", 1.0, Outcome::Complete));
        }
        assert_eq!(
            store.order(vec!["vendor/slow".into(), "vendor/fast".into()]),
            ["vendor/fast", "vendor/slow"]
        );
    }
}
