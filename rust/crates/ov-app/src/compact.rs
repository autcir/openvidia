//! Network compaction: the summarising half of `openvidia/compaction.py`
//! (`maybe_compact`, `_summarize`, `_start_summarize`, the rolling cache and the learned
//! context windows). The pure half (estimates, trim, assemble) is `ov_protocol::compaction`.
//!
//! Behaviour kept from the Python: below the budget nothing changes (`compaction.py:787`);
//! a cached summary that still fits is reused (`:822`); otherwise one background job per
//! conversation summarises the older turns while the request waits at most `inline_deadline`
//! seconds; whatever is not ready is served from the ladder summary-so-far then trim.
//! Differences: the number of summarize attempts and the per-attempt timeout are those of
//! the shared rotation (`forward`), not `max_summarize_attempts` / `summarize_timeout`.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::http::HeaderMap;
use bytes::Bytes;
use ov_protocol::compaction as pure;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::forward::{AppState, Request, forward};
use crate::model_options;
use crate::upstream::OpenedBody;

const ROLLING_CAP: usize = 256;
const CONV_KEY_PREFIX_MSGS: usize = 4;
/// Value the removed probe wrote when it could not parse a window (`compaction.py:132`).
const PROBE_ARTIFACT_WINDOW: i64 = 325_000;
const SETTINGS_TTL: Duration = Duration::from_secs(5);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `_DEFAULTS` merged with `compaction.json` (`compaction.py:38-101`, `:216-236`).
#[derive(Clone, Debug)]
pub struct Settings {
    pub enabled: bool,
    pub budget_tokens: i64,
    pub keep_recent: usize,
    pub summary_max_tokens: u64,
    pub reserved_tokens: i64,
    pub compact_ratio: f64,
    pub summary_model: String,
    pub summary_job_timeout: f64,
    pub inline_deadline: f64,
    pub summary_msg_chars: usize,
    pub summary_input_chars: usize,
    pub min_healthy_fraction: f64,
    pub model_budgets: HashMap<String, i64>,
}

impl Settings {
    pub fn from_value(v: &Value) -> Self {
        let num = |k: &str, d: f64| v.get(k).and_then(Value::as_f64).unwrap_or(d);
        // Python truthiness of `cfg["enabled"]`; absent means on.
        let enabled = match v.get("enabled") {
            None => true,
            Some(Value::Bool(b)) => *b,
            Some(Value::Null) => false,
            Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
            Some(Value::String(s)) => !s.is_empty(),
            Some(Value::Array(a)) => !a.is_empty(),
            Some(Value::Object(o)) => !o.is_empty(),
        };
        Self {
            enabled,
            budget_tokens: num("budget_tokens", 80_000.0) as i64,
            keep_recent: num("keep_recent", 8.0) as usize,
            summary_max_tokens: num("summary_max_tokens", 1024.0) as u64,
            reserved_tokens: num("reserved_tokens", 8000.0) as i64,
            compact_ratio: num("compact_ratio", 0.6),
            summary_model: v
                .get("summary_model")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            summary_job_timeout: num("summary_job_timeout", 90.0),
            inline_deadline: num("inline_deadline", 6.0),
            summary_msg_chars: num("summary_msg_chars", 4_000.0) as usize,
            summary_input_chars: num("summary_input_chars", 120_000.0) as usize,
            min_healthy_fraction: num("min_healthy_fraction", 0.25),
            model_budgets: v
                .get("model_budgets")
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, x)| Some((k.clone(), x.as_i64()?)))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    pub fn load(dir: &Path) -> Self {
        let v = std::fs::read_to_string(dir.join("compaction.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .unwrap_or(Value::Null);
        Self::from_value(&v)
    }
}

/// `model_limits.json` (`_load_learned`): learned windows, the probe artefact discarded.
pub fn load_learned(dir: &Path) -> HashMap<String, i64> {
    let Some(Value::Object(m)) = std::fs::read_to_string(dir.join("model_limits.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return HashMap::new();
    };
    m.iter()
        .filter_map(|(k, v)| Some((k.clone(), v.as_i64()?)))
        .filter(|(_, v)| *v > 0 && *v != PROBE_ARTIFACT_WINDOW)
        .collect()
}

/// `note_context_limit` (`compaction.py:162-181`): learn the window an upstream rejection
/// states ("maximum context length is N") and keep it on disk. Costs nothing.
pub fn note_context_limit(dir: &Path, model: &str, body: &str) -> Option<u64> {
    if model.is_empty() || body.is_empty() {
        return None;
    }
    let limit = pure::parse_context_limit(body)?;
    let mut known = load_learned(dir);
    if known.get(model) == Some(&(limit as i64)) {
        return Some(limit);
    }
    known.insert(model.to_string(), limit as i64);
    let doc: serde_json::Map<String, Value> =
        known.into_iter().map(|(k, v)| (k, json!(v))).collect();
    if let Ok(text) = serde_json::to_string_pretty(&Value::Object(doc)) {
        let _ = crate::config::write_private(&dir.join("model_limits.json"), &text);
    }
    Some(limit)
}

/// `_resolve_budget` (`compaction.py:201-210`).
pub fn resolve_budget(cfg: &Settings, learned: &HashMap<String, i64>, model: &str) -> i64 {
    pure::resolve_budget(
        cfg.model_budgets.get(model).copied(),
        learned.get(model).copied(),
        cfg.budget_tokens,
    )
}

fn content_text(m: &Value) -> String {
    match m.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => "null".to_string(),
        Some(other) => other.to_string(),
    }
}

/// `_render` for one message (`compaction.py:262-274`).
fn render(m: &Value) -> String {
    let role = m.get("role").and_then(Value::as_str).unwrap_or("?");
    let mut c = content_text(m);
    if let Some(Value::Array(calls)) = m.get("tool_calls")
        && !calls.is_empty()
    {
        let names: Vec<&str> = calls
            .iter()
            .map(|t| {
                t.get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
            })
            .collect();
        c.push_str(&format!(" [tool_calls: {}]", names.join(", ")));
    }
    format!("{role}: {c}")
}

/// `_clip` (`compaction.py:277-283`): head and tail of an oversized blob.
fn clip(text: &str, cap: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if cap == 0 || chars.len() <= cap {
        return text.to_string();
    }
    let head = cap * 2 / 3;
    let tail = cap - head;
    let h: String = chars[..head].iter().collect();
    let t: String = chars[chars.len() - tail..].iter().collect();
    format!("{h}\n…[{} chars omitted]…\n{t}", chars.len() - cap)
}

/// `_render_for_summary` (`compaction.py:286-306`): bounded summarizer input.
pub fn render_for_summary(messages: &[Value], msg_cap: usize, total_cap: usize) -> String {
    let rendered: Vec<String> = messages.iter().map(|m| clip(&render(m), msg_cap)).collect();
    let out = rendered.join("\n");
    if total_cap > 0 && out.chars().count() > total_cap {
        let mut kept: Vec<&String> = Vec::new();
        let mut size = 0usize;
        for line in rendered.iter().rev() {
            let n = line.chars().count();
            if size + n > total_cap {
                break;
            }
            kept.insert(0, line);
            size += n + 1;
        }
        let body: Vec<&str> = kept.iter().map(|s| s.as_str()).collect();
        return format!("[older messages elided]\n{}", body.join("\n"));
    }
    out
}

fn digest(msgs: &[&Value]) -> String {
    let mut h = Sha256::new();
    for m in msgs {
        h.update(render(m).as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// `_conv_key`: hash of the system block and the first messages; independent of length.
pub fn conv_key(system_block: &[Value], rest: &[Value]) -> String {
    let all: Vec<&Value> = system_block
        .iter()
        .chain(rest.iter().take(CONV_KEY_PREFIX_MSGS))
        .collect();
    digest(&all)
}

pub fn fingerprint(msgs: &[Value]) -> String {
    digest(&msgs.iter().collect::<Vec<_>>())
}

/// Compact `payload["messages"]` in place; `true` when it changed.
pub async fn compact_payload(st: &Arc<AppState>, payload: &mut Value) -> bool {
    let model = payload
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let new = match payload.get("messages").and_then(Value::as_array) {
        Some(msgs) => st.compactor.maybe_compact(st, msgs, &model).await,
        None => None,
    };
    match new {
        Some(n) => {
            payload["messages"] = Value::Array(n);
            true
        }
        None => false,
    }
}

enum SummaryError {
    NotFound,
    Timeout,
    Other(String),
}

#[derive(Default)]
struct Rolling {
    map: HashMap<String, (usize, String, String)>,
    order: VecDeque<String>,
}

/// Process-wide compaction state: rolling summaries, in-flight jobs, retry deferrals.
#[derive(Default)]
pub struct Compactor {
    rolling: Mutex<Rolling>,
    inflight: Mutex<HashMap<String, watch::Receiver<bool>>>,
    retry_at: Mutex<HashMap<(String, String), Instant>>,
    settings: Mutex<Option<(Instant, Settings)>>,
}

impl Compactor {
    fn settings(&self, dir: &Path) -> Settings {
        let mut g = lock(&self.settings);
        if let Some((at, s)) = g.as_ref()
            && at.elapsed() < SETTINGS_TTL
        {
            return s.clone();
        }
        let s = Settings::load(dir);
        *g = Some((Instant::now(), s.clone()));
        s
    }

    /// `_cache_put`: FIFO eviction at 256 conversations.
    fn cache_put(&self, ck: &str, covered: usize, summary: String, fp: String) {
        let mut g = lock(&self.rolling);
        if !g.map.contains_key(ck) {
            if g.map.len() >= ROLLING_CAP
                && let Some(old) = g.order.pop_front()
            {
                g.map.remove(&old);
            }
            g.order.push_back(ck.to_string());
        }
        g.map.insert(ck.to_string(), (covered, summary, fp));
    }

    /// `_cache_get`: the cached summary if it is a valid prefix of the current history.
    fn cache_get(&self, ck: &str, old: &[Value]) -> Option<(usize, String)> {
        let (covered, summary, fp) = lock(&self.rolling).map.get(ck).cloned()?;
        if covered > old.len() || fingerprint(&old[..covered]) != fp {
            return None;
        }
        Some((covered, summary))
    }

    /// Return the compacted messages, or `None` when the request should go as it is.
    pub async fn maybe_compact(
        &self,
        st: &Arc<AppState>,
        messages: &[Value],
        model: &str,
    ) -> Option<Vec<Value>> {
        let cfg = self.settings(&st.config_dir);
        if !cfg.enabled || messages.len() < 4 {
            return None;
        }
        let reserved = cfg.reserved_tokens;
        let active = if model.is_empty() {
            st.default_model()
        } else {
            model.to_string()
        };
        let learned = load_learned(&st.config_dir);
        let budget = (resolve_budget(&cfg, &learned, &active) - reserved).max(reserved);
        let budget_u = budget.max(0) as usize;
        if pure::estimate_tokens(messages) <= budget_u {
            return None;
        }
        let target = ((budget as f64 * cfg.compact_ratio) as i64)
            .max(reserved)
            .max(0) as usize;
        let (system_block, rest) = pure::split(messages);
        if rest.len() < 2 {
            return None;
        }
        let ck = conv_key(system_block, rest);
        let reserve = cfg.summary_max_tokens as usize + 64;
        let (mut covered, mut base) = match self.cache_get(&ck, rest) {
            Some((c, s)) => (c, Some(s)),
            None => (0, None),
        };

        if let Some(b) = &base {
            // Fast path: cached summary plus everything after it, verbatim.
            let mut candidate = system_block.to_vec();
            candidate.push(pure::summary_block(b));
            candidate.extend_from_slice(&rest[pure::safe_cut(rest, covered)..]);
            if pure::estimate_tokens(&candidate) <= budget_u {
                return Some(candidate);
            }
        }

        let keep_n = pure::split_point(system_block, rest, target, reserve);
        let split = pure::safe_cut(rest, rest.len().saturating_sub(keep_n));
        let new_msgs: Vec<Value> = rest[covered.min(split)..split].to_vec();
        if new_msgs.is_empty() {
            return Some(match &base {
                Some(b) => pure::assemble(
                    system_block,
                    b,
                    &rest[pure::safe_cut(rest, covered)..],
                    &[],
                    target,
                ),
                None => pure::trim(system_block, rest, target, cfg.keep_recent),
            });
        }

        let user_model = st.default_model();
        let summary_model = if cfg.summary_model.is_empty() {
            user_model.clone()
        } else {
            cfg.summary_model.clone()
        };
        let (live, total) = st.pool.count_live();
        let min_healthy = ((total as f64 * cfg.min_healthy_fraction) as usize).max(1);
        let existing = lock(&self.inflight).get(&ck).cloned();
        let mut waiter: Option<watch::Receiver<bool>> = None;
        if let Some(rx) = existing.filter(|rx| !*rx.borrow()) {
            waiter = Some(rx);
        } else if lock(&self.retry_at)
            .get(&(ck.clone(), summary_model.clone()))
            .is_some_and(|t| Instant::now() < *t)
        {
            st.log("⧉ compaction: deferring summarize after upstream timeout");
        } else if live < min_healthy {
            st.log(&format!(
                "⧉ compaction: pool saturated ({live}/{total} healthy) → no summarize this turn"
            ));
        } else if !summary_model.is_empty() {
            waiter = Some(self.start(
                st,
                &cfg,
                ck.clone(),
                split,
                fingerprint(&rest[..split]),
                summary_model,
                user_model,
                base.clone(),
                new_msgs,
            ));
        }

        if let Some(mut rx) = waiter {
            let deadline = Duration::from_secs_f64(cfg.inline_deadline.max(0.0));
            let done = tokio::time::timeout(deadline, rx.wait_for(|d| *d)).await;
            if done.is_err() {
                st.log(&format!(
                    "⧉ compaction: summarize still running (>{:.0}s) → serving now, summary lands next turn",
                    cfg.inline_deadline
                ));
            }
            if let Some((c, s)) = self.cache_get(&ck, rest)
                && c >= covered
            {
                covered = c;
                base = Some(s);
            }
        }

        if let Some(b) = base {
            let result = pure::assemble(
                system_block,
                &b,
                &rest[pure::safe_cut(rest, covered)..],
                &[],
                target,
            );
            st.log(&format!(
                "⧉ compaction: summary covers {covered}/{} msg (~{} tok)",
                rest.len(),
                pure::estimate_tokens(&result)
            ));
            return Some(result);
        }
        let trimmed = pure::trim(system_block, rest, target, cfg.keep_recent);
        st.log(&format!(
            "⧉ compaction: trim → {} msg (~{} tok)",
            trimmed.len(),
            pure::estimate_tokens(&trimmed)
        ));
        Some(trimmed)
    }

    /// `_start_summarize`: the single background job for this conversation.
    #[allow(clippy::too_many_arguments)]
    fn start(
        &self,
        st: &Arc<AppState>,
        cfg: &Settings,
        ck: String,
        covered_target: usize,
        fp: String,
        model: String,
        fallback_model: String,
        base: Option<String>,
        new_msgs: Vec<Value>,
    ) -> watch::Receiver<bool> {
        let (tx, rx) = watch::channel(false);
        lock(&self.inflight).insert(ck.clone(), rx.clone());
        let st = st.clone();
        let cfg = cfg.clone();
        let started = Instant::now();
        tokio::spawn(async move {
            let job = Duration::from_secs_f64(cfg.summary_job_timeout.max(1.0));
            let attempt = |m: String| {
                let (st, cfg, base, new_msgs) =
                    (st.clone(), cfg.clone(), base.clone(), new_msgs.clone());
                async move { summarize(&st, &m, base.as_deref(), &new_msgs, &cfg).await }
            };
            let mut used = model.clone();
            let run = async {
                match attempt(model.clone()).await {
                    Err(SummaryError::NotFound)
                        if !fallback_model.is_empty() && fallback_model != model =>
                    {
                        st.log(&format!(
                            "⧉ compaction: summary_model {model:?} not found upstream → {fallback_model}"
                        ));
                        used = fallback_model.clone();
                        attempt(fallback_model.clone()).await
                    }
                    other => other,
                }
            };
            let result = tokio::time::timeout(job, run)
                .await
                .unwrap_or(Err(SummaryError::Timeout));
            let elapsed = started.elapsed().as_secs_f64();
            match result {
                Ok(summary) => {
                    st.log(&format!(
                        "⧉ compaction: summarized {} new msg (covers {covered_target}) → {} char in {elapsed:.1}s (model={used})",
                        new_msgs.len(),
                        summary.chars().count()
                    ));
                    st.compactor.cache_put(&ck, covered_target, summary, fp);
                }
                Err(e) => {
                    let what = match &e {
                        SummaryError::NotFound => "model not found".to_string(),
                        SummaryError::Timeout => "timeout".to_string(),
                        SummaryError::Other(m) => m.clone(),
                    };
                    if matches!(e, SummaryError::Timeout) {
                        lock(&st.compactor.retry_at)
                            .insert((ck.clone(), model.clone()), Instant::now() + job);
                    }
                    st.log(&format!(
                        "⧉ compaction: summarize failed ({what}) in {elapsed:.1}s → fallback"
                    ));
                }
            }
            lock(&st.compactor.inflight).remove(&ck);
            let _ = tx.send(true);
        });
        rx
    }
}

/// `_summarize` (`compaction.py:401-513`): one summary request through the shared rotation.
async fn summarize(
    st: &Arc<AppState>,
    model: &str,
    prev: Option<&str>,
    new_msgs: &[Value],
    cfg: &Settings,
) -> Result<String, SummaryError> {
    let system = "You are a conversation history compressor. Produce a concise but dense \
        summary that preserves decisions, facts, file modifications and their paths, the \
        current state of the task, and important values/parameters. No preambles — return \
        only the summary.";
    let mut user = String::new();
    if let Some(p) = prev.filter(|p| !p.is_empty()) {
        user.push_str(&format!("Previous summary:\n{p}\n\n"));
    }
    user.push_str("New messages to integrate into the summary:\n");
    user.push_str(&render_for_summary(
        new_msgs,
        cfg.summary_msg_chars,
        cfg.summary_input_chars,
    ));
    let mut payload = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "max_completion_tokens": cfg.summary_max_tokens,
        "temperature": 0.2,
        "stream": false,
    });
    model_options::apply(&st.config_dir, &mut payload);
    let headers = HeaderMap::new();
    let res = forward(
        st,
        Request {
            method: reqwest::Method::POST,
            path: "chat/completions",
            payload: Some(payload),
            raw_body: None,
            headers: &headers,
            strict_model: true,
            alternatives: Vec::new(),
            provider_fallback: false,
            caller: Some("openvidia compaction".to_string()),
        },
    )
    .await;
    let f = match res {
        Ok(f) => f,
        Err(fail) => {
            return Err(match fail.status {
                404 => SummaryError::NotFound,
                503 if fail.retry_after == Some(crate::forward::QUEUE_RETRY_AFTER_S) => {
                    SummaryError::Timeout
                }
                s => SummaryError::Other(format!("summarize HTTP {s}")),
            });
        }
    };
    let bytes: Bytes = match f.opened.body {
        OpenedBody::Raw(r) => r.bytes().await.unwrap_or_default(),
        OpenedBody::Chat { first, .. } => first.unwrap_or_default(),
    };
    drop(f.claim);
    let v: Value = serde_json::from_slice(&bytes)
        .map_err(|_| SummaryError::Other("summarize: unreadable answer".into()))?;
    let text = v
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return Err(SummaryError::Other("summarize empty".into()));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: &str, text: &str) -> Value {
        json!({"role": role, "content": text})
    }

    // compaction.py:277-283 — head and tail survive, the middle is counted.
    #[test]
    fn clip_keeps_head_and_tail() {
        let t = "a".repeat(30) + &"b".repeat(30);
        let c = clip(&t, 30);
        assert!(c.starts_with(&"a".repeat(20)));
        assert!(c.ends_with(&"b".repeat(10)));
        assert!(c.contains("…[30 chars omitted]…"));
        assert_eq!(clip("short", 30), "short");
    }

    // compaction.py:286-306 — the total cap keeps the most recent material.
    #[test]
    fn render_for_summary_keeps_the_recent_messages() {
        let msgs: Vec<Value> = (0..10)
            .map(|i| msg("user", &format!("m{i}{}", "x".repeat(20))))
            .collect();
        let out = render_for_summary(&msgs, 100, 80);
        assert!(out.starts_with("[older messages elided]"));
        assert!(out.contains("m9"));
        assert!(!out.contains("m0"));
    }

    // compaction.py:262-274 — tool calls are named in the rendering.
    #[test]
    fn render_names_tool_calls() {
        let m = json!({"role": "assistant", "content": "", "tool_calls": [
            {"function": {"name": "read"}}, {"function": {"name": "write"}}]});
        assert_eq!(render(&m), "assistant:  [tool_calls: read, write]");
    }

    // compaction.py:312-327 — the key survives growth, differs across conversations.
    #[test]
    fn conv_key_is_stable_as_the_conversation_grows() {
        let sys = vec![msg("system", "rules")];
        let mut rest: Vec<Value> = (0..4).map(|i| msg("user", &format!("q{i}"))).collect();
        let k = conv_key(&sys, &rest);
        rest.push(msg("assistant", "later"));
        assert_eq!(conv_key(&sys, &rest), k);
        rest[1] = msg("user", "different");
        assert_ne!(conv_key(&sys, &rest), k);
    }

    // compaction.py:371-390 — a cached summary is valid only for the same prefix.
    #[test]
    fn rolling_cache_checks_the_prefix() {
        let c = Compactor::default();
        let hist: Vec<Value> = (0..5).map(|i| msg("user", &format!("q{i}"))).collect();
        c.cache_put("k", 3, "sum".into(), fingerprint(&hist[..3]));
        assert_eq!(c.cache_get("k", &hist), Some((3, "sum".into())));
        let mut other = hist.clone();
        other[1] = msg("user", "changed");
        assert_eq!(c.cache_get("k", &other), None);
        assert_eq!(c.cache_get("k", &hist[..2]), None);
    }

    // compaction.py:371-376 — FIFO eviction at the cap, never a full flush.
    #[test]
    fn rolling_cache_evicts_the_oldest() {
        let c = Compactor::default();
        for i in 0..=ROLLING_CAP {
            c.cache_put(&format!("k{i}"), 0, "s".into(), fingerprint(&[]));
        }
        let g = lock(&c.rolling);
        assert_eq!(g.map.len(), ROLLING_CAP);
        assert!(!g.map.contains_key("k0"));
        assert!(g.map.contains_key("k1"));
    }

    // compaction.py:142-160, 201-210 — override, then learned x 0.8, then default; the probe
    // artefact 325000 is never trusted.
    #[test]
    fn budget_resolution_and_learned_limits() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("model_limits.json"),
            r#"{"a/b": 100000, "c/d": 325000}"#,
        )
        .unwrap();
        let learned = load_learned(d.path());
        assert!(!learned.contains_key("c/d"));
        let mut cfg = Settings::from_value(&Value::Null);
        assert_eq!(resolve_budget(&cfg, &learned, "a/b"), 80_000);
        assert_eq!(resolve_budget(&cfg, &learned, "c/d"), 80_000);
        cfg.model_budgets.insert("a/b".into(), 5_000);
        assert_eq!(resolve_budget(&cfg, &learned, "a/b"), 5_000);
    }

    // compaction.py:162-181 — the window an upstream rejection states is kept on disk.
    #[test]
    fn a_stated_window_is_learned_once() {
        let d = tempfile::tempdir().unwrap();
        let body = "This model's maximum context length is 202752 tokens. However, ...";
        assert_eq!(note_context_limit(d.path(), "a/b", body), Some(202_752));
        assert_eq!(load_learned(d.path()).get("a/b"), Some(&202_752));
        assert_eq!(note_context_limit(d.path(), "a/b", "nothing stated"), None);
        assert_eq!(note_context_limit(d.path(), "", body), None);
    }

    // compaction.py:38-101 — defaults, and Python truthiness of `enabled`.
    #[test]
    fn settings_defaults_and_overrides() {
        let s = Settings::from_value(&Value::Null);
        assert!(s.enabled);
        assert_eq!(
            (s.budget_tokens, s.reserved_tokens, s.keep_recent),
            (80_000, 8000, 8)
        );
        let s = Settings::from_value(&json!({"enabled": false, "budget_tokens": 1000}));
        assert!(!s.enabled);
        assert_eq!(s.budget_tokens, 1000);
    }
}
