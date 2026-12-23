//! Request-time use of `instradamento.json`.
//!
//! `x-openvidia-route: <tipo>:<facile|medio|difficile>:<breve|lunga>` takes
//! precedence. Without that header, client aliases (`openvidia`, `claude-*` and
//! `gpt-*`) are classified locally from their text. An explicit provider/model
//! never goes through automatic classification. `x-openvidia-agent` filters entries.

use std::sync::PoisonError;

use axum::http::HeaderMap;

use crate::app::ROUTING_FILE;
use crate::forward::{AppState, Failure};
use crate::routing::{self, Rules, Selection, route_key};
use serde_json::{Value, json};

pub const ROUTE_HEADER: &str = "x-openvidia-route";
pub const AGENT_HEADER: &str = "x-openvidia-agent";
const TEXT_LIMIT: usize = 65_536;
const LONG_REQUEST: usize = 12_000;

fn contains_any(text: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| text.contains(needle))
}

fn append_text(value: &Value, text: &mut String) {
    if text.len() >= TEXT_LIMIT {
        return;
    }
    match value {
        Value::String(s) => {
            let remaining = TEXT_LIMIT.saturating_sub(text.len());
            for ch in s.chars().take(remaining) {
                text.push(ch);
            }
            text.push(' ');
        }
        Value::Array(items) => {
            for item in items {
                append_text(item, text);
            }
        }
        Value::Object(map) => {
            for value in map.values() {
                append_text(value, text);
            }
        }
        _ => {}
    }
}

fn request_text(body: &Value) -> String {
    let mut text = String::new();
    for field in ["messages", "input", "instructions", "system"] {
        if let Some(value) = body.get(field) {
            append_text(value, &mut text);
        }
    }
    text
}

/// Classify aliases without a model call or any network access. Unknown prose keeps
/// the active model; only the declared task families produce a route key.
pub fn automatic_key(body: &Value) -> Option<String> {
    let text = request_text(body).to_lowercase();
    if text.trim().is_empty() {
        return None;
    }
    let message_count = body
        .get("messages")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    // `max_tokens` is a client cap (Claude Code always sends a large one), not evidence
    // of a hard task: it never decides the difficulty here.
    let long = text.len() >= LONG_REQUEST || message_count > 12;
    let difficult = long
        || contains_any(
            &text,
            &[
                "analizza",
                "analisi approfondita",
                "architettura",
                "dimostra",
                "sicurezza",
                "progetta",
                "ottimizza",
                "matematica",
                "deep reasoning",
                "prove ",
                "complex",
                "security audit",
                "architecture",
            ],
        );
    let duration = if long { "lunga" } else { "breve" };
    let difficulty = if difficult { "difficile" } else { "medio" };

    let extraction = contains_any(
        &text,
        &[
            "estrai",
            "estrarre",
            "extract",
            "campi strutturati",
            "named entities",
            "in formato json",
            "solo json",
        ],
    );
    let classification = contains_any(
        &text,
        &[
            "classifica",
            "classificare",
            "classify",
            "categoria",
            "categorize",
            "etichetta",
            "sentiment",
        ],
    );
    let coding = body.get("tools").is_some()
        || contains_any(
            &text,
            &[
                "```",
                "codice",
                "code",
                "funzione",
                "function",
                "python",
                "rust",
                "typescript",
                "javascript",
                "debug",
                "traceback",
                "stack trace",
                "refactor",
                "compilatore",
                "compiler",
                "sql",
            ],
        );
    let quick = contains_any(
        &text,
        &[
            "rispondi solo",
            "solo una parola",
            "una parola",
            "sì o no",
            "si o no",
            "yes or no",
            "risposta breve",
            "traduci",
            "translate",
        ],
    );
    let kind = if extraction {
        "estrazione"
    } else if classification {
        "classificazione"
    } else if coding {
        "codice"
    } else if difficult {
        "ragionamento"
    } else if quick {
        "veloce"
    } else {
        return None;
    };
    let difficulty = if difficult {
        "difficile"
    } else if kind == "codice" {
        difficulty
    } else {
        "facile"
    };
    Some(route_key(kind, difficulty, duration))
}

fn automatic_alias(model: &str) -> bool {
    model.is_empty()
        || model == "openvidia"
        || model.starts_with("claude-")
        || model.starts_with("gpt-")
}

/// `Ok(Some(model))` when a route picks a model, `Ok(None)` to keep the request as is,
/// `Err` (503 with `Retry-After`) when the route has no usable model and no
/// equal-or-stronger one: never a weaker model in silence.
pub fn choose(
    st: &AppState,
    headers: &HeaderMap,
    body: Option<&Value>,
) -> Result<Option<String>, Failure> {
    let explicit = headers
        .get(ROUTE_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let requested = body
        .and_then(|body| body.get("model"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let automatic = if explicit.is_none() && automatic_alias(requested) {
        body.and_then(automatic_key)
    } else {
        None
    };
    let Some(key) = explicit.or(automatic) else {
        return Ok(None);
    };
    let agent = headers.get(AGENT_HEADER).and_then(|v| v.to_str().ok());
    let mut routing = st.routing.lock().unwrap_or_else(PoisonError::into_inner);
    // An edited table applies to the next request, like the presets and the model options. A
    // missing or half-written file leaves the last good one.
    if let Ok(text) = std::fs::read_to_string(st.config_dir.join(ROUTING_FILE)) {
        let table = routing::parse(&text);
        if !table.rotte.is_empty() {
            *routing = table;
        }
    }
    let rules = Rules {
        // Proof of capability is not stored yet: a model counts as usable while its circuit is
        // closed and it answered at least one of its recent requests.
        has_proof: &|m| !st.pool.is_model_circuit_open(m) && !st.traffic.is_silent(m),
        order: &|models| st.traffic.order(models),
        equal_or_stronger: &|_| None,
        retry_after_s: 15,
    };
    match routing.select(&key, agent, &rules) {
        Selection::Model(m) | Selection::Fallback(m) => Ok(Some(m)),
        Selection::NoRoute => Ok(None),
        Selection::Unavailable { retry_after_s } => Err(Failure {
            status: 503,
            body: json!({"error": format!("no model with a valid proof for route {key}; retry in {retry_after_s} seconds")}),
            retry_after: Some(retry_after_s),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_declared_task_families() {
        let classification = json!({"messages": [{"role": "user", "content": "Classifica il sentiment e rispondi solo con l'etichetta."}]});
        assert_eq!(
            automatic_key(&classification).as_deref(),
            Some("classificazione:facile:breve")
        );
        let extraction = json!({"input": "Estrai i campi in formato JSON."});
        assert_eq!(
            automatic_key(&extraction).as_deref(),
            Some("estrazione:facile:breve")
        );
        let code = json!({"input": "Scrivi una funzione Python."});
        assert_eq!(automatic_key(&code).as_deref(), Some("codice:medio:breve"));
        let hard = json!({"messages": [{"content": "Analizza e dimostra la sicurezza di questa architettura."}]});
        assert_eq!(
            automatic_key(&hard).as_deref(),
            Some("ragionamento:difficile:breve")
        );
        let quick = json!({"messages": [{"content": "Traduci questa frase."}]});
        assert_eq!(
            automatic_key(&quick).as_deref(),
            Some("veloce:facile:breve")
        );
        assert_eq!(
            automatic_key(&json!({"messages": [{"content": "Ciao"}]})),
            None
        );
    }

    #[test]
    fn explicit_models_are_not_automatic_aliases() {
        assert!(automatic_alias("openvidia"));
        assert!(automatic_alias("claude-sonnet-4-5"));
        assert!(automatic_alias("gpt-5"));
        assert!(!automatic_alias("vendor/model"));
    }
}
