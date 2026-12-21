//! Native port of the TeamSwarm history module (`storico.mjs`): which models
//! and providers perform best per team, pure and deterministic.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::paths::cache_dir;

pub const PERCORSO_STORICO_FILE: &str = "provider-storico.json";
pub const SQUADRE: [&str; 6] = [
    "sistemi",
    "interfaccia",
    "mondo",
    "suono",
    "storia",
    "strumenti",
];
pub const VERDETTI: [&str; 3] = ["ok", "ritoccato", "rifatto"];
const ESITI_FERMI: [&str; 3] = ["quota_giornaliera", "limite_frequenza", "errore_modello"];
const MASSIMO_LAVORI: usize = 5000;

pub fn percorso_storico() -> PathBuf {
    cache_dir().join(PERCORSO_STORICO_FILE)
}

fn provider_di(modello: &str) -> String {
    let provider = modello.split('/').next().unwrap_or(modello);
    if provider == "openrouter-free" {
        "openrouter".to_string()
    } else {
        provider.to_string()
    }
}

fn squadra_del_percorso(percorso: &str) -> &'static str {
    let p = percorso.strip_prefix("./").unwrap_or(percorso);
    if p.starts_with("src/simulation/story/")
        || p.starts_with("docs/design/")
        || p.starts_with("docs/ROADMAP/")
        || p.starts_with("docs/squadra/")
    {
        return "storia";
    }
    if p.starts_with("src/simulation/") {
        return "sistemi";
    }
    if p.starts_with("src/components/") || p.starts_with("src/store/") || p == "src/App.tsx" {
        return "interfaccia";
    }
    if p.starts_with("src/renderer/") || p.starts_with("src/renderer3d/") {
        return "mondo";
    }
    if p.starts_with("src/audio/") || p.starts_with("public/assets/audio/") {
        return "suono";
    }
    if p.starts_with("tools/") || p.starts_with("scripts/") {
        return "strumenti";
    }
    "sistemi"
}

/// Role of the work from its files: the most frequent team wins, ties go to
/// the first in `SQUADRE`.
pub fn squadra_di(files: &[String]) -> String {
    let mut conteggi: BTreeMap<&str, usize> = SQUADRE.iter().map(|s| (*s, 0)).collect();
    for percorso in files {
        let squadra = squadra_del_percorso(percorso);
        *conteggi.entry(squadra).or_insert(0) += 1;
    }
    let mut migliore = SQUADRE[0];
    let mut massimo = -1i64;
    for squadra in SQUADRE {
        let quante = *conteggi.get(squadra).unwrap_or(&0) as i64;
        if quante > massimo {
            massimo = quante;
            migliore = squadra;
        }
    }
    migliore.to_string()
}

fn lavori_di(storico: &Value) -> Vec<Value> {
    storico
        .get("lavori")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Returns a new history without touching the input, with provider derived
/// from the model.
pub fn aggiungi_lavoro(storico: &Value, lavoro: &Value) -> Value {
    let mut lavori = lavori_di(storico);
    let mut nuovo = lavoro.clone();
    let modello = lavoro.get("modello").and_then(Value::as_str).unwrap_or("");
    if let Some(obj) = nuovo.as_object_mut() {
        obj.insert("provider".to_string(), Value::String(provider_di(modello)));
    }
    lavori.push(nuovo);
    if lavori.len() > MASSIMO_LAVORI {
        let taglio = lavori.len() - MASSIMO_LAVORI;
        lavori.drain(0..taglio);
    }
    json!({"versione": 1, "lavori": lavori})
}

/// Marks the verdict on the most recent work with that round and name.
pub fn imposta_verdetto(
    storico: &Value,
    giro: &str,
    lavoro: &str,
    verdetto: &str,
) -> Result<Value, String> {
    if !VERDETTI.contains(&verdetto) {
        return Err(format!(
            "verdetto «{verdetto}» non valido: usa ok, ritoccato o rifatto"
        ));
    }
    let mut lavori = lavori_di(storico);
    for i in (0..lavori.len()).rev() {
        let voce = &lavori[i];
        if voce.get("giro").and_then(Value::as_str) == Some(giro)
            && voce.get("lavoro").and_then(Value::as_str) == Some(lavoro)
        {
            if let Some(obj) = lavori[i].as_object_mut() {
                obj.insert("verdetto".to_string(), Value::String(verdetto.to_string()));
            }
            return Ok(json!({"versione": 1, "lavori": lavori}));
        }
    }
    Err(format!(
        "nessun lavoro trovato per il giro «{giro}» con nome «{lavoro}»"
    ))
}

fn num_or_null(v: Option<f64>) -> Value {
    match v {
        Some(n) if n.is_finite() => json!(n),
        _ => Value::Null,
    }
}

/// One row per (model, team) pair with verdict and stopped-outcome counts.
pub fn statistiche(storico: &Value, squadra: Option<&str>) -> Vec<Value> {
    let mut gruppi: Vec<(String, String, Vec<Value>)> = Vec::new();
    for voce in lavori_di(storico) {
        if !voce.is_object() {
            continue;
        }
        if let Some(s) = squadra
            && voce.get("squadra").and_then(Value::as_str) != Some(s)
        {
            continue;
        }
        let modello = voce
            .get("modello")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let squadra_voce = voce
            .get("squadra")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let chiave = format!("{squadra_voce}\u{0}{modello}");
        if let Some(gruppo) = gruppi.iter_mut().find(|(k, _, _)| *k == chiave) {
            gruppo.2.push(voce);
        } else {
            gruppi.push((chiave, squadra_voce, vec![voce]));
        }
    }
    let mut righe = Vec::new();
    for (_, squadra_voce, voci) in gruppi {
        let modello = voci
            .first()
            .and_then(|v| v.get("modello"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let mut applicati = 0usize;
        let mut ok = 0usize;
        let mut ritoccato = 0usize;
        let mut rifatto = 0usize;
        let mut fermi = 0usize;
        let mut somma_qualita = 0.0f64;
        let mut con_verdetto = 0usize;
        let mut somma_minuti = 0.0f64;
        let mut con_minuti = 0usize;
        let mut somma_voti = 0.0f64;
        let mut con_voto = 0usize;
        for voce in &voci {
            let applicato = voce
                .get("applicato")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if applicato {
                applicati += 1;
            }
            match voce.get("verdetto").and_then(Value::as_str).unwrap_or("") {
                "ok" => {
                    ok += 1;
                    somma_qualita += 1.0;
                    con_verdetto += 1;
                }
                "ritoccato" => {
                    ritoccato += 1;
                    somma_qualita += 0.6;
                    con_verdetto += 1;
                }
                "rifatto" => {
                    rifatto += 1;
                    con_verdetto += 1;
                }
                _ => {}
            }
            if applicato
                && let Some(minuti) = voce.get("minuti").and_then(Value::as_f64)
                && minuti.is_finite()
            {
                somma_minuti += minuti;
                con_minuti += 1;
            }
            if let Some(voto_val) = voce.get("voto")
                && !voto_val.is_null()
            {
                let voto = match voto_val {
                    Value::Number(n) => n.as_f64(),
                    Value::String(s) => s.parse::<f64>().ok(),
                    _ => None,
                };
                if let Some(v) = voto.filter(|v| v.is_finite()) {
                    somma_voti += v;
                    con_voto += 1;
                }
            }
            let esito = voce.get("esito").and_then(Value::as_str).unwrap_or("");
            if ESITI_FERMI.contains(&esito) {
                fermi += 1;
            }
        }
        let lavori = voci.len();
        let tasso_applicato = if lavori > 0 {
            applicati as f64 / lavori as f64
        } else {
            0.0
        };
        let qualita = if con_verdetto > 0 {
            Some(somma_qualita / con_verdetto as f64)
        } else {
            None
        };
        let minuti_medi = if con_minuti > 0 {
            Some(somma_minuti / con_minuti as f64)
        } else {
            None
        };
        let tasso_fermo = if lavori > 0 {
            fermi as f64 / lavori as f64
        } else {
            0.0
        };
        let voto_medio = if con_voto > 0 {
            Some((somma_voti / con_voto as f64 * 100.0).round() / 100.0)
        } else {
            None
        };
        righe.push(json!({
            "provider": provider_di(&modello),
            "modello": modello,
            "squadra": squadra_voce,
            "lavori": lavori,
            "applicati": applicati,
            "tassoApplicato": tasso_applicato,
            "ok": ok,
            "ritoccato": ritoccato,
            "rifatto": rifatto,
            "qualita": num_or_null(qualita),
            "minutiMedi": num_or_null(minuti_medi),
            "fermi": fermi,
            "tassoFermo": tasso_fermo,
            "votoMedio": num_or_null(voto_medio),
        }));
    }
    righe
}

/// Score of a row: under three works it is not reliable and yields `None`.
pub fn punteggio(riga: &Value) -> Option<f64> {
    let lavori = riga.get("lavori").and_then(Value::as_f64).unwrap_or(0.0);
    if lavori < 3.0 {
        return None;
    }
    let tasso_applicato = riga
        .get("tassoApplicato")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let tasso_fermo = riga
        .get("tassoFermo")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let base = riga
        .get("qualita")
        .and_then(Value::as_f64)
        .unwrap_or(tasso_applicato * 0.5);
    let grezzo = 0.6 * base + 0.25 * tasso_applicato + 0.15 * (1.0 - tasso_fermo);
    let voto = match riga.get("votoMedio") {
        None | Some(Value::Null) => return Some(grezzo),
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.parse::<f64>().ok(),
        _ => None,
    };
    let Some(voto) = voto.filter(|v| v.is_finite()) else {
        return Some(grezzo);
    };
    let peso = voto.clamp(0.0, 10.0) / 10.0;
    Some(grezzo * (0.9 + 0.2 * peso))
}

/// Best rows of a team by score, only among available models.
pub fn migliori_per<F>(storico: &Value, squadra: &str, disponibile: F, quanti: usize) -> Vec<Value>
where
    F: Fn(&str) -> bool,
{
    let mut righe: Vec<(Value, f64)> = statistiche(storico, Some(squadra))
        .into_iter()
        .filter_map(|riga| {
            let voto = punteggio(&riga)?;
            let modello = riga.get("modello").and_then(Value::as_str).unwrap_or("");
            if disponibile(modello) {
                Some((riga, voto))
            } else {
                None
            }
        })
        .collect();
    righe.sort_by(|a, b| {
        b.1.total_cmp(&a.1).then_with(|| {
            let ma = a.0.get("modello").and_then(Value::as_str).unwrap_or("");
            let mb = b.0.get("modello").and_then(Value::as_str).unwrap_or("");
            ma.cmp(mb)
        })
    });
    righe.truncate(quanti);
    righe
        .into_iter()
        .map(|(mut riga, voto)| {
            if let Some(obj) = riga.as_object_mut() {
                obj.insert("punteggio".to_string(), json!(voto));
            }
            riga
        })
        .collect()
}

fn numero_due(valore: Option<f64>) -> String {
    match valore {
        None => "-".to_string(),
        Some(n) if n.is_finite() => format!("{n:.2}"),
        _ => "-".to_string(),
    }
}

/// Markdown table: for every team with at least one scored row, the top three.
pub fn tabella_migliori(storico: &Value) -> String {
    let mut righe: Vec<String> = Vec::new();
    for squadra in SQUADRE {
        let mut migliori: Vec<(Value, f64)> = statistiche(storico, Some(squadra))
            .into_iter()
            .filter_map(|riga| punteggio(&riga).map(|v| (riga, v)))
            .collect();
        migliori.sort_by(|a, b| {
            b.1.total_cmp(&a.1).then_with(|| {
                let ma = a.0.get("modello").and_then(Value::as_str).unwrap_or("");
                let mb = b.0.get("modello").and_then(Value::as_str).unwrap_or("");
                ma.cmp(mb)
            })
        });
        migliori.truncate(3);
        for (riga, voto) in migliori {
            righe.push(format!(
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                squadra,
                riga.get("provider").and_then(Value::as_str).unwrap_or(""),
                riga.get("modello").and_then(Value::as_str).unwrap_or(""),
                riga.get("lavori").and_then(Value::as_u64).unwrap_or(0),
                riga.get("applicati").and_then(Value::as_u64).unwrap_or(0),
                numero_due(riga.get("qualita").and_then(Value::as_f64)),
                riga.get("fermi").and_then(Value::as_u64).unwrap_or(0),
                numero_due(riga.get("minutiMedi").and_then(Value::as_f64)),
                numero_due(Some(voto)),
            ));
        }
    }
    if righe.is_empty() {
        return "Dati ancora insufficienti: servono almeno 3 lavori per modello e ruolo."
            .to_string();
    }
    let mut out = vec![
        "| Squadra | Provider | Modello | Lavori | Applicati | Qualità | Fermi | Minuti medi | Punteggio |".to_string(),
        "|---|---|---|---|---|---|---|---|---|".to_string(),
    ];
    out.extend(righe);
    out.join("\n")
}

/// History from disk, or an empty one when missing or broken.
pub fn leggi_storico(percorso: &Path) -> Value {
    if let Ok(text) = std::fs::read_to_string(percorso)
        && let Ok(letto) = serde_json::from_str::<Value>(&text)
        && letto.is_object()
        && letto.get("lavori").map(Value::is_array).unwrap_or(false)
    {
        let mut letto = letto;
        letto["versione"] = json!(1);
        return letto;
    }
    json!({"versione": 1, "lavori": []})
}

/// Atomic write of the history.
pub fn scrivi_storico(percorso: &Path, storico: &Value) -> Result<(), String> {
    if let Some(parent) = percorso.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(storico).map_err(|e| e.to_string())?;
    let tmp = percorso.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        crate::paths::now_unix()
    ));
    std::fs::write(&tmp, format!("{text}\n")).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, percorso).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lavoro(dati: Value) -> Value {
        let mut base = json!({
            "data": "2026-12-09T10:00:00.000Z",
            "giro": "giro-42",
            "lavoro": "prova",
            "squadra": "sistemi",
            "modello": "opencode/a-free",
            "provider": "opencode",
            "esito": "ok",
            "applicato": true,
            "minuti": 10,
            "verdetto": null
        });
        if let (Some(b), Some(d)) = (base.as_object_mut(), dati.as_object()) {
            for (k, v) in d {
                b.insert(k.clone(), v.clone());
            }
        }
        base
    }

    fn storico_di(lavori: Vec<Value>) -> Value {
        json!({"versione": 1, "lavori": lavori})
    }

    fn squadra(files: &[&str]) -> String {
        squadra_di(&files.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn squadra_di_recognises_role_with_priority() {
        assert_eq!(squadra(&["src/simulation/story/atto1.ts"]), "storia");
        assert_eq!(squadra(&["docs/design/LORE.md"]), "storia");
        assert_eq!(squadra(&["docs/ROADMAP/ALPHA.md"]), "storia");
        assert_eq!(squadra(&["docs/squadra/giro-1/a.md"]), "storia");
        assert_eq!(squadra(&["src/simulation/economia.ts"]), "sistemi");
        assert_eq!(squadra(&["src/components/Scena.tsx"]), "interfaccia");
        assert_eq!(squadra(&["src/store/salvataggio.ts"]), "interfaccia");
        assert_eq!(squadra(&["src/App.tsx"]), "interfaccia");
        assert_eq!(squadra(&["src/renderer/albero.ts"]), "mondo");
        assert_eq!(squadra(&["src/renderer3d/terra.ts"]), "mondo");
        assert_eq!(squadra(&["src/audio/vento.ts"]), "suono");
        assert_eq!(squadra(&["public/assets/audio/vento.ogg"]), "suono");
        assert_eq!(squadra(&["tools/x.mjs"]), "strumenti");
        assert_eq!(squadra(&["scripts/x.mjs"]), "strumenti");
        assert_eq!(squadra(&["README.md"]), "sistemi");
        assert_eq!(squadra(&[]), "sistemi");
    }

    #[test]
    fn squadra_di_takes_most_frequent_with_order_tiebreak() {
        assert_eq!(
            squadra(&["src/audio/a.ts", "src/audio/b.ts", "tools/x.mjs"]),
            "suono"
        );
        assert_eq!(squadra(&["src/audio/a.ts", "tools/x.mjs"]), "suono");
        assert_eq!(
            squadra(&["src/components/A.tsx", "src/simulation/a.ts"]),
            "sistemi"
        );
        assert_eq!(squadra(&["docs/design/a.md", "src/renderer/a.ts"]), "mondo");
        assert_eq!(
            squadra(&["docs/ROADMAP/ALPHA.md", "src/simulation/a.ts"]),
            "sistemi"
        );
    }

    #[test]
    fn aggiungi_lavoro_derives_provider_and_keeps_last_5000() {
        let storico = storico_di(vec![lavoro(json!({"lavoro": "vecchio"}))]);
        let prima = storico.to_string();
        let nuovo = aggiungi_lavoro(
            &storico,
            &lavoro(
                json!({"lavoro": "nuovo", "modello": "openrouter-free/nvidia/nemotron:free", "provider": "finto"}),
            ),
        );
        assert_eq!(storico.to_string(), prima);
        assert_eq!(nuovo["lavori"].as_array().unwrap().len(), 2);
        assert_eq!(nuovo["lavori"][1]["lavoro"], "nuovo");
        assert_eq!(nuovo["lavori"][1]["provider"], "openrouter");

        let lavori: Vec<Value> = (0..5000)
            .map(|i| lavoro(json!({"lavoro": format!("l{i}")})))
            .collect();
        let storico = storico_di(lavori);
        let nuovo = aggiungi_lavoro(&storico, &lavoro(json!({"lavoro": "ultimo"})));
        let arr = nuovo["lavori"].as_array().unwrap();
        assert_eq!(arr.len(), 5000);
        assert_eq!(arr[0]["lavoro"], "l1");
        assert_eq!(arr[4999]["lavoro"], "ultimo");
        assert_eq!(storico["lavori"].as_array().unwrap().len(), 5000);
    }

    #[test]
    fn imposta_verdetto_marks_latest_and_rejects_invalid() {
        let storico = storico_di(vec![
            lavoro(json!({"giro": "g1", "lavoro": "a"})),
            lavoro(json!({"giro": "g1", "lavoro": "b"})),
            lavoro(json!({"giro": "g1", "lavoro": "a"})),
        ]);
        let prima = storico.to_string();
        let nuovo = imposta_verdetto(&storico, "g1", "a", "ritoccato").unwrap();
        assert_eq!(storico.to_string(), prima);
        assert!(nuovo["lavori"][0]["verdetto"].is_null());
        assert!(nuovo["lavori"][1]["verdetto"].is_null());
        assert_eq!(nuovo["lavori"][2]["verdetto"], "ritoccato");
        assert!(
            imposta_verdetto(&storico, "g1", "a", "boh")
                .unwrap_err()
                .contains("verdetto")
        );
        assert!(
            imposta_verdetto(&storico, "g2", "a", "ok")
                .unwrap_err()
                .contains("nessun lavoro")
        );
    }

    #[test]
    fn statistiche_counts_rows_and_quality() {
        let storico = storico_di(vec![
            lavoro(json!({"squadra": "sistemi", "verdetto": "ok"})),
            lavoro(json!({"squadra": "sistemi", "verdetto": "ritoccato", "minuti": 20})),
            lavoro(
                json!({"squadra": "sistemi", "applicato": false, "minuti": 5, "esito": "quota_giornaliera", "verdetto": "rifatto"}),
            ),
            lavoro(json!({"squadra": "sistemi", "minuti": 30})),
            lavoro(
                json!({"squadra": "suono", "modello": "openrouter-free/nvidia/nemotron:free", "applicato": false, "minuti": 3, "esito": "limite_frequenza"}),
            ),
            lavoro(
                json!({"squadra": "suono", "modello": "openrouter-free/nvidia/nemotron:free", "applicato": false, "minuti": 4, "esito": "errore_modello"}),
            ),
        ]);
        let righe = statistiche(&storico, None);
        assert_eq!(righe.len(), 2);
        let a = righe
            .iter()
            .find(|r| r["modello"] == "opencode/a-free")
            .unwrap();
        assert_eq!(a["provider"], "opencode");
        assert_eq!(a["squadra"], "sistemi");
        assert_eq!(a["lavori"], 4);
        assert_eq!(a["applicati"], 3);
        assert_eq!(a["ok"], 1);
        assert_eq!(a["ritoccato"], 1);
        assert_eq!(a["rifatto"], 1);
        assert_eq!(a["fermi"], 1);
        assert!((a["tassoApplicato"].as_f64().unwrap() - 0.75).abs() < 1e-9);
        assert!((a["qualita"].as_f64().unwrap() - 0.533333).abs() < 1e-3);
        assert!((a["minutiMedi"].as_f64().unwrap() - 20.0).abs() < 1e-9);
        assert!((a["tassoFermo"].as_f64().unwrap() - 0.25).abs() < 1e-9);

        let b = righe
            .iter()
            .find(|r| r["provider"] == "openrouter")
            .unwrap();
        assert_eq!(b["modello"], "openrouter-free/nvidia/nemotron:free");
        assert_eq!(b["squadra"], "suono");
        assert_eq!(b["lavori"], 2);
        assert_eq!(b["applicati"], 0);
        assert_eq!(b["fermi"], 2);
        assert!(b["qualita"].is_null());
        assert!(b["minutiMedi"].is_null());
        assert_eq!(b["tassoFermo"], 1.0);

        assert_eq!(statistiche(&storico, Some("suono")).len(), 1);
        assert!(statistiche(&storico, Some("storia")).is_empty());
    }

    #[test]
    fn punteggio_weighs_quality_applied_and_stopped() {
        assert!(
            punteggio(&json!({"lavori": 2, "qualita": 1, "tassoApplicato": 1, "tassoFermo": 0}))
                .is_none()
        );
        assert!(punteggio(&json!({"lavori": 0})).is_none());
        let p = punteggio(
            &json!({"lavori": 3, "qualita": 0.8, "tassoApplicato": 0.5, "tassoFermo": 0.2}),
        )
        .unwrap();
        assert!((p - 0.725).abs() < 1e-9);
        let p = punteggio(
            &json!({"lavori": 3, "qualita": null, "tassoApplicato": 0.4, "tassoFermo": 0}),
        )
        .unwrap();
        assert!((p - 0.37).abs() < 1e-9);
        let p =
            punteggio(&json!({"lavori": 10, "qualita": 1, "tassoApplicato": 1, "tassoFermo": 1}))
                .unwrap();
        assert!((p - 0.85).abs() < 1e-9);
    }

    #[test]
    fn migliori_per_sorts_and_skips_unavailable() {
        let lavori_ok = |modello: &str, quanti: usize| -> Vec<Value> {
            (0..quanti)
                .map(|_| lavoro(json!({"modello": modello, "applicato": true, "minuti": 10, "esito": "ok", "verdetto": "ok"})))
                .collect()
        };
        let mut tutti = Vec::new();
        tutti.extend(lavori_ok("opencode/a-free", 3));
        tutti.extend(lavori_ok("opencode/b-free", 3));
        tutti.extend(lavori_ok("opencode/c-free", 3));
        tutti.extend(lavori_ok("opencode/due-free", 2));
        let storico = storico_di(tutti);
        let migliori = migliori_per(&storico, "sistemi", |m| m != "opencode/b-free", 3);
        let nomi: Vec<&str> = migliori
            .iter()
            .map(|r| r["modello"].as_str().unwrap())
            .collect();
        assert_eq!(nomi, vec!["opencode/a-free", "opencode/c-free"]);

        let mut tre = Vec::new();
        for m in ["a/x-free", "b/x-free", "c/x-free"] {
            tre.extend(lavori_ok(m, 3));
        }
        let storico = storico_di(tre);
        assert_eq!(migliori_per(&storico, "sistemi", |_| true, 3).len(), 3);
        assert_eq!(migliori_per(&storico, "sistemi", |_| true, 2).len(), 2);
        assert!(migliori_per(&storico, "suono", |_| true, 3).is_empty());
    }

    #[test]
    fn tabella_migliori_lists_top_three_per_team() {
        let mut lavori = Vec::new();
        for _ in 0..3 {
            lavori.push(lavoro(json!({"modello": "opencode/a-free", "applicato": true, "minuti": 12, "esito": "ok", "verdetto": "ok"})));
        }
        for _ in 0..3 {
            lavori.push(lavoro(json!({"squadra": "suono", "modello": "opencode/b-free", "applicato": true, "minuti": 6, "esito": "ok", "verdetto": "ritoccato"})));
        }
        let storico = storico_di(lavori);
        let tabella = tabella_migliori(&storico);
        assert!(tabella.contains("| Squadra | Provider | Modello | Lavori | Applicati | Qualità | Fermi | Minuti medi | Punteggio |"));
        assert!(tabella.contains(
            "| sistemi | opencode | opencode/a-free | 3 | 3 | 1.00 | 0 | 12.00 | 1.00 |"
        ));
        assert!(
            tabella.contains(
                "| suono | opencode | opencode/b-free | 3 | 3 | 0.60 | 0 | 6.00 | 0.76 |"
            )
        );

        let atteso = "Dati ancora insufficienti: servono almeno 3 lavori per modello e ruolo.";
        assert_eq!(
            tabella_migliori(&json!({"versione": 1, "lavori": []})),
            atteso
        );
        assert_eq!(
            tabella_migliori(&storico_di(vec![lavoro(json!({})), lavoro(json!({}))])),
            atteso
        );

        let mut quattro = Vec::new();
        for nome in ["a", "b", "c", "d"] {
            for i in 0..3 {
                quattro.push(lavoro(
                    json!({"modello": format!("opencode/{nome}-free"), "minuti": 10 + i}),
                ));
            }
        }
        let tabella = tabella_migliori(&storico_di(quattro));
        let righe: Vec<&str> = tabella
            .lines()
            .filter(|r| r.starts_with("| sistemi |"))
            .collect();
        assert_eq!(righe.len(), 3);
    }

    #[test]
    fn storico_file_missing_or_broken_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let vuoto = json!({"versione": 1, "lavori": []});
        assert_eq!(leggi_storico(&dir.path().join("manca.json")), vuoto);
        let rotto = dir.path().join("rotto.json");
        std::fs::write(&rotto, "{non json").unwrap();
        assert_eq!(leggi_storico(&rotto), vuoto);
        std::fs::write(&rotto, "[]").unwrap();
        assert_eq!(leggi_storico(&rotto), vuoto);
    }

    #[test]
    fn storico_file_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let percorso = dir.path().join("sotto").join("provider-storico.json");
        let storico = storico_di(vec![lavoro(json!({"lavoro": "uno"}))]);
        scrivi_storico(&percorso, &storico).unwrap();
        assert_eq!(leggi_storico(&percorso), storico);
        assert!(
            std::fs::read_to_string(&percorso)
                .unwrap()
                .contains("\"versione\": 1")
        );
    }
}
