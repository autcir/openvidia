//! Native bench: tasks with automatic checks, per-role quality votes, retry
//! on gateway failures, and the persistent `banco.json`. Ported from `bench.mjs`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Map, Value, json};

use crate::bench_dati::{
    COMPITI, COMPITI_REVISIONE, COMPITO_3D, COMPITO_AGENTE, COMPITO_SCENA, RUOLI,
    SOGLIA_PROVA_AGENTE,
};
use crate::compiti_generali::{COMPITI_DIFFICILI, COMPITO_TESTO};

pub const VALIDITA_BANCO_ORE: f64 = 24.0;

pub fn percorso_banco() -> PathBuf {
    crate::paths::cache_dir().join("banco.json")
}

pub fn cartella_banco() -> PathBuf {
    crate::paths::cache_dir().join("banco-cwd")
}

// ---------- persistent bench file ----------

/// Read `banco.json`; missing or broken file gives an empty version 1.
pub fn leggi_banco(percorso: &Path) -> Value {
    let Ok(testo) = std::fs::read_to_string(percorso) else {
        return json!({"versione": 1, "modelli": {}});
    };
    match serde_json::from_str::<Value>(&testo) {
        Ok(Value::Object(map)) => {
            let has_modelli = map.get("modelli").map(|v| v.is_object()).unwrap_or(false);
            if has_modelli {
                Value::Object(map)
            } else {
                json!({"versione": 1, "modelli": {}})
            }
        }
        _ => json!({"versione": 1, "modelli": {}}),
    }
}

pub fn scrivi_banco(percorso: &Path, banco: &Value) -> Result<(), String> {
    if let Some(parent) = percorso.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = formato_tmp(percorso);
    let testo = serde_json::to_string_pretty(banco).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, testo).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, percorso).map_err(|e| e.to_string())?;
    Ok(())
}

fn formato_tmp(percorso: &Path) -> PathBuf {
    let nome = percorso
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "banco.json".into());
    let parent = percorso.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!("{nome}.{}.tmp", std::process::id()))
}

/// A bench vote is fresh within 24h and not from the future (60s skew allowed).
pub fn banco_fresco(voce: Option<&Value>, adesso_ms: i64, ore: f64) -> bool {
    let Some(quando_str) = voce.and_then(|v| v.get("quando")).and_then(Value::as_str) else {
        return false;
    };
    let Some(quando) = crate::allerte::istante_ms(quando_str) else {
        return false;
    };
    let finestra = ore * 3_600_000.0;
    let diff = (adesso_ms - quando) as f64;
    diff >= 0.0 && diff < finestra && adesso_ms as f64 >= quando as f64 - 60_000.0
}

// ---------- checker evaluation ----------

/// Count planted defect lines found in the model's review, minus excess accusations.
pub fn valuta_revisione(uscita: &str, attesi: &[u32]) -> Value {
    let mut indicate: Vec<u32> = Vec::new();
    let bytes = uscita.as_bytes();
    let mut i = 0usize;
    while i + 6 <= bytes.len() {
        if &bytes[i..i + 6] == b"\"riga\"" {
            let mut j = i + 6;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b':' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    j += 1;
                }
                let start = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j > start
                    && let Ok(n) = uscita[start..j].parse::<u32>()
                {
                    indicate.push(n);
                    i = j;
                    continue;
                }
            }
        }
        i += 1;
    }
    let mut liberi: Vec<u32> = attesi.to_vec();
    let mut trovati = 0usize;
    for riga in &indicate {
        if let Some(k) = liberi
            .iter()
            .position(|a| (*a as i64 - *riga as i64).abs() <= 1)
        {
            liberi.remove(k);
            trovati += 1;
        }
    }
    let in_eccesso = indicate.len().saturating_sub(attesi.len() + 1);
    let passati = trovati.saturating_sub(in_eccesso);
    json!({"passati": passati, "totale": attesi.len()})
}

/// Read the last JSON line printed by a checker; clamp `passati` into `0..=totale`.
pub fn leggi_controllo(uscita: &str) -> Option<Value> {
    let riga = uscita
        .split('\n')
        .rev()
        .find(|r| r.trim().starts_with('{'))?;
    let v: Value = serde_json::from_str(riga.trim()).ok()?;
    let passati = v.get("passati")?.as_f64()?;
    let totale = v.get("totale")?.as_f64()?;
    if !passati.is_finite() || !totale.is_finite() || totale <= 0.0 {
        return None;
    }
    let passati_clamped = passati.clamp(0.0, totale);
    Some(json!({"passati": passati_clamped, "totale": totale}))
}

pub fn leggi_controllo_value(risposta: &Value) -> Option<Value> {
    let uscita = risposta.get("uscita").and_then(Value::as_str).unwrap_or("");
    leggi_controllo(uscita)
}

fn strip_ansi_m(testo: &str) -> String {
    let bytes = testo.as_bytes();
    let mut out = String::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            let mut j = i + 2;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'm' {
                i = j + 1;
                continue;
            }
        }
        let ch = testo[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn ha_file(cartella: &Path) -> bool {
    fn visita(dir: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for e in entries.filter_map(Result::ok) {
            let nome = e.file_name().to_string_lossy().to_string();
            let Ok(ft) = e.file_type() else {
                continue;
            };
            if ft.is_file() && !nome.starts_with('.') {
                return true;
            }
            if ft.is_dir() && visita(&e.path()) {
                return true;
            }
        }
        false
    }
    visita(cartella)
}

fn tronca_120(s: &str) -> String {
    s.chars().take(120).collect()
}

/// Why a call produced nothing because of network/gateway, not the model.
/// `None` = the model answered (well or badly) and the vote is its own.
pub fn motivo_guasto(risposta: &Value, cartella: &Path) -> Option<String> {
    let uscita = risposta.get("uscita").and_then(Value::as_str).unwrap_or("");
    if ha_file(cartella) || uscita.contains("\"riga\"") {
        return None;
    }
    let codice_num = match risposta.get("codice") {
        Some(Value::Number(n)) => n.as_f64(),
        _ => None,
    };
    let senza_ansi = strip_ansi_m(uscita);
    let righe: Vec<&str> = senza_ansi
        .split('\n')
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .collect();
    let errore = righe
        .iter()
        .copied()
        .find(|r| r.starts_with("Error:") || r.contains("AI_APICallError"));
    if let Some(codice) = codice_num {
        if codice != 0.0 {
            if codice == 124.0 {
                return Some("tempo scaduto".into());
            }
            return Some(match errore {
                Some(e) => tronca_120(e),
                None => {
                    let c = if codice.fract() == 0.0 {
                        format!("{}", codice as i64)
                    } else {
                        format!("{codice}")
                    };
                    format!("uscita con codice {c}")
                }
            });
        }
        if !righe.is_empty() && righe.iter().all(|r| r.starts_with('>')) {
            return Some("risposta vuota".into());
        }
    }
    errore.map(tronca_120)
}

fn arrotonda3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn parse_frazione(testo: &str) -> (f64, f64) {
    let mut it = testo.split('/');
    let p = it
        .next()
        .and_then(|x| x.trim().parse::<f64>().ok())
        .unwrap_or(0.0);
    let t = it
        .next()
        .and_then(|x| x.trim().parse::<f64>().ok())
        .unwrap_or(0.0);
    (p, t)
}

/// Remove calls that produced nothing because of a failure. All failed: role
/// not measured (`None`); some: average of answered calls.
pub fn correggi_ruolo(
    voto: Option<&Value>,
    guasti: &BTreeMap<String, String>,
    chiamate: &[String],
) -> (Option<Value>, Option<String>) {
    let Some(voto) = voto else {
        return (None, None);
    };
    let saltata = voto
        .get("saltata")
        .map(|v| !v.is_null() && v != &json!(false))
        .unwrap_or(false);
    if saltata || guasti.is_empty() {
        return (Some(voto.clone()), None);
    }
    let rotte: Vec<&String> = guasti.keys().collect();
    let motivo = guasti.get(rotte[0]).cloned();
    if rotte.len() >= chiamate.len() {
        return (None, motivo);
    }
    let mut nuovo = voto.as_object().cloned().unwrap_or_default();
    let mut dettaglio = nuovo
        .get("dettaglio")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut somma = 0.0;
    for id in chiamate.iter().filter(|c| !guasti.contains_key(*c)) {
        let testo = dettaglio
            .get(id)
            .and_then(Value::as_str)
            .unwrap_or("0/0")
            .to_string();
        let (p, t) = parse_frazione(&testo);
        somma += if t > 0.0 { p / t } else { 0.0 };
    }
    for id in rotte {
        dettaglio.insert(id.clone(), json!("non misurato"));
    }
    let restanti = chiamate.len() - guasti.len();
    let punteggio = if restanti > 0 {
        arrotonda3(somma / restanti as f64)
    } else {
        0.0
    };
    nuovo.insert("dettaglio".into(), Value::Object(dettaglio));
    nuovo.insert("punteggio".into(), json!(punteggio));
    (Some(Value::Object(nuovo)), None)
}

// ---------- running the bench ----------

pub struct BancoOpzioni<'a> {
    pub cartella: PathBuf,
    pub ruoli: Vec<String>,
    pub agente: &'a dyn Fn(&str, &str, &Path) -> Value,
    pub controllo: &'a dyn Fn(&Path, &Path) -> Value,
    pub sculta_check: &'a dyn Fn() -> bool,
    pub guida_fn: &'a dyn Fn() -> Option<String>,
    pub node_modules: PathBuf,
    pub adesso: &'a dyn Fn() -> i64,
}

impl<'a> BancoOpzioni<'a> {
    pub fn con_default<'b>(
        cartella: &'b Path,
        agente: &'b dyn Fn(&str, &str, &Path) -> Value,
        controllo: &'b dyn Fn(&Path, &Path) -> Value,
        adesso: &'b dyn Fn() -> i64,
        ruoli: &[&str],
    ) -> BancoOpzioni<'b> {
        BancoOpzioni {
            cartella: cartella.to_path_buf(),
            ruoli: ruoli.iter().map(|s| s.to_string()).collect(),
            agente,
            controllo,
            sculta_check: &|| false,
            guida_fn: &|| None,
            node_modules: PathBuf::from("/nonexistent-node-modules"),
            adesso,
        }
    }
}

fn sanitize_modello(m: &str) -> String {
    m.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn secondo_arrotondato(inizio: Instant) -> i64 {
    (inizio.elapsed().as_millis() as f64 / 1000.0).round() as i64
}

fn scrivi_prova(dir: &Path, nome: &str, contenuto: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let percorso = dir.join(nome);
    std::fs::write(&percorso, contenuto).map_err(|e| e.to_string())?;
    Ok(percorso)
}

fn copia_soluzione(dir: &Path, controllo_dir: &Path) {
    let soluzione = controllo_dir.join("soluzione.mjs");
    let _ = std::fs::remove_file(&soluzione);
    let sorgente = dir.join("soluzione.mjs");
    if sorgente.exists() {
        let _ = std::fs::copy(sorgente, soluzione);
    }
}

fn punteggio_da(r: Option<Value>) -> f64 {
    match r {
        Some(v) => {
            let p = v.get("passati").and_then(Value::as_f64).unwrap_or(0.0);
            let t = v.get("totale").and_then(Value::as_f64).unwrap_or(0.0);
            if t > 0.0 { p / t } else { 0.0 }
        }
        None => 0.0,
    }
}

fn formato_frazione(r: Option<&Value>) -> String {
    match r {
        Some(v) => {
            let p = v.get("passati").and_then(Value::as_f64).unwrap_or(0.0);
            let t = v.get("totale").and_then(Value::as_f64).unwrap_or(0.0);
            format!("{}/{}", p as i64, t as i64)
        }
        None => "0/0".into(),
    }
}

fn compiti_di(ruolo: &str) -> Vec<&'static str> {
    match ruolo {
        "file" => COMPITI.iter().map(|c| c.id).collect(),
        "difficile" => COMPITI_DIFFICILI.iter().map(|c| c.id).collect(),
        "agente" => vec![COMPITO_AGENTE.id],
        "revisione" => COMPITI_REVISIONE.iter().map(|c| c.id).collect(),
        "testo" => vec![COMPITO_TESTO.id],
        "3d" => vec![COMPITO_3D.id],
        "scena" => vec![COMPITO_SCENA.id],
        _ => Vec::new(),
    }
}

/// Run the requested roles for one model. Injectable agent and checker keep it
/// testable without network; the real runner lives in the application layer.
pub fn prova_banco(modello: &str, opzioni: &BancoOpzioni) -> Value {
    let inizio = Instant::now();
    let base = opzioni.cartella.join(sanitize_modello(modello));
    let controllo_dir = base.join("__controllo__");
    let chiamate: RefCell<BTreeSet<String>> = RefCell::new(BTreeSet::new());
    let guasti: RefCell<BTreeMap<String, String>> = RefCell::new(BTreeMap::new());

    let chiama = |prompt: &str, dir: &Path| -> Value {
        let id = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        chiamate.borrow_mut().insert(id.clone());
        let mut risposta = (opzioni.agente)(modello, prompt, dir);
        if motivo_guasto(&risposta, dir).is_some() {
            risposta = (opzioni.agente)(modello, prompt, dir);
            if let Some(m) = motivo_guasto(&risposta, dir) {
                guasti.borrow_mut().insert(id, m);
            }
        }
        risposta
    };

    let mut esito: BTreeMap<String, Value> = BTreeMap::new();
    let mut non_misurati: Map<String, Value> = Map::new();

    let correggi = |ruolo: &str,
                    esito: &mut BTreeMap<String, Value>,
                    non_misurati: &mut Map<String, Value>| {
        let suoi: Vec<String> = compiti_di(ruolo)
            .into_iter()
            .filter(|id| chiamate.borrow().contains(*id))
            .map(str::to_string)
            .collect();
        let rotti: BTreeMap<String, String> = suoi
            .iter()
            .filter_map(|id| guasti.borrow().get(id).map(|m| (id.clone(), m.clone())))
            .collect();
        let voto = esito.get(ruolo).cloned();
        let (nuovo, motivo) = correggi_ruolo(voto.as_ref(), &rotti, &suoi);
        if let Some(m) = motivo {
            non_misurati.insert(ruolo.to_string(), json!(m));
            esito.remove(ruolo);
        } else if let Some(v) = nuovo {
            esito.insert(ruolo.to_string(), v);
        }
    };

    // --- role file: three single-file tasks ---
    {
        let t0 = Instant::now();
        let mut dettaglio = Map::new();
        let mut somma = 0.0;
        let _ = std::fs::create_dir_all(&controllo_dir);
        for compito in COMPITI {
            let dir = base.join(compito.id);
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::create_dir_all(&dir);
            let prova = scrivi_prova(
                &controllo_dir,
                &format!("prova-{}.mjs", compito.id),
                compito.prova,
            )
            .unwrap_or_default();
            chiama(compito.prompt, &dir);
            copia_soluzione(&dir, &controllo_dir);
            let risposta = (opzioni.controllo)(&dir, &prova);
            let r = leggi_controllo_value(&risposta);
            dettaglio.insert(compito.id.into(), json!(formato_frazione(r.as_ref())));
            somma += punteggio_da(r);
        }
        esito.insert(
            "file".into(),
            json!({
                "punteggio": arrotonda3(somma / COMPITI.len() as f64),
                "secondi": secondo_arrotondato(t0),
                "dettaglio": Value::Object(dettaglio)
            }),
        );
    }
    correggi("file", &mut esito, &mut non_misurati);
    let file_punteggio = match esito
        .get("file")
        .and_then(|v| v.get("punteggio"))
        .and_then(Value::as_f64)
    {
        Some(p) => p,
        None => {
            let mut out = Map::new();
            if !non_misurati.is_empty() {
                out.insert("nonMisurati".into(), Value::Object(non_misurati));
            } else {
                out.insert("nonMisurati".into(), json!({}));
            }
            out.insert("punteggio".into(), Value::Null);
            out.insert("secondi".into(), json!(secondo_arrotondato(inizio)));
            out.insert("dettaglio".into(), json!({}));
            out.insert("ruoli".into(), json!({}));
            out.insert(
                "quando".into(),
                json!(crate::allerte::ms_iso((opzioni.adesso)())),
            );
            return Value::Object(out);
        }
    };

    // --- role agente ---
    if opzioni.ruoli.iter().any(|r| r == "agente") {
        if file_punteggio < SOGLIA_PROVA_AGENTE {
            esito.insert(
                "agente".into(),
                json!({
                    "punteggio": 0,
                    "secondi": 0,
                    "dettaglio": {"coda": "saltata"},
                    "saltata": format!("file sotto {SOGLIA_PROVA_AGENTE}")
                }),
            );
        } else {
            let t0 = Instant::now();
            let dir = base.join(COMPITO_AGENTE.id);
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::create_dir_all(dir.join("src"));
            let prova = scrivi_prova(
                &controllo_dir,
                &format!("prova-{}.mjs", COMPITO_AGENTE.id),
                COMPITO_AGENTE.prova,
            )
            .unwrap_or_default();
            chiama(COMPITO_AGENTE.prompt, &dir);
            let risposta = (opzioni.controllo)(&dir, &prova);
            let r = leggi_controllo_value(&risposta);
            esito.insert(
                "agente".into(),
                json!({
                    "punteggio": arrotonda3(punteggio_da(r.clone())),
                    "secondi": secondo_arrotondato(t0),
                    "dettaglio": {"coda": formato_frazione(r.as_ref())}
                }),
            );
        }
    }

    // --- role 3d ---
    if opzioni.ruoli.iter().any(|r| r == "3d") && (opzioni.sculta_check)() {
        if file_punteggio < SOGLIA_PROVA_AGENTE {
            esito.insert(
                "3d".into(),
                json!({
                    "punteggio": 0,
                    "secondi": 0,
                    "dettaglio": {"scrivania": "saltata"},
                    "saltata": format!("file sotto {SOGLIA_PROVA_AGENTE}")
                }),
            );
        } else {
            let t0 = Instant::now();
            let dir = base.join(COMPITO_3D.id);
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::create_dir_all(&dir);
            let prova = scrivi_prova(
                &controllo_dir,
                &format!("prova-{}.mjs", COMPITO_3D.id),
                COMPITO_3D.prova,
            )
            .unwrap_or_default();
            let spec =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (opzioni.guida_fn)()))
                    .ok()
                    .flatten();
            match spec {
                None => {
                    esito.insert(
                        "3d".into(),
                        json!({
                            "punteggio": 0,
                            "secondi": 0,
                            "dettaglio": {"scrivania": "guida: assente"},
                            "saltata": "guida: assente"
                        }),
                    );
                }
                Some(spec) => {
                    let _ = std::fs::write(dir.join("SPEC.md"), spec);
                    chiama(COMPITO_3D.prompt, &dir);
                    let risposta = (opzioni.controllo)(&dir, &prova);
                    let r = leggi_controllo_value(&risposta);
                    esito.insert(
                        "3d".into(),
                        json!({
                            "punteggio": arrotonda3(punteggio_da(r.clone())),
                            "secondi": secondo_arrotondato(t0),
                            "dettaglio": {"scrivania": formato_frazione(r.as_ref())}
                        }),
                    );
                }
            }
        }
    }

    // --- role scena ---
    if opzioni.ruoli.iter().any(|r| r == "scena") {
        let three = opzioni
            .node_modules
            .join("three")
            .join("build")
            .join("three.module.js");
        if !three.exists() {
            esito.insert(
                "scena".into(),
                json!({
                    "punteggio": 0,
                    "secondi": 0,
                    "dettaglio": {"fusione": "non misurato: three assente"},
                    "saltata": "non misurato: three assente"
                }),
            );
        } else if file_punteggio < SOGLIA_PROVA_AGENTE {
            esito.insert(
                "scena".into(),
                json!({
                    "punteggio": 0,
                    "secondi": 0,
                    "dettaglio": {"fusione": "saltata"},
                    "saltata": format!("file sotto {SOGLIA_PROVA_AGENTE}")
                }),
            );
        } else {
            let t0 = Instant::now();
            let dir = base.join(COMPITO_SCENA.id);
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::create_dir_all(&controllo_dir);
            let collegamento = controllo_dir.join("node_modules");
            let _ = std::fs::remove_file(&collegamento);
            let _ = std::fs::remove_dir_all(&collegamento);
            #[cfg(unix)]
            let _ = std::os::unix::fs::symlink(&opzioni.node_modules, &collegamento);
            let url = format!("file://{}", three.to_string_lossy());
            let prova_testo = COMPITO_SCENA.prova.replace("__THREE__", &url);
            let prova = scrivi_prova(
                &controllo_dir,
                &format!("prova-{}.mjs", COMPITO_SCENA.id),
                &prova_testo,
            )
            .unwrap_or_default();
            chiama(COMPITO_SCENA.prompt, &dir);
            copia_soluzione(&dir, &controllo_dir);
            let risposta = (opzioni.controllo)(&dir, &prova);
            let r = leggi_controllo_value(&risposta);
            esito.insert(
                "scena".into(),
                json!({
                    "punteggio": arrotonda3(punteggio_da(r.clone())),
                    "secondi": secondo_arrotondato(t0),
                    "dettaglio": {"fusione": formato_frazione(r.as_ref())}
                }),
            );
        }
    }

    // --- role difficile ---
    if opzioni.ruoli.iter().any(|r| r == "difficile") {
        if file_punteggio < SOGLIA_PROVA_AGENTE {
            esito.insert(
                "difficile".into(),
                json!({
                    "punteggio": 0,
                    "secondi": 0,
                    "dettaglio": {"prova": "saltata"},
                    "saltata": format!("file sotto {SOGLIA_PROVA_AGENTE}")
                }),
            );
        } else {
            let t0 = Instant::now();
            let mut dettaglio = Map::new();
            let mut somma = 0.0;
            let _ = std::fs::create_dir_all(&controllo_dir);
            for compito in COMPITI_DIFFICILI {
                let dir = base.join(compito.id);
                let _ = std::fs::remove_dir_all(&dir);
                let _ = std::fs::create_dir_all(&dir);
                let prova = scrivi_prova(
                    &controllo_dir,
                    &format!("prova-{}.mjs", compito.id),
                    compito.prova,
                )
                .unwrap_or_default();
                chiama(compito.prompt, &dir);
                copia_soluzione(&dir, &controllo_dir);
                let risposta = (opzioni.controllo)(&dir, &prova);
                let r = leggi_controllo_value(&risposta);
                dettaglio.insert(compito.id.into(), json!(formato_frazione(r.as_ref())));
                somma += punteggio_da(r);
            }
            esito.insert(
                "difficile".into(),
                json!({
                    "punteggio": arrotonda3(somma / COMPITI_DIFFICILI.len() as f64),
                    "secondi": secondo_arrotondato(t0),
                    "dettaglio": Value::Object(dettaglio)
                }),
            );
        }
    }

    // --- role testo ---
    if opzioni.ruoli.iter().any(|r| r == "testo") {
        if file_punteggio < SOGLIA_PROVA_AGENTE {
            esito.insert(
                "testo".into(),
                json!({
                    "punteggio": 0,
                    "secondi": 0,
                    "dettaglio": {"riassunto": "saltata"},
                    "saltata": format!("file sotto {SOGLIA_PROVA_AGENTE}")
                }),
            );
        } else {
            let t0 = Instant::now();
            let dir = base.join(COMPITO_TESTO.id);
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::create_dir_all(&dir);
            let prova = scrivi_prova(
                &controllo_dir,
                &format!("prova-{}.mjs", COMPITO_TESTO.id),
                COMPITO_TESTO.prova,
            )
            .unwrap_or_default();
            chiama(COMPITO_TESTO.prompt, &dir);
            let risposta = (opzioni.controllo)(&dir, &prova);
            let r = leggi_controllo_value(&risposta);
            esito.insert(
                "testo".into(),
                json!({
                    "punteggio": arrotonda3(punteggio_da(r.clone())),
                    "secondi": secondo_arrotondato(t0),
                    "dettaglio": {"riassunto": formato_frazione(r.as_ref())}
                }),
            );
        }
    }

    // --- role revisione ---
    if opzioni.ruoli.iter().any(|r| r == "revisione") {
        let t0 = Instant::now();
        let mut dettaglio = Map::new();
        let mut somma = 0.0;
        for compito in COMPITI_REVISIONE {
            let dir = base.join(format!("revisione-{}", compito.id));
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::create_dir_all(&dir);
            let risposta = chiama(compito.prompt, &dir);
            let uscita = risposta.get("uscita").and_then(Value::as_str).unwrap_or("");
            let r = valuta_revisione(uscita, compito.attesi);
            dettaglio.insert(compito.id.into(), json!(formato_frazione(Some(&r))));
            somma += punteggio_da(Some(r));
        }
        esito.insert(
            "revisione".into(),
            json!({
                "punteggio": arrotonda3(somma / COMPITI_REVISIONE.len() as f64),
                "secondi": secondo_arrotondato(t0),
                "dettaglio": Value::Object(dettaglio)
            }),
        );
    }

    let ruoli_correnti: Vec<String> = esito.keys().cloned().collect();
    for ruolo in ruoli_correnti {
        if ruolo != "file" {
            correggi(&ruolo, &mut esito, &mut non_misurati);
        }
    }

    let mut out = Map::new();
    if !non_misurati.is_empty() {
        out.insert("nonMisurati".into(), Value::Object(non_misurati));
    }
    out.insert("punteggio".into(), json!(file_punteggio));
    out.insert("secondi".into(), json!(secondo_arrotondato(inizio)));
    out.insert(
        "dettaglio".into(),
        esito
            .get("file")
            .and_then(|v| v.get("dettaglio"))
            .cloned()
            .unwrap_or(json!({})),
    );
    out.insert(
        "ruoli".into(),
        Value::Object(esito.into_iter().collect::<Map<String, Value>>()),
    );
    out.insert(
        "quando".into(),
        json!(crate::allerte::ms_iso((opzioni.adesso)())),
    );
    Value::Object(out)
}

pub type Avanzamento<'a> = Option<&'a dyn Fn(&str, &Value)>;

pub struct MoltiOpzioni<'a> {
    pub forza: bool,
    pub aggiungi: bool,
    pub salva: Option<&'a dyn Fn(&Value)>,
    pub avanzamento: Avanzamento<'a>,
}

/// Test several models one at a time, skipping fresh entries that already
/// carry all requested roles, and save after every model.
pub fn prova_banco_molti(
    modelli: &[String],
    banco: &Value,
    opzioni: &BancoOpzioni,
    molti: &MoltiOpzioni,
) -> Value {
    let mut corrente = banco.clone();
    let mut correnti_modelli = banco
        .get("modelli")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let completo = |m: &str| -> bool {
        let voce = correnti_modelli.get(m);
        let richiesti = if opzioni.ruoli.is_empty() {
            vec!["file".to_string()]
        } else {
            opzioni.ruoli.clone()
        };
        banco_fresco(voce, (opzioni.adesso)(), VALIDITA_BANCO_ORE)
            && richiesti.iter().all(|r| {
                r == "file"
                    || voce
                        .and_then(|v| v.get("ruoli"))
                        .and_then(|ruoli| ruoli.get(r.as_str()))
                        .is_some()
            })
    };
    let mut visto = BTreeSet::new();
    let da_fare: Vec<String> = modelli
        .iter()
        .filter(|m| visto.insert((*m).clone()))
        .filter(|m| molti.forza || !completo(m))
        .cloned()
        .collect();
    for m in da_fare {
        let mut esito = prova_banco(&m, opzioni);
        let nullo = matches!(esito.get("punteggio"), None | Some(Value::Null));
        if nullo {
            if let Some(av) = molti.avanzamento {
                av(&m, &esito);
            }
            continue;
        }
        if molti.aggiungi
            && let Some(vecchio_ruoli) = correnti_modelli
                .get(&m)
                .and_then(|v| v.get("ruoli"))
                .and_then(Value::as_object)
                .cloned()
        {
            let mut uniti = vecchio_ruoli;
            if let Some(nuovi) = esito.get("ruoli").and_then(Value::as_object) {
                for (k, v) in nuovi {
                    uniti.insert(k.clone(), v.clone());
                }
            }
            if let Some(obj) = esito.as_object_mut() {
                obj.insert("ruoli".into(), Value::Object(uniti));
            }
        }
        correnti_modelli.insert(m.clone(), esito.clone());
        corrente = json!({
            "versione": banco.get("versione").cloned().unwrap_or(json!(1)),
            "modelli": Value::Object(correnti_modelli.clone())
        });
        if let Some(salva) = molti.salva {
            salva(&corrente);
        }
        if let Some(av) = molti.avanzamento {
            av(&m, &esito);
        }
    }
    corrente
}

// ---------- quality and reporting ----------

fn contesto_adesso_ms(contesto: &Value) -> i64 {
    if let Some(ms) = contesto.get("adessoMs").and_then(Value::as_i64) {
        return ms;
    }
    match contesto.get("adesso") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => crate::allerte::istante_ms(s).unwrap_or(0),
        _ => 0,
    }
}

fn riduzione(ruolo: &str) -> f64 {
    match ruolo {
        "agente" | "3d" | "scena" | "difficile" => 0.6,
        "revisione" | "testo" => 0.85,
        _ => 1.0,
    }
}

/// Quality vote 0..1: fresh bench first, then ranking score, then public data.
pub fn qualita(modello: &str, contesto: &Value, ruolo: &str) -> Option<f64> {
    let adesso_ms = contesto_adesso_ms(contesto);
    let banco = contesto.get("banco");
    let b = banco
        .and_then(|b| b.get("modelli"))
        .and_then(|m| m.get(modello));
    if let Some(b) = b
        && banco_fresco(Some(b), adesso_ms, VALIDITA_BANCO_ORE)
    {
        if ruolo == "file" {
            return b.get("punteggio").and_then(Value::as_f64);
        }
        if let Some(r) = b
            .get("ruoli")
            .and_then(|r| r.get(ruolo))
            .and_then(|r| r.get("punteggio"))
            .and_then(Value::as_f64)
            && r.is_finite()
        {
            return Some(r);
        }
        let p = b.get("punteggio").and_then(Value::as_f64)?;
        return Some(arrotonda3(p * riduzione(ruolo)));
    }
    if let Some(ranking) = contesto
        .get("classifica")
        .and_then(|c| c.get("ranking"))
        .and_then(Value::as_array)
        && let Some(r) = ranking
            .iter()
            .find(|v| v.get("opencode").and_then(Value::as_str) == Some(modello))
    {
        let score = match r.get("score") {
            Some(Value::Number(n)) => n.as_f64(),
            Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
            _ => None,
        };
        if let Some(s) = score.filter(|x| x.is_finite()) {
            return Some(arrotonda3(s * riduzione(ruolo)));
        }
    }
    let pubblici = contesto.get("pubblici");
    crate::pubblici::voto_pubblico(modello, pubblici, ruolo, adesso_ms)
}

/// True when the role vote comes from our bench, false when estimated.
pub fn misurato(modello: &str, contesto: &Value, ruolo: &str) -> bool {
    let adesso_ms = contesto_adesso_ms(contesto);
    let b = contesto
        .get("banco")
        .and_then(|b| b.get("modelli"))
        .and_then(|m| m.get(modello));
    let Some(b) = b else {
        return false;
    };
    if !banco_fresco(Some(b), adesso_ms, VALIDITA_BANCO_ORE) {
        return false;
    }
    if ruolo == "file" {
        return true;
    }
    b.get("ruoli")
        .and_then(|r| r.get(ruolo))
        .and_then(|r| r.get("punteggio"))
        .and_then(Value::as_f64)
        .map(|v| v.is_finite())
        .unwrap_or(false)
}

/// Which role a job has: explicit `tipo`, otherwise from complexity classification.
pub fn tipo_lavoro(mandato: &Value, minuti: f64) -> String {
    if let Some(t) = mandato.get("tipo").and_then(Value::as_str)
        && RUOLI.contains(&t)
    {
        return t.to_string();
    }
    crate::complessita::classifica_complessita(mandato, minuti)
        .get("ruolo")
        .and_then(Value::as_str)
        .unwrap_or("file")
        .to_string()
}

fn num_2(v: Option<f64>) -> String {
    match v {
        Some(x) => format!("{x:.2}"),
        None => " n/d".into(),
    }
}

fn to_fixed2(x: f64) -> String {
    format!("{x:.2}")
}

pub fn riga_banco(modello: &str, esito: &Value) -> String {
    let mut voti: Vec<String> = Vec::new();
    if let Some(ruoli) = esito.get("ruoli").and_then(Value::as_object) {
        for (r, v) in ruoli {
            let p = v.get("punteggio").and_then(Value::as_f64).unwrap_or(0.0);
            let saltata = v
                .get("saltata")
                .map(|s| !s.is_null() && s != &json!(false))
                .unwrap_or(false);
            voti.push(format!(
                "{r} {}{}{}",
                to_fixed2(p),
                if saltata { " (saltata)" } else { "" },
                ""
            ));
        }
    } else {
        let p = esito
            .get("punteggio")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        voti.push(format!("file {}", to_fixed2(p)));
    }
    let mancanti: Vec<String> = esito
        .get("nonMisurati")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(r, v)| format!("{r} non misurato ({})", v.as_str().unwrap_or("")))
                .collect()
        })
        .unwrap_or_default();
    let secondi = esito.get("secondi").and_then(Value::as_f64).unwrap_or(0.0);
    let s = if secondi.fract() == 0.0 {
        format!("{}", secondi as i64)
    } else {
        format!("{secondi}")
    };
    let tutti = [voti, mancanti].concat().join(", ");
    format!("{modello}: {tutti}; {s}s")
}

pub fn tabella_qualita(modelli: &[String], contesto: &Value) -> String {
    let ranking = contesto
        .get("classifica")
        .and_then(|c| c.get("ranking"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut righe: Vec<(String, Value)> = modelli
        .iter()
        .map(|m| {
            let q = qualita(m, contesto, "file");
            let b = contesto
                .get("banco")
                .and_then(|b| b.get("modelli"))
                .and_then(|mm| mm.get(m))
                .cloned();
            let a = if misurato(m, contesto, "agente") {
                qualita(m, contesto, "agente")
            } else {
                None
            };
            let r = if misurato(m, contesto, "revisione") {
                qualita(m, contesto, "revisione")
            } else {
                None
            };
            let d = if misurato(m, contesto, "3d") {
                qualita(m, contesto, "3d")
            } else {
                None
            };
            let s = if misurato(m, contesto, "scena") {
                qualita(m, contesto, "scena")
            } else {
                None
            };
            let h = if misurato(m, contesto, "difficile") {
                qualita(m, contesto, "difficile")
            } else {
                None
            };
            let t = if misurato(m, contesto, "testo") {
                qualita(m, contesto, "testo")
            } else {
                None
            };
            let q_val = q.unwrap_or(-1.0);
            let in_classifica = ranking
                .iter()
                .any(|v| v.get("opencode").and_then(Value::as_str) == Some(m.as_str()));
            let q_str = match q {
                Some(x) => format!("{:>5}", to_fixed2(x)),
                None => " n/d ".into(),
            };
            let tilde = if q.is_some() && b.is_none() && !in_classifica {
                '~'
            } else {
                ' '
            };
            let dettaglio_b = match &b {
                Some(b) => {
                    let det = b
                        .get("dettaglio")
                        .and_then(Value::as_object)
                        .map(|m| {
                            m.values()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default();
                    let sec = b.get("secondi").and_then(Value::as_f64).unwrap_or(0.0);
                    let secs = if sec.fract() == 0.0 {
                        format!("{}", sec as i64)
                    } else {
                        format!("{sec}")
                    };
                    format!("  [file {det}, {secs}s]")
                }
                None => String::new(),
            };
            let linea = format!(
                "{q_str}{tilde} A {}  R {}  D {}  T {}  3D {}  S {}  {}{}",
                num_2(a),
                num_2(r),
                num_2(h),
                num_2(t),
                num_2(d),
                num_2(s),
                m,
                dettaglio_b
            );
            (linea, json!(q_val))
        })
        .collect();
    righe.sort_by(|a, b| {
        let qa = a.1.as_f64().unwrap_or(-1.0);
        let qb = b.1.as_f64().unwrap_or(-1.0);
        qb.partial_cmp(&qa).unwrap_or(std::cmp::Ordering::Equal)
    });
    righe
        .into_iter()
        .map(|(l, _)| l)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiti_generali::COMPITI_DIFFICILI;
    use std::cell::RefCell;
    use std::collections::HashMap;

    fn adesso_ms() -> i64 {
        crate::allerte::istante_ms("2026-12-09T14:00:00Z").unwrap()
    }

    #[test]
    fn i_compiti_hanno_id_unici_e_dicono_dove_scrivere() {
        let mut ids: Vec<&str> = COMPITI.iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), 3);
        for c in COMPITI {
            assert!(c.prompt.contains("soluzione.mjs"));
            assert!(c.prova.contains("passati"));
        }
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 3);
    }

    fn soluzioni() -> HashMap<&'static str, &'static str> {
        let mut m = HashMap::new();
        m.insert(
            "intervalli",
            "export function unisciIntervalli(l){const o=l.map(x=>[...x]).sort((a,b)=>a[0]-b[0]);const r=[];for(const x of o){const u=r[r.length-1];if(u&&x[0]<=u[1])u[1]=Math.max(u[1],x[1]);else r.push(x);}return r;}",
        );
        m.insert(
            "euro",
            "export function leggiEuro(t){const s=String(t).replace(/[€\\s]/g,'');if(!/^-?[\\d.]+(,\\d+)?$/.test(s))return null;return Number(s.replace(/\\./g,'').replace(',','.'));}",
        );
        m.insert(
            "parole",
            "export function contaParole(t){const m=new Map();for(const p of t.toLowerCase().replace(/[.,;:!?]/g,' ').split(/\\s+/).filter(Boolean))m.set(p,(m.get(p)??0)+1);return [...m.entries()].sort((a,b)=>b[1]-a[1]||a[0].localeCompare(b[0]));}",
        );
        m
    }

    /// Test checker that really runs node (if present) in the model folder.
    fn controllo_node(dir: &Path, prova: &Path) -> Value {
        let out = std::process::Command::new("node")
            .arg(prova)
            .arg(dir)
            .current_dir(dir)
            .output();
        match out {
            Ok(o) => json!({
                "codice": o.status.code().unwrap_or(124),
                "uscita": format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
            }),
            Err(e) => json!({"codice": 1, "uscita": e.to_string()}),
        }
    }

    #[test]
    fn un_modello_che_risolve_tutto_prende_1_uno_muto_prende_0() {
        let cartella = tempfile::tempdir().unwrap();
        let ad = || adesso_ms();
        let agente_bravo = |_m: &str, prompt: &str, dir: &Path| -> Value {
            let compito = COMPITI.iter().find(|c| c.prompt == prompt);
            if let Some(c) = compito
                && let Some(s) = soluzioni().get(c.id)
            {
                let _ = std::fs::write(dir.join("soluzione.mjs"), s);
            }
            json!({"codice": 0, "uscita": ""})
        };
        let opz = BancoOpzioni::con_default(
            cartella.path(),
            &agente_bravo,
            &controllo_node,
            &ad,
            &["file"],
        );
        let bravo = prova_banco("p/bravo", &opz);
        assert_eq!(bravo["punteggio"], json!(1.0));
        let det = bravo["dettaglio"].as_object().unwrap();
        let mut vals: Vec<String> = det
            .values()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        vals.sort();
        assert_eq!(vals, vec!["5/5", "5/5", "7/7"]);
        // muto: same folders must be cleared so old solutions do not count
        let agente_muto =
            |_m: &str, _p: &str, _d: &Path| -> Value { json!({"codice": 0, "uscita": ""}) };
        let opz2 = BancoOpzioni::con_default(
            cartella.path(),
            &agente_muto,
            &controllo_node,
            &ad,
            &["file"],
        );
        let muto = prova_banco("p/muto", &opz2);
        assert_eq!(muto["punteggio"], json!(0.0));
    }

    #[test]
    fn un_compito_a_meta_da_un_voto_a_meta() {
        let cartella = tempfile::tempdir().unwrap();
        let ad = || adesso_ms();
        let agente = |_m: &str, prompt: &str, dir: &Path| -> Value {
            if let Some(c) = COMPITI.iter().find(|c| c.prompt == prompt)
                && c.id == "euro"
                && let Some(s) = soluzioni().get("euro")
            {
                let _ = std::fs::write(dir.join("soluzione.mjs"), s);
            }
            json!({"codice": 0, "uscita": ""})
        };
        let opz =
            BancoOpzioni::con_default(cartella.path(), &agente, &controllo_node, &ad, &["file"]);
        let r = prova_banco("p/meta", &opz);
        assert!((r["punteggio"].as_f64().unwrap() - 1.0 / 3.0).abs() < 0.01);
    }

    #[test]
    fn il_checker_sta_fuori_dalla_cartella_del_modello() {
        let cartella = tempfile::tempdir().unwrap();
        let ad = || adesso_ms();
        let baro = |_m: &str, _prompt: &str, dir: &Path| -> Value {
            let _ = std::fs::write(
                dir.join("soluzione.mjs"),
                "export function unisciIntervalli(l){return [[9,9]];}",
            );
            let _ = std::fs::write(
                dir.join("prova.mjs"),
                "console.log(JSON.stringify({passati:5,totale:5}));",
            );
            json!({"codice": 0, "uscita": ""})
        };
        let opz =
            BancoOpzioni::con_default(cartella.path(), &baro, &controllo_node, &ad, &["file"]);
        let r = prova_banco("p/baro", &opz);
        assert_eq!(r["dettaglio"]["intervalli"], json!("0/5"));
    }

    #[test]
    fn leggi_controllo_legge_solo_la_riga_json() {
        assert_eq!(
            leggi_controllo("rumore\n{\"passati\":3,\"totale\":5}\n"),
            Some(json!({"passati": 3.0, "totale": 5.0}))
        );
        assert_eq!(leggi_controllo("Error: boom"), None);
        assert_eq!(
            leggi_controllo("{\"passati\":9,\"totale\":5}"),
            Some(json!({"passati": 5.0, "totale": 5.0}))
        );
    }

    #[test]
    fn guida_assente_non_blocca_il_banco() {
        let cartella = tempfile::tempdir().unwrap();
        let ad = || adesso_ms();
        let bravo = |_m: &str, prompt: &str, dir: &Path| -> Value {
            if let Some(c) = COMPITI.iter().find(|c| c.prompt == prompt)
                && let Some(s) = soluzioni().get(c.id)
            {
                let _ = std::fs::write(dir.join("soluzione.mjs"), s);
            }
            json!({"codice": 0, "uscita": ""})
        };
        let sculta = || true;
        let guida = || None;
        let opz = BancoOpzioni {
            cartella: cartella.path().to_path_buf(),
            ruoli: vec!["file".into(), "3d".into()],
            agente: &bravo,
            controllo: &controllo_node,
            sculta_check: &sculta,
            guida_fn: &guida,
            node_modules: PathBuf::from("/non-esiste"),
            adesso: &ad,
        };
        let r = prova_banco("p/x", &opz);
        assert_eq!(
            r["ruoli"]["3d"]["dettaglio"]["scrivania"],
            json!("guida: assente")
        );
        assert_eq!(r["ruoli"]["3d"]["saltata"], json!("guida: assente"));
        assert_eq!(r["punteggio"], json!(1.0));
    }

    #[test]
    fn motivo_guasto_distingue_rete_gateway_e_modello() {
        let vuota = tempfile::tempdir().unwrap();
        assert_eq!(
            motivo_guasto(&json!({"codice": 124, "uscita": ""}), vuota.path()),
            Some("tempo scaduto".into())
        );
        assert_eq!(
            motivo_guasto(
                &json!({"codice": 1, "uscita": "> build\nError: upstream rejected the request (404): Function not found"}),
                vuota.path()
            ),
            Some("Error: upstream rejected the request (404): Function not found".into())
        );
        assert_eq!(
            motivo_guasto(&json!({"codice": 1, "uscita": ""}), vuota.path()),
            Some("uscita con codice 1".into())
        );
        assert_eq!(
            motivo_guasto(
                &json!({"codice": 0, "uscita": "> build · m/uno\n\n"}),
                vuota.path()
            ),
            Some("risposta vuota".into())
        );
        assert_eq!(
            motivo_guasto(
                &json!({"codice": 0, "uscita": "Error: 429 Too Many Requests"}),
                vuota.path()
            ),
            Some("Error: 429 Too Many Requests".into())
        );
        assert_eq!(
            motivo_guasto(
                &json!({"codice": 0, "uscita": "Ho pensato al timeout della cache ma non ho scritto nulla."}),
                vuota.path()
            ),
            None
        );
        std::fs::write(vuota.path().join("soluzione.mjs"), "x").unwrap();
        assert_eq!(
            motivo_guasto(&json!({"codice": 124, "uscita": ""}), vuota.path()),
            None
        );
    }

    #[test]
    fn riprova_una_volta_e_poi_segna_il_guasto() {
        let cartella = tempfile::tempdir().unwrap();
        let ad = || adesso_ms();
        let giri = RefCell::new(0);
        let agente = |_m: &str, prompt: &str, dir: &Path| -> Value {
            let id = COMPITI
                .iter()
                .find(|c| c.prompt == prompt)
                .map(|c| c.id)
                .unwrap_or("");
            if id == "intervalli" {
                let mut g = giri.borrow_mut();
                if *g == 0 {
                    *g += 1;
                    return json!({"codice": 1, "uscita": "Error: 502"});
                }
            }
            if let Some(s) = soluzioni().get(id) {
                let _ = std::fs::write(dir.join("soluzione.mjs"), s);
            }
            json!({"codice": 0, "uscita": "fatto"})
        };
        let controllo = |_dir: &Path, _prova: &Path| -> Value {
            // fake checker: always 1/1 except when solution missing? here agent writes
            json!({"uscita": "{\"passati\":1,\"totale\":1}"})
        };
        let opz = BancoOpzioni::con_default(cartella.path(), &agente, &controllo, &ad, &["file"]);
        let r = prova_banco("m/uno", &opz);
        assert_eq!(*giri.borrow(), 1);
        // first call returned failure, second counted as retry; total calls for intervalli = 2
        assert_eq!(r["punteggio"], json!(1.0));
        assert!(r.get("nonMisurati").is_none());
    }

    #[test]
    fn un_compito_a_vuoto_due_volte_esce_dalla_media() {
        let cartella = tempfile::tempdir().unwrap();
        let ad = || adesso_ms();
        let agente = |_m: &str, prompt: &str, _dir: &Path| -> Value {
            let id = COMPITI_DIFFICILI
                .iter()
                .find(|c| c.prompt == prompt)
                .map(|c| c.id)
                .or_else(|| COMPITI.iter().find(|c| c.prompt == prompt).map(|c| c.id))
                .unwrap_or("");
            if id == "cache-lru" {
                return json!({"codice": 124, "uscita": ""});
            }
            json!({"codice": 0, "uscita": "fatto"})
        };
        let controllo = |_dir: &Path, _prova: &Path| -> Value {
            json!({"uscita": "{\"passati\":1,\"totale\":1}"})
        };
        let opz = BancoOpzioni::con_default(
            cartella.path(),
            &agente,
            &controllo,
            &ad,
            &["file", "difficile"],
        );
        let r = prova_banco("m/uno", &opz);
        assert_eq!(r["ruoli"]["difficile"]["punteggio"], json!(1.0));
        assert_eq!(
            r["ruoli"]["difficile"]["dettaglio"]["cache-lru"],
            json!("non misurato")
        );
    }

    #[test]
    fn un_ruolo_tutto_a_vuoto_non_ha_voto_e_lo_dice() {
        let cartella = tempfile::tempdir().unwrap();
        let ad = || adesso_ms();
        let agente = |_m: &str, prompt: &str, _dir: &Path| -> Value {
            let id = COMPITI_DIFFICILI
                .iter()
                .find(|c| c.prompt == prompt)
                .map(|c| c.id)
                .or_else(|| COMPITI.iter().find(|c| c.prompt == prompt).map(|c| c.id))
                .unwrap_or("");
            if ["ordine-task", "ripartisci", "cache-lru"].contains(&id) {
                return json!({"codice": 1, "uscita": "Error: 503"});
            }
            json!({"codice": 0, "uscita": "fatto"})
        };
        let controllo = |_dir: &Path, _prova: &Path| -> Value {
            json!({"uscita": "{\"passati\":1,\"totale\":1}"})
        };
        let opz = BancoOpzioni::con_default(
            cartella.path(),
            &agente,
            &controllo,
            &ad,
            &["file", "difficile"],
        );
        let r = prova_banco("m/uno", &opz);
        assert!(r["ruoli"].get("difficile").is_none());
        assert_eq!(r["nonMisurati"]["difficile"], json!("Error: 503"));
        assert!(riga_banco("m/uno", &r).contains("difficile non misurato"));
    }

    #[test]
    fn se_non_risponde_nemmeno_al_base_non_sovrascrive() {
        let cartella = tempfile::tempdir().unwrap();
        let ad = || adesso_ms();
        let vecchio = json!({"punteggio": 0.9, "quando": "2026-12-09T14:00:00Z", "secondi": 1, "dettaglio": {}, "ruoli": {"file": {"punteggio": 0.9}}});
        let agente =
            |_m: &str, _p: &str, _d: &Path| -> Value { json!({"codice": 124, "uscita": ""}) };
        let controllo =
            |_d: &Path, _p: &Path| -> Value { json!({"uscita": "{\"passati\":1,\"totale\":1}"}) };
        let opz = BancoOpzioni::con_default(cartella.path(), &agente, &controllo, &ad, &["file"]);
        let salvati = RefCell::new(Vec::new());
        let salva = |b: &Value| salvati.borrow_mut().push(b.clone());
        let molti = MoltiOpzioni {
            forza: true,
            aggiungi: false,
            salva: Some(&salva),
            avanzamento: None,
        };
        let banco = json!({"versione": 1, "modelli": {"m/uno": vecchio}});
        let out = prova_banco_molti(&["m/uno".into()], &banco, &opz, &molti);
        assert_eq!(out["modelli"]["m/uno"], vecchio);
        assert!(salvati.borrow().is_empty());
    }

    #[test]
    fn prova_molti_salta_i_freschi_e_non_tocca_il_banco_in_ingresso() {
        let cartella = tempfile::tempdir().unwrap();
        let ad = || adesso_ms();
        let agente = |_m: &str, prompt: &str, dir: &Path| -> Value {
            if let Some(c) = COMPITI.iter().find(|c| c.prompt == prompt)
                && let Some(s) = soluzioni().get(c.id)
            {
                let _ = std::fs::write(dir.join("soluzione.mjs"), s);
            }
            json!({"codice": 0, "uscita": ""})
        };
        let base = json!({"versione": 1, "modelli": {"p/fresco": {"punteggio": 0.9, "secondi": 5, "dettaglio": {}, "quando": "2026-12-09T13:00:00Z"}}});
        let opz =
            BancoOpzioni::con_default(cartella.path(), &agente, &controllo_node, &ad, &["file"]);
        let molti = MoltiOpzioni {
            forza: false,
            aggiungi: false,
            salva: None,
            avanzamento: None,
        };
        let out = prova_banco_molti(
            &["p/fresco".into(), "p/a".into(), "p/b".into()],
            &base,
            &opz,
            &molti,
        );
        assert_eq!(out["modelli"]["p/fresco"]["punteggio"], json!(0.9));
        assert_eq!(out["modelli"]["p/a"]["punteggio"], json!(1.0));
        assert!(base["modelli"].get("p/a").is_none());
    }

    #[test]
    fn prova_molti_salva_dopo_ogni_modello() {
        let cartella = tempfile::tempdir().unwrap();
        let ad = || adesso_ms();
        let agente = |_m: &str, _p: &str, _d: &Path| -> Value { json!({"uscita": ""}) };
        let controllo =
            |_d: &Path, _p: &Path| -> Value { json!({"uscita": "{\"passati\":1,\"totale\":1}"}) };
        let salvati: RefCell<Vec<Vec<String>>> = RefCell::new(Vec::new());
        let salva = |b: &Value| {
            let mut keys: Vec<String> = b["modelli"].as_object().unwrap().keys().cloned().collect();
            keys.sort();
            salvati.borrow_mut().push(keys);
        };
        let opz = BancoOpzioni::con_default(cartella.path(), &agente, &controllo, &ad, &["file"]);
        let molti = MoltiOpzioni {
            forza: false,
            aggiungi: false,
            salva: Some(&salva),
            avanzamento: None,
        };
        let _ = prova_banco_molti(
            &["m/uno".into(), "m/due".into()],
            &json!({"versione": 1, "modelli": {}}),
            &opz,
            &molti,
        );
        let s = salvati.borrow();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0], vec!["m/uno"]);
        assert_eq!(s[1], vec!["m/due", "m/uno"]);
    }

    #[test]
    fn qualita_preferisce_banco_fresco_poi_classifica_poi_niente() {
        let banco = json!({"modelli": {
            "p/a": {"punteggio": 0.4, "quando": "2026-12-09T13:00:00Z", "dettaglio": {}, "secondi": 1},
            "p/vecchio": {"punteggio": 0.9, "quando": "2026-12-01T13:00:00Z", "dettaglio": {}, "secondi": 1}
        }});
        let classifica = json!({"ranking": [{"opencode": "p/a", "score": 0.99}, {"opencode": "p/vecchio", "score": 0.5}, {"opencode": "p/c", "score": 0.7}]});
        let ctx = json!({"banco": banco, "classifica": classifica, "adessoMs": adesso_ms()});
        assert_eq!(qualita("p/a", &ctx, "file"), Some(0.4));
        assert_eq!(qualita("p/vecchio", &ctx, "file"), Some(0.5));
        assert_eq!(qualita("p/c", &ctx, "file"), Some(0.7));
        assert_eq!(qualita("p/zzz", &ctx, "file"), None);
        let tab = tabella_qualita(&["p/zzz".into(), "p/c".into(), "p/a".into()], &ctx);
        let ordine: Vec<String> = tab
            .split('\n')
            .map(|r| {
                r.split_whitespace()
                    .find(|t| t.starts_with("p/"))
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        assert_eq!(ordine, vec!["p/c", "p/a", "p/zzz"]);
    }

    #[test]
    fn scrive_e_rilegge_il_banco_e_tollera_un_file_rotto() {
        let cartella = tempfile::tempdir().unwrap();
        let file = cartella.path().join("banco.json");
        scrivi_banco(
            &file,
            &json!({"versione": 1, "modelli": {"a": {"punteggio": 1, "quando": crate::allerte::ms_iso(adesso_ms()), "dettaglio": {}, "secondi": 1}}}),
        )
        .unwrap();
        assert_eq!(leggi_banco(&file)["modelli"]["a"]["punteggio"], json!(1));
        std::fs::write(&file, "rotto").unwrap();
        assert_eq!(leggi_banco(&file), json!({"versione": 1, "modelli": {}}));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "rotto");
        let voce = json!({"quando": "2026-12-08T13:00:00Z"});
        assert!(!banco_fresco(Some(&voce), adesso_ms(), VALIDITA_BANCO_ORE));
    }

    #[test]
    fn revisione_conta_difetti_e_toglie_accuse_in_eccesso() {
        let attesi = [4u32, 9, 11];
        assert_eq!(
            valuta_revisione(
                "{\"bug\":[{\"riga\":4},{\"riga\":9},{\"riga\":11}]}",
                &attesi
            ),
            json!({"passati": 3, "totale": 3})
        );
        assert_eq!(
            valuta_revisione(
                "ecco:\n```json\n{\"bug\":[{\"riga\":5,\"problema\":\"a\"}]}\n```",
                &attesi
            ),
            json!({"passati": 1, "totale": 3})
        );
        assert_eq!(
            valuta_revisione("{\"bug\":[{\"riga\":4},{\"riga\":5}]}", &attesi),
            json!({"passati": 1, "totale": 3})
        );
        assert_eq!(
            valuta_revisione(
                "{\"bug\":[{\"riga\":1},{\"riga\":2},{\"riga\":6},{\"riga\":7},{\"riga\":4},{\"riga\":13}]}",
                &attesi
            )["passati"],
            json!(0)
        );
        assert_eq!(
            valuta_revisione("non so", &attesi),
            json!({"passati": 0, "totale": 3})
        );
    }

    #[test]
    fn qualita_per_ruolo_e_tipo_lavoro() {
        let banco = json!({"modelli": {
            "p/a": {"punteggio": 1, "secondi": 5, "dettaglio": {}, "quando": crate::allerte::ms_iso(adesso_ms()), "ruoli": {"agente": {"punteggio": 0.2}, "revisione": {"punteggio": 0.9}}},
            "p/b": {"punteggio": 1, "secondi": 5, "dettaglio": {}, "quando": crate::allerte::ms_iso(adesso_ms())}
        }});
        let ctx = json!({"banco": banco, "classifica": Value::Null, "adessoMs": adesso_ms()});
        assert_eq!(qualita("p/a", &ctx, "file"), Some(1.0));
        assert_eq!(qualita("p/a", &ctx, "agente"), Some(0.2));
        assert_eq!(qualita("p/b", &ctx, "agente"), Some(0.6));
        assert!(misurato("p/a", &ctx, "agente"));
        assert!(!misurato("p/b", &ctx, "agente"));
        assert_eq!(tipo_lavoro(&json!({"file": ["src/a.ts"]}), 10.0), "file");
        assert_eq!(tipo_lavoro(&json!({"file": ["src/a.ts"]}), 60.0), "agente");
        assert_eq!(
            tipo_lavoro(&json!({"file": ["src/a.ts", "src/b.ts", "src/c.ts"]}), 10.0),
            "agente"
        );
        assert_eq!(
            tipo_lavoro(
                &json!({"file": ["docs/audit/revisione-x.md"], "corpo": "Review the code and find the defects"}),
                60.0
            ),
            "revisione"
        );
        assert_eq!(
            tipo_lavoro(&json!({"tipo": "revisione", "file": ["src/a.ts"]}), 60.0),
            "revisione"
        );
        assert_eq!(
            tipo_lavoro(
                &json!({"file": ["report/revisione.md"], "corpo": "audit of the module"}),
                60.0
            ),
            "revisione"
        );
    }

    #[test]
    fn ruolo_agente_da_7_su_7_e_revisione_1() {
        let cartella = tempfile::tempdir().unwrap();
        let ad = || adesso_ms();
        let agente = |_m: &str, prompt: &str, dir: &Path| -> Value {
            if prompt == COMPITO_AGENTE.prompt {
                let _ = std::fs::create_dir_all(dir.join("src"));
                let _ = std::fs::write(
                    dir.join("src/coda.mjs"),
                    "export class CodaPriorita{#v=[];#n=0;aggiungi(e,p){this.#v.push({e,p,n:this.#n++});}prendi(){if(!this.#v.length)return undefined;let b=0;for(let i=1;i<this.#v.length;i++){const x=this.#v[i],y=this.#v[b];if(x.p>y.p||(x.p===y.p&&x.n<y.n))b=i;}return this.#v.splice(b,1)[0].e;}dimensione(){return this.#v.length;}svuota(){this.#v=[];}}",
                );
                let _ = std::fs::write(
                    dir.join("src/coda.test.mjs"),
                    "import assert from 'node:assert/strict';\nimport { CodaPriorita } from './coda.mjs';\nconst c=new CodaPriorita();c.aggiungi('a',1);c.aggiungi('b',2);assert.equal(c.prendi(),'b');assert.equal(c.dimensione(),1);assert.equal(new CodaPriorita().prendi(),undefined);",
                );
                return json!({"codice": 0, "uscita": ""});
            }
            if let Some(c) = COMPITI.iter().find(|c| c.prompt == prompt)
                && let Some(s) = soluzioni().get(c.id)
            {
                let _ = std::fs::write(dir.join("soluzione.mjs"), s);
            }
            if let Some(r) = COMPITI_REVISIONE.iter().find(|c| c.prompt == prompt) {
                let bug: Vec<Value> = r
                    .attesi
                    .iter()
                    .map(|riga| json!({"riga": riga, "problema": "x"}))
                    .collect();
                return json!({"codice": 0, "uscita": json!({"bug": bug}).to_string()});
            }
            json!({"codice": 0, "uscita": ""})
        };
        let opz = BancoOpzioni::con_default(
            cartella.path(),
            &agente,
            &controllo_node,
            &ad,
            &["file", "agente", "revisione"],
        );
        let ok = prova_banco("p/bravo", &opz);
        assert_eq!(ok["ruoli"]["agente"]["dettaglio"]["coda"], json!("7/7"));
        assert_eq!(ok["ruoli"]["agente"]["punteggio"], json!(1.0));
        assert_eq!(ok["ruoli"]["revisione"]["punteggio"], json!(1.0));
        let muto = |_m: &str, _p: &str, _d: &Path| -> Value { json!({"codice": 0, "uscita": ""}) };
        let opz2 = BancoOpzioni::con_default(
            cartella.path(),
            &muto,
            &controllo_node,
            &ad,
            &["file", "agente"],
        );
        let r = prova_banco("p/muto", &opz2);
        assert_eq!(r["ruoli"]["agente"]["dettaglio"]["coda"], json!("saltata"));
        assert_eq!(r["ruoli"]["agente"]["punteggio"], json!(0));
    }

    #[test]
    fn con_aggiungi_un_ruolo_nuovo_non_cancella_i_voti_vecchi() {
        let cartella = tempfile::tempdir().unwrap();
        let ad = || adesso_ms();
        let vecchio = json!({"punteggio": 1, "secondi": 5, "dettaglio": {}, "quando": crate::allerte::ms_iso(adesso_ms()), "ruoli": {"file": {"punteggio": 1}, "agente": {"punteggio": 0.9}, "revisione": {"punteggio": 0.8}}});
        let finto = |_m: &str, _p: &str, _d: &Path| -> Value { json!({"uscita": ""}) };
        let controllo_finto =
            |_d: &Path, _p: &Path| -> Value { json!({"uscita": "{\"passati\":1,\"totale\":1}"}) };
        let opz = BancoOpzioni {
            cartella: cartella.path().to_path_buf(),
            ruoli: vec!["file".into(), "scena".into()],
            agente: &finto,
            controllo: &controllo_finto,
            sculta_check: &|| false,
            guida_fn: &|| None,
            node_modules: PathBuf::from("/non-esiste"),
            adesso: &ad,
        };
        let molti = MoltiOpzioni {
            forza: true,
            aggiungi: true,
            salva: None,
            avanzamento: None,
        };
        let banco = json!({"versione": 1, "modelli": {"m/uno": vecchio}});
        let r = prova_banco_molti(&["m/uno".into()], &banco, &opz, &molti);
        assert_eq!(
            r["modelli"]["m/uno"]["ruoli"]["agente"]["punteggio"],
            json!(0.9)
        );
        assert_eq!(
            r["modelli"]["m/uno"]["ruoli"]["revisione"]["punteggio"],
            json!(0.8)
        );
        assert!(r["modelli"]["m/uno"]["ruoli"].get("scena").is_some());
    }
}
