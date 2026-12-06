//! Native Rust port of `openvidia/redis_sync.py`.
//!
//! The cross-node bus is optional: the pure part (channel name, own-node filtering, the
//! non-blocking queue and payload parsing) lives here and is always compiled. The async Redis
//! client is kept behind the `redis` feature; with the feature off, the proxy runs single-node.

#![forbid(unsafe_code)]

use std::collections::VecDeque;

use serde_json::Value;

pub const CHANNEL: &str = "openvidia:events";

/// A short, process-local node id. The Python original uses `uuid.uuid4().hex[:8]`; the port
/// does not pull a UUID dependency for an identifier that only has to be unique per process.
pub fn new_node_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    let mixed = nanos.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(17)
        ^ pid.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    format!("{:08x}", (mixed & 0xFFFF_FFFF) as u32)
}

/// Port of `redis_sync.RedisSync`, without the network loop.
pub struct RedisSync {
    pub url: String,
    pub node_id: String,
    /// True when a client is configured. The Python original sets it from `aioredis is not None`.
    pub enabled: bool,
    queue: VecDeque<Value>,
}

impl RedisSync {
    pub fn new(url: String, enabled: bool) -> Self {
        Self {
            url,
            node_id: new_node_id(),
            enabled,
            queue: VecDeque::new(),
        }
    }

    pub fn with_node_id(mut self, node_id: String) -> Self {
        self.node_id = node_id;
        self
    }

    /// Port of `broadcast`: fire-and-forget publish through the non-blocking queue.
    pub fn broadcast(&mut self, payload: Value) {
        if !self.enabled {
            return;
        }
        self.queue.push_back(payload);
    }

    /// Number of payloads waiting to be published.
    pub fn pending(&self) -> usize {
        self.queue.len()
    }

    /// Take the next payload to publish.
    pub fn pop_payload(&mut self) -> Option<Value> {
        self.queue.pop_front()
    }

    /// Port of the own-message guard in `_listen_loop`: a node never re-applies its own event.
    pub fn should_apply(&self, event: &Value) -> bool {
        event.get("node_id").and_then(Value::as_str) != Some(self.node_id.as_str())
    }

    /// Port of the message handling in `_listen_loop`: skip non-`message` frames, tolerate a
    /// malformed payload, then apply the own-node guard.
    pub fn decode_message(&self, frame: &Value) -> Option<Value> {
        if frame.get("type").and_then(Value::as_str) != Some("message") {
            return None;
        }
        let data = frame.get("data")?;
        let event: Value = match data {
            Value::String(text) => serde_json::from_str(text).ok()?,
            other => other.clone(),
        };
        if self.should_apply(&event) {
            Some(event)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn broadcast_is_queued_only_when_enabled() {
        let mut off = RedisSync::new("redis://x".into(), false);
        off.broadcast(json!({"kind": "cooldown"}));
        assert_eq!(off.pending(), 0);

        let mut on = RedisSync::new("redis://x".into(), true);
        on.broadcast(json!({"kind": "cooldown"}));
        assert_eq!(on.pending(), 1);
        assert_eq!(on.pop_payload().unwrap()["kind"], "cooldown");
    }

    #[test]
    fn own_events_are_ignored() {
        let sync = RedisSync::new("redis://x".into(), true).with_node_id("abcd1234".into());
        let own = json!({"node_id": "abcd1234", "kind": "cooldown"});
        let remote = json!({"node_id": "ffff0000", "kind": "cooldown"});
        assert!(!sync.should_apply(&own));
        assert!(sync.should_apply(&remote));
    }

    #[test]
    fn decode_skips_non_message_frames_and_malformed_payloads() {
        let sync = RedisSync::new("redis://x".into(), true).with_node_id("n1".into());
        assert!(sync.decode_message(&json!({"type": "subscribe"})).is_none());
        assert!(
            sync.decode_message(&json!({"type": "message", "data": "not json"}))
                .is_none()
        );
        let event = sync
            .decode_message(
                &json!({"type": "message", "data": "{\"node_id\":\"n2\",\"kind\":\"x\"}"}),
            )
            .unwrap();
        assert_eq!(event["kind"], "x");
        assert!(
            sync.decode_message(&json!({"type": "message", "data": "{\"node_id\":\"n1\"}"}))
                .is_none()
        );
    }
}
