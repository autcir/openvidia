//! Native Rust port of `openvidia/embedding_cache.py`.
//!
//! The cache key is `sha256(model + "\x1f" + inputs)` exactly as Python computes it. A list of
//! inputs is serialised with Python's `json.dumps(..., ensure_ascii=True)`, because the digest
//! covers the exact bytes the caller asked for.

use std::collections::BTreeMap;
use std::time::Instant;

use sha2::{Digest, Sha256};

pub const CANONICAL_SEP: char = '\x1f';

/// The `inputs` argument of the Python cache: a single string or a list of strings.
#[derive(Clone, Debug, PartialEq)]
pub enum Inputs {
    Single(String),
    Many(Vec<String>),
}

impl Inputs {
    /// The text Python concatenates after the separator.
    pub fn canonical(&self) -> String {
        match self {
            Inputs::Single(s) => s.clone(),
            Inputs::Many(items) => python_json_list(items),
        }
    }
}

fn escape_into(out: &mut String, c: char) {
    match c {
        '"' => out.push_str("\\\""),
        '\\' => out.push_str("\\\\"),
        '\u{0008}' => out.push_str("\\b"),
        '\u{000c}' => out.push_str("\\f"),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
        c if (c as u32) < 0x7f => out.push(c),
        c => {
            let code = c as u32;
            if code <= 0xffff {
                out.push_str(&format!("\\u{code:04x}"));
            } else {
                let v = code - 0x10000;
                let hi = 0xd800 + (v >> 10);
                let lo = 0xdc00 + (v & 0x3ff);
                out.push_str(&format!("\\u{hi:04x}\\u{lo:04x}"));
            }
        }
    }
}

/// `json.dumps(items, ensure_ascii=True)` for a list of strings.
pub fn python_json_list(items: &[String]) -> String {
    let mut out = String::from("[");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push('"');
        for c in item.chars() {
            escape_into(&mut out, c);
        }
        out.push('"');
    }
    out.push(']');
    out
}

/// `EmbeddingCache._key`: the hex SHA-256 of the canonical (model, inputs) tuple.
pub fn embedding_key(model: &str, inputs: &Inputs) -> String {
    let raw = format!("{model}{CANONICAL_SEP}{}", inputs.canonical());
    let digest = Sha256::digest(raw.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// Port of `proxy_state`'s sibling `embedding_cache.EmbeddingCache`.
pub struct EmbeddingCache {
    pub max_entries: usize,
    pub ttl_s: f64,
    entries: BTreeMap<String, (f64, Vec<u8>)>,
    monotonic_start: Instant,
    pub hits: i64,
    pub misses: i64,
}

impl Default for EmbeddingCache {
    fn default() -> Self {
        Self::new(1000, 300.0)
    }
}

impl EmbeddingCache {
    pub fn new(max_entries: usize, ttl_s: f64) -> Self {
        Self {
            max_entries,
            ttl_s,
            entries: BTreeMap::new(),
            monotonic_start: Instant::now(),
            hits: 0,
            misses: 0,
        }
    }

    /// Monotonic seconds, like `time.monotonic()`.
    pub fn now(&self) -> f64 {
        self.monotonic_start.elapsed().as_secs_f64()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get_at(&mut self, model: &str, inputs: &Inputs, now: f64) -> Option<Vec<u8>> {
        let key = embedding_key(model, inputs);
        let entry = match self.entries.get(&key) {
            Some(e) => e.clone(),
            None => {
                self.misses += 1;
                return None;
            }
        };
        let (inserted_at, body) = entry;
        if now - inserted_at > self.ttl_s {
            self.entries.remove(&key);
            self.misses += 1;
            return None;
        }
        self.hits += 1;
        Some(body)
    }

    pub fn get(&mut self, model: &str, inputs: &Inputs) -> Option<Vec<u8>> {
        self.get_at(model, inputs, self.now())
    }

    /// Lazy pruning: once the threshold is exceeded the oldest 10% is dropped.
    pub fn set_at(&mut self, model: &str, inputs: &Inputs, body: Vec<u8>, now: f64) {
        if self.entries.len() >= self.max_entries {
            let mut by_age: Vec<(String, f64)> = self
                .entries
                .iter()
                .map(|(k, (t, _))| (k.clone(), *t))
                .collect();
            by_age.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            let drop_count = (self.max_entries / 10).max(1);
            for (old_key, _) in by_age.into_iter().take(drop_count) {
                self.entries.remove(&old_key);
            }
        }
        self.entries
            .insert(embedding_key(model, inputs), (now, body));
    }

    pub fn set(&mut self, model: &str, inputs: &Inputs, body: Vec<u8>) {
        let now = self.now();
        self.set_at(model, inputs, body, now);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.hits = 0;
        self.misses = 0;
    }

    pub fn as_dict(&self) -> serde_json::Value {
        serde_json::json!({
            "entries": self.entries.len(),
            "hits": self.hits,
            "misses": self.misses,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_and_list_keys_are_stable() {
        let a = embedding_key("m", &Inputs::Single("hello".into()));
        let b = embedding_key("m", &Inputs::Single("hello".into()));
        assert_eq!(a, b);
        assert_eq!(a.len(), 64);
        assert_ne!(a, embedding_key("m2", &Inputs::Single("hello".into())));
    }

    #[test]
    fn list_serialisation_matches_python_json() {
        let items = vec!["a".to_string(), "b c".to_string()];
        assert_eq!(python_json_list(&items), r#"["a", "b c"]"#);
        let unicode = vec!["é".to_string(), "👍".to_string()];
        assert_eq!(python_json_list(&unicode), r#"["\u00e9", "\ud83d\udc4d"]"#);
    }

    #[test]
    fn hit_and_miss_counts() {
        let mut c = EmbeddingCache::new(2, 10.0);
        let inputs = Inputs::Single("x".into());
        assert_eq!(c.get_at("m", &inputs, 0.0), None);
        c.set_at("m", &inputs, b"body".to_vec(), 1.0);
        assert_eq!(c.get_at("m", &inputs, 2.0), Some(b"body".to_vec()));
        assert_eq!(c.get_at("m", &inputs, 12.0), None);
        assert_eq!(c.hits, 1);
        assert_eq!(c.misses, 2);
    }
}
