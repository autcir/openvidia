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
use crate::routing::{self, route_key};
use serde_json::{Value, json};

pub const ROUTE_HEADER: &str = "x-openvidia-route";
pub const AGENT_HEADER: &str = "x-openvidia-agent";
const RETRY_AFTER_S: u64 = 15;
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

/// The model a route picked and the ones to try, in order, when it does not answer.
#[derive(Debug, PartialEq, Eq)]
pub struct Choice {
    pub model: String,
    pub then: Vec<String>,
}

/// `Ok(Some(choice))` when a route picks a model, `Ok(None)` to keep the request as is,
/// `Err` (503 with `Retry-After`) when the route has no usable model and no
/// equal-or-stronger one: never a weaker model in silence.
///
/// A hard route is followed by the models that did at least as well as its own on the hard tasks
/// of the bench. A resting model goes to the end of the list, so it is tried only as a last resort.
pub fn choose(
    st: &AppState,
    headers: &HeaderMap,
    body: Option<&Value>,
) -> Result<Option<Choice>, Failure> {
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
    let Some(listed) = routing.models(&key, agent) else {
        return Ok(None);
    };
    // Proof of capability is not stored yet: a model counts as usable while its circuit is
    // closed and it answered at least one of its recent requests.
    let usable = |m: &String| !st.pool.is_model_circuit_open(m) && !st.traffic.is_silent(m);
    let mut chain = st
        .traffic
        .order(listed.iter().filter(|m| usable(m)).cloned().collect());
    if key.split(':').nth(1) == Some("difficile") {
        let scores = crate::bench::hard_scores(&bench_file(st));
        let mut others = as_good_as(&listed, &scores);
        others.retain(usable);
        // All of them are good enough: the ones known to answer today come first.
        others.sort_by_key(|m| !st.pool.answered_recently(m));
        chain.extend(others);
    }
    let (ready, resting): (Vec<_>, Vec<_>) =
        chain.into_iter().partition(|m| !st.pool.is_resting(m));
    let mut chain = ready.into_iter().chain(resting);
    match chain.next() {
        Some(model) => Ok(Some(Choice {
            model,
            then: chain.collect(),
        })),
        None => Err(Failure {
            status: 503,
            body: json!({"error": format!("no model with a valid proof for route {key}; retry in {RETRY_AFTER_S} seconds")}),
            retry_after: Some(RETRY_AFTER_S),
        }),
    }
}

/// A bench next to the configuration wins over the one the Team job writes in the cache.
fn bench_file(st: &AppState) -> std::path::PathBuf {
    let own = st.config_dir.join("banco.json");
    if own.exists() {
        return own;
    }
    crate::bench::default_paths(&crate::setup::home()).0
}

/// Models outside `listed` whose hard score is not below the first scored model of the list.
/// Without a score to compare with, nothing is added: a guess is not a proof.
fn as_good_as(listed: &[String], scores: &[(String, f64)]) -> Vec<String> {
    let Some(floor) = listed
        .iter()
        .find_map(|m| scores.iter().find(|(s, _)| s == m).map(|(_, score)| *score))
    else {
        return Vec::new();
    };
    scores
        .iter()
        .filter(|(m, score)| *score >= floor && !listed.contains(m))
        .map(|(m, _)| m.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_model_as_good_on_hard_tasks_joins_a_hard_route() {
        let scores: Vec<(String, f64)> = [
            ("mini", 1.0),
            ("super", 0.77),
            ("first", 0.75),
            ("light", 0.4),
        ]
        .map(|(m, s)| (m.to_string(), s))
        .into();
        let listed = ["first".to_string(), "mini".to_string()];
        assert_eq!(as_good_as(&listed, &scores), ["super"]);
        assert!(as_good_as(&["unknown".to_string()], &scores).is_empty());
    }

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

    /// The first one used to go to the lightest model.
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
