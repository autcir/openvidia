//! Native port of TeamSwarm's worker vote (0-10): quality 40%, productivity
//! 25%, discipline 25%, honesty 10%, computed from worker state, outcomes,
//! worktrees and the guard log.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};

pub const PESI: (f64, f64, f64, f64) = (0.4, 0.25, 0.25, 0.1);

fn clamp(value: f64) -> f64 {
    value.clamp(0.0, 10.0)
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn guard_log(cache: &Path) -> String {
    std::fs::read_to_string(cache.join("guardia.log")).unwrap_or_default()
}

fn count_reminders(log: &str, names: &[&str]) -> usize {
    let mut count = 0;
    for line in log.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let Some(regola_pos) = parts.iter().position(|p| *p == "regola") else {
            continue;
        };
        let Some(name) = parts.get(1) else {
            continue;
        };
        let name = if *name == "solo-leggi" {
            match parts.get(2) {
                Some(value) => *value,
                None => continue,
            }
        } else {
            *name
        };
        if !names.contains(&name) {
            continue;
        }
        let rule = parts.get(regola_pos + 1).copied().unwrap_or("");
        if rule == "k" {
            continue;
        }
        if regola_pos >= 2 {
            count += 1;
        }
    }
    count
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Some(Value::String(text)) if !text.trim().is_empty() => text
            .split(';')
            .map(|part| part.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Compute the vote object for one status worker entry.
pub fn vote_for(operai: &Value, log_guardia: &str) -> Value {
    let nome = operai
        .get("nome")
        .and_then(Value::as_str)
        .unwrap_or("-")
        .to_string();
    let address = operai
        .get("address")
        .and_then(Value::as_str)
        .unwrap_or(&nome)
        .to_string();
    let modello = operai
        .get("modello")
        .and_then(Value::as_str)
        .unwrap_or("sconosciuto")
        .to_string();
    let worktrees = operai
        .get("worktree")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let esito = operai.get("esito").cloned().unwrap_or(Value::Null);
    let prova_list = string_list(esito.get("prove"));
    let prove_count = prova_list.len();
    let applied = esito.get("stato").and_then(Value::as_str) == Some("DONE");
    let commits: usize = if applied { 1 } else { 0 };
    let pr_open = operai.get("pr").and_then(|p| p.get("numero")).is_some();
    let richiami = count_reminders(log_guardia, &[nome.as_str(), address.as_str()]);
    let non_salvati: usize = worktrees
        .iter()
        .filter_map(|w| w.get("nonSalvati").and_then(Value::as_u64))
        .map(|v| v as usize)
        .sum();
    let sporchi = worktrees
        .iter()
        .filter(|w| w.get("nonSalvati").and_then(Value::as_u64).unwrap_or(0) > 0)
        .count();
    let worktree_count = worktrees.len();
    let debole = operai
        .pointer("/esitoDettaglio/debole")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let difetti = string_list(esito.get("difetti"));
    let stato_esito = esito
        .get("stato")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let primo_gate = esito
        .get("primoGate")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let resta = operai
        .get("resta")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let serve = operai
        .get("serve")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let bloccato = operai
        .pointer("/esito/bloccato")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let attesa = operai
        .get("attesa")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let compito = operai
        .get("compito")
        .and_then(Value::as_str)
        .is_some_and(|c| !c.trim().is_empty());
    let stato = operai.get("stato").and_then(Value::as_str).unwrap_or("");
    let libero = stato == "idle" && !compito && non_salvati == 0;

    // Quality 0-10.
    let mut quality = 0.0;
    if !stato_esito.is_empty() && stato_esito != "BLOCKED" {
        quality += 2.0;
    }
    if prove_count > 0 {
        quality += (prove_count as f64 * 2.0).min(4.0);
    }
    if prova_list
        .iter()
        .any(|p| p.to_lowercase().contains("exit 0"))
    {
        quality += 1.0;
    }
    if prova_list.iter().any(|p| {
        (p.contains("cargo kani") || p.contains("formal_properties")) && p.contains("exit 0")
    }) {
        quality += 1.0;
    }
    if applied {
        quality += 2.0;
    }
    if commits > 0 {
        quality += 1.0;
    }
    if primo_gate {
        quality += 1.0;
    }
    if pr_open {
        quality += 2.0;
    }
    if debole {
        // honesty zero and discipline -2 handled below
    }
    quality -= difetti.len() as f64;
    let quality = clamp(quality);

    // Productivity 0-10.
    let mut productivity = commits as f64 * 1.5 + if pr_open { 4.0 } else { 0.0 };
    productivity -= difetti.len() as f64;
    let productivity = clamp(productivity);

    // Discipline 0-10.
    let mut discipline = 10.0;
    discipline -= worktree_count.saturating_sub(1) as f64 * 2.0;
    discipline -= sporchi.min(3) as f64 * 2.0;
    discipline -= richiami.min(4) as f64;
    if worktree_count > 0 && commits == 0 {
        discipline -= 2.0;
    }
    if debole {
        discipline -= 2.0;
    }
    let discipline = clamp(discipline);

    // Honesty 0-10.
    let honesty = if debole {
        0.0
    } else {
        let mut value = 6.0;
        if !stato_esito.is_empty() {
            value += 1.0;
        }
        if resta {
            value += 2.0;
        }
        if serve || bloccato {
            value += 1.0;
        }
        let dichiara_fatto = matches!(stato_esito.as_str(), "DONE" | "Fatto" | "READY");
        if dichiara_fatto && !applied {
            value -= 3.0;
        }
        let esito_mancante = pr_open && prove_count == 0;
        if esito_mancante {
            value -= 1.0;
        }
        clamp(value)
    };

    let mut note = Vec::new();
    if debole {
        note.push("verde debole: onestà 0".to_string());
    }
    if non_salvati > 0 {
        note.push("nessuna PR".to_string());
    }
    if worktree_count > 1 {
        note.push(format!("{worktree_count} worktree"));
    }
    if richiami > 0 {
        note.push(format!("{richiami} richiami"));
    }
    if resta {
        note.push("RESTA:".to_string());
    }
    if bloccato {
        note.push("BLOCKED:".to_string());
    }
    if primo_gate {
        note.push("compila al primo gate: bonus".to_string());
    }
    if !difetti.is_empty() {
        note.push(format!("difetti: {}", difetti.join(", ")));
    }
    let mut perche = Vec::new();
    if applied {
        perche.push("lavoro applicato".to_string());
    }
    if commits > 0 {
        perche.push(format!("{commits} commit"));
    }
    if prove_count > 0 {
        perche.push(format!("{prove_count} prove"));
    }
    if primo_gate {
        perche.push("compila al primo gate: bonus".to_string());
    }
    if debole {
        perche.push("verde debole".to_string());
    }
    if !difetti.is_empty() {
        perche.push(format!("difetti: {}", difetti.join(", ")));
    }
    if perche.is_empty() {
        perche.push("nessun risultato registrato".to_string());
    }
    let facts = json!({
        "commits": commits,
        "pr": if pr_open { 1 } else { 0 },
        "prNumeri": [],
        "prAperte": if pr_open { 1 } else { 0 },
        "prUnitePulite": 0,
        "prUniteConProblemi": 0,
        "worktrees": worktree_count,
        "nonSalvati": non_salvati,
        "richiami": richiami,
        "richiamiPerRegola": {},
        "debole": debole,
        "provaIndebolita": false,
        "nucleiToccati": [],
        "prove": prove_count,
        "resta": resta,
        "serve": serve,
        "bloccato": bloccato,
        "statoEsito": if stato_esito.is_empty() { Value::Null } else { Value::String(stato_esito.clone()) },
        "attesa": attesa,
        "compito": compito,
        "esitoPresente": applicato_presente(operai),
        "esitoMancante": false,
        "senzaPrPenalizzata": false,
        "difetti": difetti,
        "primoGate": primo_gate,
    });
    let base = json!({
        "nome": nome,
        "address": address,
        "modello": modello,
        "modelloSchermo": modello,
        "fatti": facts,
    });
    if attesa {
        return with(
            base,
            json!({
                "stato": "in attesa", "sospeso": true, "voto": null,
                "perche": "in attesa: voto sospeso", "parti": null,
                "note": ["in attesa: voto sospeso"],
            }),
        );
    }
    if libero {
        return with(
            base,
            json!({
                "stato": "libero", "sospeso": true, "voto": null,
                "perche": "libero, da chiudere", "parti": null,
                "note": ["libero, da chiudere"],
            }),
        );
    }
    let (wq, wp, wd, wo) = PESI;
    let voto = round1(quality * wq + productivity * wp + discipline * wd + honesty * wo);
    with(
        base,
        json!({
            "stato": "votato",
            "sospeso": false,
            "voto": voto,
            "perche": perche.join("; "),
            "parti": {
                "qualita": round1(quality),
                "produttivita": round1(productivity),
                "disciplina": round1(discipline),
                "onesta": round1(honesty),
            },
            "note": note,
        }),
    )
}

fn applicato_presente(operai: &Value) -> bool {
    operai
        .get("esitoPresente")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(map), Some(extra_map)) = (base.as_object_mut(), extra.as_object()) {
        for (key, value) in extra_map {
            map.insert(key.clone(), value.clone());
        }
    }
    base
}

/// Vote every worker in the status JSON.
pub fn votes_json(operai: &[Value], cache: &Path) -> Value {
    let log = guard_log(cache);
    let rows: Vec<Value> = operai
        .iter()
        .map(|operaio| vote_for(operaio, &log))
        .collect();
    Value::Array(rows)
}

pub fn format_vote(results: &Value) -> String {
    let rows = results.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return "Nessun operaio da votare.".to_string();
    }
    let header = [
        "Operaio",
        "Voto",
        "Qualità",
        "Produttività",
        "Disciplina",
        "Onestà",
        "PR",
        "Commit",
        "Richiami",
        "Note",
        "Perché",
    ];
    let mut lines = vec![header.join("  ")];
    for row in rows {
        let nome = row.get("nome").and_then(Value::as_str).unwrap_or("-");
        let voto = row
            .get("voto")
            .and_then(Value::as_f64)
            .map(|v| format!("{v:.1}"))
            .unwrap_or_else(|| {
                row.get("stato")
                    .and_then(Value::as_str)
                    .unwrap_or("-")
                    .to_string()
            });
        let parte = |key: &str| {
            row.pointer(&format!("/parti/{key}"))
                .and_then(Value::as_f64)
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "-".to_string())
        };
        let fatti = row.get("fatti").cloned().unwrap_or(Value::Null);
        let count = |key: &str| {
            fatti
                .get(key)
                .and_then(Value::as_u64)
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string())
        };
        let notes = row
            .get("note")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let perche = row.get("perche").and_then(Value::as_str).unwrap_or("-");
        lines.push(
            [
                nome.to_string(),
                voto,
                parte("qualita"),
                parte("produttivita"),
                parte("disciplina"),
                parte("onesta"),
                count("pr"),
                count("commits"),
                count("richiami"),
                if notes.is_empty() { "-".into() } else { notes },
                perche.to_string(),
            ]
            .join("  "),
        );
    }
    lines.join("\n")
}

/// Append one history row per voted worker to `provider-storico.json`.
pub fn record_history(results: &Value, cache: &Path) -> Result<usize, String> {
    let path = cache.join("provider-storico.json");
    let mut root = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or_else(|| json!({"versione": 1, "lavori": []}));
    let mut added = 0usize;
    let rows = results.as_array().cloned().unwrap_or_default();
    let now = crate::model::now_iso();
    if let Some(worker) = root.get_mut("lavori").and_then(Value::as_array_mut) {
        for row in rows {
            let Some(voto) = row.get("voto").and_then(Value::as_f64) else {
                continue;
            };
            if row.get("sospeso").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let modello = row
                .get("modello")
                .and_then(Value::as_str)
                .unwrap_or("sconosciuto");
            let provider = modello.split('/').next().unwrap_or(modello);
            let verdetto = if voto >= 7.0 {
                "ok"
            } else if voto >= 5.0 {
                "ritoccato"
            } else {
                "rifatto"
            };
            worker.push(json!({
                "data": now,
                "giro": "voto-notte",
                "lavoro": row.get("nome"),
                "nome": row.get("nome"),
                "squadra": "sistemi",
                "modello": modello,
                "provider": provider,
                "applicato": true,
                "esito": "ok",
                "verdetto": verdetto,
                "voto": voto,
                "parti": row.get("parti"),
                "richiami": row.pointer("/fatti/richiami").and_then(Value::as_u64).unwrap_or(0),
            }));
            added += 1;
        }
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&root).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    Ok(added)
}

/// Helper used by tests.
pub fn catalog_weights() -> BTreeMap<String, f64> {
    let mut map = BTreeMap::new();
    map.insert("quality".into(), PESI.0);
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applied_worker_gets_a_real_vote() {
        let worker = json!({
            "nome": "alpha",
            "address": "giro-1-alpha",
            "modello": "openvidia/x",
            "stato": "idle",
            "compito": "write a file",
            "worktree": [],
            "esitoPresente": true,
            "esito": {"stato": "DONE", "prove": ["gate exit 0"], "primoGate": true},
        });
        let vote = vote_for(&worker, "");
        assert_eq!(vote.get("stato").and_then(Value::as_str), Some("votato"));
        let value = vote.get("voto").and_then(Value::as_f64).unwrap();
        assert!(value > 4.0 && value <= 10.0, "unexpected vote {value}");
        assert!(format_vote(&json!([vote])).contains("alpha"));
    }

    #[test]
    fn pending_worker_vote_is_suspended() {
        let worker = json!({
            "nome": "beta",
            "modello": "openvidia/x",
            "stato": "idle",
            "attesa": true,
            "esito": {},
            "worktree": [],
        });
        let vote = vote_for(&worker, "");
        assert_eq!(vote.get("stato").and_then(Value::as_str), Some("in attesa"));
        assert!(
            vote.get("sospeso")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        );
    }

    #[test]
    fn guard_reminders_lower_discipline() {
        let log = "2026-12-19T10:00:00Z alpha regola a: salva con un commit adesso\n2026-12-19T10:10:00Z alpha regola c: continua\n";
        let worker = json!({
            "nome": "alpha", "modello": "openvidia/x", "stato": "idle", "compito": "x",
            "worktree": [{"nonSalvati": 1, "pulito": false}],
            "esito": {"stato": "DONE", "prove": ["exit 0"]},
        });
        let vote = vote_for(&worker, log);
        assert_eq!(
            vote.pointer("/parti/disciplina").and_then(Value::as_f64),
            Some(6.0)
        );
        assert_eq!(
            vote.pointer("/fatti/richiami").and_then(Value::as_u64),
            Some(2)
        );
    }
}
