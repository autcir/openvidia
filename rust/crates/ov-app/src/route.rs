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
/// A question this long states a case, not a one-line errand.
const WORDY_REQUEST: usize = 800;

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

/// English, then Italian, then Spanish. Words the languages share appear once.
#[rustfmt::skip]
const WEAK_ASKS: &[&str] = &[
    " explain ", " why ", " step by step ", " cause ", " causes ", " trade offs ", " tradeoffs ",
    " compare ", " diagnose ", " deadlock ", " race condition ", " concurrency ", " under load ",
    " edge cases ", " design ", " derive ",
    " spiega ", " spiegami ", " perché ", " passo passo ", " passo per passo ", " causa ",
    " confronta ", " valuta ", " diagnostica ", " concorrenza ", " sotto carico ", " casi limite ",
    " ragiona ", " ricava ",
    " explica ", " por qué ", " paso a paso ", " causas ", " compara ", " evalúa ",
    " concurrencia ", " bajo carga ", " casos límite ", " razona ",
];

/// Lowercase words separated by single spaces, with one at each end, so that `" why "` matches the
/// word and not a piece of another one ("causa" is not "causale").
fn spaced_words(text: &str) -> String {
    let mut out = String::from(" ");
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        out.push_str(word);
        out.push(' ');
    }
    out
}

/// Signs of source code that prose does not carry.
fn holds_code(text: &str) -> bool {
    text.contains("```")
        || ["::", "=>", "->", "();", ".await", "&&", "||", "!=", "=="]
            .iter()
            .filter(|sign| text.contains(**sign))
            .count()
            >= 2
}

/// How hard a request reads, from several weak signs: two are needed, so one polite "explain" or
/// one long paragraph alone does not move a small job to a slow model.
fn weak_signs(text: &str) -> usize {
    let words = spaced_words(text);
    let asks = WEAK_ASKS.iter().filter(|ask| words.contains(**ask)).count();
    asks.min(2) + usize::from(text.len() >= WORDY_REQUEST) + usize::from(holds_code(text))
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
    let difficult =
        long || contains_any(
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
                "analyze",
                "analyse",
                "analiza",
                "arquitectura",
                "demuestra",
                "seguridad",
                "matemática",
                "mathematic",
                "optimiza",
            ],
        ) || weak_signs(&text) >= 2;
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
            "extrae",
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
            "clasifica",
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
                "código",
                "función",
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
            "traduce",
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

    /// The question that went to the lightest model on 23 December, word for word.
    #[test]
    fn a_hard_question_is_hard_in_the_three_languages() {
        for question in [
            "A Rust service keeps a tokio::sync::Mutex guard across an .await on a database call, inside a select! with a 5 s timeout branch. Under load some requests hang for minutes although the timeout exists. Explain step by step the two most likely causes, how to tell them apart with one measurement, and write the corrected function.",
            "Un servizio Rust tiene il lock durante una chiamata al database. Spiega passo passo perché alcune richieste restano ferme e scrivi la funzione corretta.",
            "Un servicio Rust mantiene el lock durante una llamada. Explica paso a paso por qué se bloquea y escribe la función corregida.",
        ] {
            assert_eq!(
                automatic_key(&json!({"messages": [{"role": "user", "content": question}]}))
                    .as_deref(),
                Some("codice:difficile:breve"),
                "{question}"
            );
        }
    }

    #[test]
    fn length_and_code_count_without_any_keyword() {
        let code = "```rust\nlet a = b;\n```\n";
        let short = json!({"input": format!("{code}Rename the variable.")});
        assert_eq!(automatic_key(&short).as_deref(), Some("codice:medio:breve"));
        let case = "The worker reads a row and writes it back. ".repeat(20);
        let long = json!({"input": format!("{code}{case}")});
        assert_eq!(
            automatic_key(&long).as_deref(),
            Some("codice:difficile:breve")
        );
    }

    /// One weak sign is not enough: small jobs stay on the fast models.
    #[test]
    fn small_jobs_stay_small() {
        for (question, key) in [
            ("Explain this Python function.", "codice:medio:breve"),
            ("Traduci: perché no?", "veloce:facile:breve"),
            (
                "Estrai la causale del bonifico, solo JSON.",
                "estrazione:facile:breve",
            ),
        ] {
            assert_eq!(
                automatic_key(&json!({"input": question})).as_deref(),
                Some(key),
                "{question}"
            );
        }
    }

    #[test]
    fn explicit_models_are_not_automatic_aliases() {
        assert!(automatic_alias("openvidia"));
        assert!(automatic_alias("claude-sonnet-4-5"));
        assert!(automatic_alias("gpt-5"));
        assert!(!automatic_alias("vendor/model"));
    }
}
