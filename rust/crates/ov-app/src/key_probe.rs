//! Asks the provider whether it accepts a key before the dashboard saves it.
//!
//! `GET /models` proves nothing on NVIDIA: it answers 200 to any key. A one-token chat does,
//! because a wrong key gets 401 or 403 at once. A slow provider never blocks a key.

use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

/// A refusal takes well under a second; the rest is for a model at work to say yes.
const DEADLINE: Duration = Duration::from_secs(6);
/// One refusal may be a model closed to this account; this many together are the key.
const REFUSALS: usize = 2;
/// Most free models are silent at any moment (25 Dec: five of six), so a few are not enough.
const MODELS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Accepted,
    Refused,
    /// The provider said nothing useful in time: the key is saved and the user is told.
    Unknown,
}

fn refused(status: StatusCode) -> bool {
    matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
}

/// `probe_models` is true for a provider that looks at the model before the key (NVIDIA): real ids are
/// needed there. Elsewhere an id that does not exist costs nothing and still shows a refused key.
pub async fn check(client: &Client, base: &str, key: &str, probe_models: bool) -> Verdict {
    tokio::time::timeout(DEADLINE, ask(client, base, key, probe_models))
        .await
        .unwrap_or(Verdict::Unknown)
}

async fn ask(client: &Client, base: &str, key: &str, probe_models: bool) -> Verdict {
    let base = base.trim_end_matches('/');
    let ids = if probe_models {
        let Ok(reply) = client
            .get(format!("{base}/models"))
            .bearer_auth(key)
            .send()
            .await
        else {
            return Verdict::Unknown;
        };
        if refused(reply.status()) {
            return Verdict::Refused;
        }
        let body: Value = match reply.bytes().await {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            Err(_) => return Verdict::Unknown,
        };
        body["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["id"].as_str())
            .filter(|id| crate::cloudcode_shim::is_chat_model(id))
            .take(MODELS)
            .map(str::to_string)
            .collect()
    } else {
        vec!["openvidia/key-check".to_string()]
    };
    let needed = REFUSALS.min(ids.len());
    let mut calls: FuturesUnordered<_> = ids
        .iter()
        .map(|id| {
            client
                .post(format!("{base}/chat/completions"))
                .bearer_auth(key)
                .header("content-type", "application/json")
                .body(
                    json!({
                        "model": id, "max_tokens": 1,
                        "messages": [{"role": "user", "content": "hi"}]
                    })
                    .to_string(),
                )
                .send()
        })
        .collect();
    let mut refusals = 0;
    while let Some(reply) = calls.next().await {
        let Ok(reply) = reply else { continue };
        let status = reply.status();
        if refused(status) {
            refusals += 1;
            if refusals >= needed {
                return Verdict::Refused;
            }
        } else if status.is_success() || status == StatusCode::TOO_MANY_REQUESTS {
            return Verdict::Accepted;
        }
    }
    Verdict::Unknown
}
