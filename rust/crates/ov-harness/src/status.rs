//! Read-only state for the native harness: workers from `harness-state.json`,
//! outcomes, worktree cleanliness, messages and alert state.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::bacheca;
use crate::paths::run_git;
use crate::state::{self, HarnessState, Worker, WorkerStatus};

fn read_json(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

fn dirty_count(dir: &Path) -> usize {
    run_git(dir, &["status", "--porcelain"])
        .map(|text| text.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0)
}

fn copy_dir_for(worker: &Worker) -> Option<PathBuf> {
    let log = worker.log_path.as_ref()?;
    let path = PathBuf::from(log);
    let parent = path.parent()?;
    let copy = parent.join(&worker.role);
    if copy.exists() {
        return Some(copy);
    }
    // An applied copy is removed; report it as clean with no worktree.
    if parent.exists() {
        return Some(copy);
    }
    None
}

fn entry_for(state: &HarnessState, worker: &Worker, cache: &Path) -> Value {
    let outcome = read_json(&cache.join("esiti").join(format!("{}.json", worker.id)));
    let copy = copy_dir_for(worker);
    let mut worktrees = Vec::new();
    if let Some(copy) = &copy
        && copy.exists()
    {
        let dirty = dirty_count(copy);
        worktrees.push(json!({
            "percorso": copy.to_string_lossy(),
            "pulito": dirty == 0,
            "nonSalvati": dirty,
            "avanti": 0,
            "ramo": "",
            "pr": null,
        }));
    }
    let applied = outcome
        .get("applied")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let active = worker.status.is_active();
    let esito_present = outcome.get("applied").is_some();
    let prove: Vec<Value> = if applied {
        vec![json!("gate exit 0")]
    } else {
        Vec::new()
    };
    let stato = if active {
        "working"
    } else if matches!(worker.status, WorkerStatus::Blocked) {
        "blocked"
    } else {
        "idle"
    };
    let esito_stato = if applied {
        "DONE"
    } else if worker.status == WorkerStatus::Failed {
        "BLOCKED"
    } else {
        ""
    };
    json!({
        "nome": worker.role,
        "id": worker.id,
        "address": worker.id,
        "modello": worker.model,
        "stato": stato,
        "progetto": state.project(&worker.project).map(|p| p.name.clone()),
        "compito": worker.goal,
        "esitoPresente": esito_present,
        "proprietario": null,
        "worktree": worktrees,
        "pr": null,
        "prova": prove.last().and_then(Value::as_str),
        "ordineFile": null,
        "esito": {
            "stato": esito_stato,
            "prove": prove,
            "bloccato": worker.status == WorkerStatus::Blocked,
            "primoGate": outcome.get("correzioni").and_then(Value::as_u64) == Some(0) && applied,
            "difetti": if applied { json!([]) } else { json!(outcome.get("motivo").and_then(Value::as_str).unwrap_or("")) },
        },
        "esitoDettaglio": outcome,
        "log": worker.log_path,
        "pid": worker.pid,
        "status": worker.status.label(),
        "round": worker.round,
        "role": worker.role,
    })
}

/// Build the `--stato-json` object. It keeps the main TeamSwarm fields
/// (`operai`, `messaggi`, `threads`, `allerte`, `worktrees`, `compiti`) and
/// adds the native outcome details.
pub fn status_json(cache: &Path, state_dir: &Path) -> Value {
    let state = state::load_state(state_dir).unwrap_or_default();
    let operai: Vec<Value> = state
        .workers
        .iter()
        .map(|worker| entry_for(&state, worker, cache))
        .collect();
    let messages = bacheca::read_messages(cache);
    let threads = bacheca::threads(&messages);
    let allerte = read_json(&cache.join("allerte-stato.json"));
    let mut worktrees = Vec::new();
    for worker in &state.workers {
        if let Some(copy) = copy_dir_for(worker)
            && copy.exists()
        {
            let dirty = dirty_count(&copy);
            worktrees.push(json!({
                "percorso": copy.to_string_lossy(),
                "pulito": dirty == 0,
                "nonSalvati": dirty,
                "proprietario": worker.role,
            }));
        }
    }
    let compiti: Vec<Value> = state
        .workers
        .iter()
        .filter(|w| w.status.is_active())
        .map(|w| {
            json!({
                "id": w.id,
                "titolo": w.goal,
                "stato": "preso",
                "proprietario": w.role,
                "file": w.files,
            })
        })
        .collect();
    let ultimi_messaggi: Vec<Value> = messages
        .iter()
        .rev()
        .take(20)
        .rev()
        .map(|m| {
            json!({
                "id": m.id, "da": m.da, "a": m.a, "testo": m.testo,
                "inRispostaA": m.in_risposta_a, "ts": m.ts, "letto": m.letto,
                "tipo": bacheca::message_kind(m),
            })
        })
        .collect();
    json!({
        "barra": {
            "progetto": state.active_project().map(|p| p.name.clone()).unwrap_or_default(),
            "operai": operai.len(),
            "attivi": state.active_workers(),
            "round": state.active_project().map(|p| p.rounds.len()).unwrap_or(0),
        },
        "operai": operai,
        "compiti": compiti,
        "posta": { "perAgente": [], "totale": messages.len() },
        "registro": { "righe": [], "agenti": [], "tipi": [] },
        "worktrees": worktrees,
        "voti": crate::vote::votes_json(&operai, cache),
        "allerte": allerte,
        "messaggi": ultimi_messaggi,
        "threads": threads,
        "progetti": state.projects.len(),
        "rounds": state.active_project().map(|p| p.rounds.len()).unwrap_or(0),
        "bridge": state.bridge.as_ref().map(|b| json!({
            "url": b.url, "providers": b.providers.len(), "models": b.models.len()
        })),
    })
}

pub fn format_status(value: &Value) -> String {
    let mut lines = Vec::new();
    let barra = value.get("barra").cloned().unwrap_or(Value::Null);
    lines.push(format!(
        "progetto {} · operai {} · attivi {} · round {}",
        barra.get("progetto").and_then(Value::as_str).unwrap_or("-"),
        barra.get("operai").and_then(Value::as_u64).unwrap_or(0),
        barra.get("attivi").and_then(Value::as_u64).unwrap_or(0),
        barra.get("round").and_then(Value::as_u64).unwrap_or(0),
    ));
    let empty = Vec::new();
    let operai = value
        .get("operai")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    if operai.is_empty() {
        lines.push("nessun operaio".to_string());
        return lines.join("\n");
    }
    lines.push(String::new());
    lines.push(
        "OPERAIO                 STATO     MODELLO                           TESTO".to_string(),
    );
    for operaio in operai {
        let nome = operaio.get("nome").and_then(Value::as_str).unwrap_or("-");
        let stato = operaio.get("stato").and_then(Value::as_str).unwrap_or("-");
        let modello = operaio
            .get("modello")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let esito = operaio
            .pointer("/esito/stato")
            .and_then(Value::as_str)
            .unwrap_or("");
        let motivo = operaio
            .pointer("/esitoDettaglio/motivo")
            .and_then(Value::as_str)
            .unwrap_or("");
        lines.push(
            format!("{nome:<23} {stato:<9} {modello:<33} {esito} {motivo}")
                .trim_end()
                .to_string(),
        );
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_state_formats_cleanly() {
        let cache = tempfile::tempdir().unwrap();
        let state_dir = tempfile::tempdir().unwrap();
        let value = status_json(cache.path(), state_dir.path());
        assert_eq!(
            value.get("operai").and_then(Value::as_array).map(Vec::len),
            Some(0)
        );
        let text = format_status(&value);
        assert!(text.contains("nessun operaio"));
    }
}
