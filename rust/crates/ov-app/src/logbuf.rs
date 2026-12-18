//! Bounded log ring with monotonic ids and credential redaction, for the dashboard.
//! Same event shape as `ProxyState.log_cb`: `{id, msg, timestamp}`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CAPACITY: usize = 500;

/// `OPENVIDIA_LOG_FORMAT=json` selects one JSON object per line on stderr.
/// The dashboard ring keeps the same shape either way.
pub fn json_format(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.eq_ignore_ascii_case("json"))
}

/// One stderr line, redacted first. JSON carries the same fields as the ring
/// event so a log collector does not need a second parser.
pub fn stderr_line(msg: &str, timestamp: f64, json: bool) -> String {
    let clean = redact(msg);
    if !json {
        return clean;
    }
    serde_json::json!({"ts": timestamp, "msg": clean}).to_string()
}

/// Put one line in the dashboard ring and, when the server owns the terminal,
/// on stderr as well. Every event of the proxy goes through here: before
/// 14 December 2026 `AppState::log` only filled the ring, so fallback and
/// circuit lines never reached the journal.
pub fn emit(logs: &LogBuffer, line: &str, echo_stderr: bool, json: bool) {
    logs.push(line);
    if echo_stderr {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        eprintln!("{}", stderr_line(line, timestamp, json));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogEvent {
    pub id: u64,
    pub msg: String,
    pub timestamp: f64,
}

#[derive(Debug, Default)]
pub struct LogBuffer {
    events: Mutex<VecDeque<LogEvent>>,
    seq: AtomicU64,
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Replace `nvapi-…`/`sk-…` keys, `Bearer …` values and `token=` query values.
pub fn redact(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let starts = |i: usize, p: &str| {
        p.chars()
            .enumerate()
            .all(|(k, c)| chars.get(i + k) == Some(&c))
    };
    let word_start =
        |i: usize| i == 0 || !chars[i - 1].is_ascii_alphanumeric() && chars[i - 1] != '_';
    while i < chars.len() {
        let key_prefix = if word_start(i) {
            ["nvapi-", "sk-"].into_iter().find(|p| starts(i, p))
        } else {
            None
        };
        if let Some(p) = key_prefix {
            let mut j = i + p.len();
            while j < chars.len() && is_token_char(chars[j]) {
                j += 1;
            }
            if j > i + p.len() {
                out.push_str("[REDACTED]");
                i = j;
                continue;
            }
        }
        let lower = |k: usize| chars.get(k).map(|c| c.to_ascii_lowercase());
        if word_start(i)
            && "bearer"
                .chars()
                .enumerate()
                .all(|(k, c)| lower(i + k) == Some(c))
            && chars.get(i + 6).is_some_and(|c| c.is_whitespace())
        {
            let mut j = i + 6;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            let k = j;
            while j < chars.len()
                && !chars[j].is_whitespace()
                && chars[j] != '"'
                && chars[j] != '\''
            {
                j += 1;
            }
            if j > k {
                out.push_str("Bearer [REDACTED]");
                i = j;
                continue;
            }
        }
        if (chars[i] == '?' || chars[i] == '&') && starts(i + 1, "token=") {
            out.push(chars[i]);
            out.push_str("token=[REDACTED]");
            let mut j = i + 7;
            while j < chars.len() && !chars[j].is_whitespace() && chars[j] != '&' {
                j += 1;
            }
            i = j;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

impl LogBuffer {
    pub fn push(&self, line: &str) {
        let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let mut ev = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        if ev.len() >= CAPACITY {
            ev.pop_front();
        }
        ev.push_back(LogEvent {
            id,
            msg: redact(line),
            timestamp,
        });
    }

    pub fn snapshot(&self) -> Vec<LogEvent> {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    pub fn since(&self, last_id: u64) -> Vec<LogEvent> {
        self.snapshot()
            .into_iter()
            .filter(|e| e.id > last_id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_keys_bearer_and_token_query() {
        assert_eq!(redact("key nvapi-abc_DEF-1 used"), "key [REDACTED] used");
        assert_eq!(redact("sk-12345"), "[REDACTED]");
        assert_eq!(
            redact("send Bearer xyz.123 now"),
            "send Bearer [REDACTED] now"
        );
        assert_eq!(redact("BEARER abc"), "Bearer [REDACTED]");
        assert_eq!(
            redact("GET /x?token=s3cr3t&a=1"),
            "GET /x?token=[REDACTED]&a=1"
        );
        assert_eq!(redact("task-nvapi plain sk-"), "task-nvapi plain sk-");
    }

    #[test]
    fn json_lines_are_redacted_and_default_is_text() {
        assert!(json_format(Some("JSON")));
        assert!(!json_format(Some("text")));
        assert!(!json_format(None));
        let line = stderr_line("key nvapi-secret-1 failed", 12.5, true);
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["ts"], 12.5);
        assert_eq!(v["msg"], "key [REDACTED] failed");
        assert!(!line.contains("nvapi-secret-1"));
        assert_eq!(stderr_line("plain", 1.0, false), "plain");
    }

    #[test]
    fn ring_is_bounded_with_increasing_ids() {
        let b = LogBuffer::default();
        for i in 0..(CAPACITY + 5) {
            b.push(&format!("m{i}"));
        }
        let s = b.snapshot();
        assert_eq!(s.len(), CAPACITY);
        assert_eq!(s[0].id, 6);
        assert_eq!(b.since(CAPACITY as u64).len(), 5);
    }
}
