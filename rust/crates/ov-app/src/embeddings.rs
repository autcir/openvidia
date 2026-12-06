//! Port of `embedding_cache.py`: TTL cache keyed by `sha256(model 0x1f inputs)`.

use std::collections::HashMap;
use std::time::Duration;

use ov_protocol::messages::py_json_dumps;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::time::Instant;

const SEP: char = '\u{1f}';

/// `inputs` is a string or a list of strings; a list keeps its order and is
/// serialized like `json.dumps(inputs, ensure_ascii=True)`.
pub fn embedding_key(model: &str, inputs: &Value) -> String {
    let raw = match inputs {
        Value::String(s) => format!("{model}{SEP}{s}"),
        other => format!("{model}{SEP}{}", py_json_dumps(other)),
    };
    Sha256::digest(raw.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Debug)]
pub struct EmbeddingCache {
    max_entries: usize,
    ttl: Duration,
    entries: HashMap<String, (Instant, Vec<u8>)>,
    pub hits: u64,
    pub misses: u64,
}

impl EmbeddingCache {
    pub fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            max_entries,
            ttl,
            entries: HashMap::new(),
            hits: 0,
            misses: 0,
        }
    }

    pub fn get(&mut self, model: &str, inputs: &Value) -> Option<Vec<u8>> {
        let key = embedding_key(model, inputs);
        match self.entries.get(&key) {
            None => {
                self.misses += 1;
                None
            }
            Some((at, _)) if at.elapsed() > self.ttl => {
                self.entries.remove(&key);
                self.misses += 1;
                None
            }
            Some((_, body)) => {
                self.hits += 1;
                Some(body.clone())
            }
        }
    }

    pub fn set(&mut self, model: &str, inputs: &Value, body: Vec<u8>) {
        if self.entries.len() >= self.max_entries {
            let mut by_age: Vec<(String, Instant)> = self
                .entries
                .iter()
                .map(|(k, (t, _))| (k.clone(), *t))
                .collect();
            by_age.sort_by_key(|(_, t)| *t);
            for (k, _) in by_age.into_iter().take((self.max_entries / 10).max(1)) {
                self.entries.remove(&k);
            }
        }
        self.entries
            .insert(embedding_key(model, inputs), (Instant::now(), body));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.hits = 0;
        self.misses = 0;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn key_is_stable_hex_and_order_sensitive() {
        let a = embedding_key("m", &json!(["x", "y"]));
        assert_eq!(a.len(), 64);
        assert_eq!(a, embedding_key("m", &json!(["x", "y"])));
        assert_ne!(a, embedding_key("m", &json!(["y", "x"])));
        assert_ne!(
            embedding_key("m", &json!("x")),
            embedding_key("n", &json!("x"))
        );
        // A string input and a one-item list differ: the list is serialized as JSON.
        assert_ne!(
            embedding_key("m", &json!("x")),
            embedding_key("m", &json!(["x"]))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn hit_miss_and_ttl() {
        let mut c = EmbeddingCache::new(10, Duration::from_secs(300));
        let k = json!("hello");
        assert!(c.get("m", &k).is_none());
        c.set("m", &k, b"vec".to_vec());
        assert_eq!(c.get("m", &k), Some(b"vec".to_vec()));
        tokio::time::advance(Duration::from_secs(301)).await;
        assert!(c.get("m", &k).is_none());
        assert_eq!((c.hits, c.misses), (1, 2));
    }

    #[tokio::test(start_paused = true)]
    async fn prunes_the_oldest_tenth() {
        let mut c = EmbeddingCache::new(10, Duration::from_secs(300));
        for i in 0..10 {
            c.set("m", &json!(format!("k{i}")), vec![]);
            tokio::time::advance(Duration::from_millis(10)).await;
        }
        c.set("m", &json!("new"), vec![]);
        assert_eq!(c.len(), 10);
        assert!(c.get("m", &json!("k0")).is_none());
        assert!(c.get("m", &json!("k1")).is_some());
    }
}
