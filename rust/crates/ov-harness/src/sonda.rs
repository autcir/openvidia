//! Native port of the pure TeamSwarm probe module (`sonda.mjs`):
//! screen classification, probe freshness, availability, probe file and
//! provider tables. Process execution stays with the caller.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::provider::{fmt_iso_ms, leggi_ripartenza, parse_iso_ms};

pub const VALIDITA_SONDA_MINUTI: i64 = 60;
pub const VALIDITA_OCCUPATO_MINUTI: i64 = 10;
pub const VALIDITA_ASSENTE_GIORNI: i64 = 7;
pub const ATTESA_LIMITE_SENZA_ORARIO_MINUTI: i64 = 60;
pub const FRASE: &str = "Rispondi solo con la parola: pronto";

const NON_DI_CHAT: [&str; 22] = [
    "embed",
    "rerank",
    "safety",
    "guard",
    "content-safety",
    "nvclip",
    "detector",
    "gliner",
    "pii",
    "translate",
    "topic-control",
    "decider",
    "decisions",
    "/clef:free",
    "ising",
    "cosmos",
    "starcoder",
    "nemoretriever",
    "parakeet",
    "whisper",
    "tts",
    "asr",
];

/// Models that do not chat (embeddings, guards, translators, audio) are
/// neither probed nor used.
pub fn modello_di_chat(nome: &str) -> bool {
    let bassa = nome.to_ascii_lowercase();
    !NON_DI_CHAT.iter().any(|parola| bassa.contains(parola))
}

/// Reads every `provider/modello` declared in OpenCode's config file.
pub fn modelli_configurati(percorso: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(percorso) else {
        return Vec::new();
    };
    let Ok(config) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let mut fuori = Vec::new();
    if let Some(provider) = config.get("provider").and_then(Value::as_object) {
        for (fornitore, voce) in provider {
            if let Some(models) = voce.get("models").and_then(Value::as_object) {
                for nome in models.keys() {
                    fuori.push(format!("{fornitore}/{nome}"));
                }
            }
        }
    }
    fuori
}

/// Classifies a probe error: `occupato` for a transient limit, `rotto` for a real fault.
pub fn classifica_errore_sonda(errore: &str) -> &'static str {
    let t = errore.to_ascii_lowercase();
    let transitori = [
        "at capacity",
        "no available capacity",
        "allowance is used up",
        "rate limit",
        "too many requests",
        "429",
        "timeout",
        "timed out",
        "temporar",
        "daily limit",
        "daily free limit",
        "free limit",
        "free usage limit",
        "usage limit",
        "limit reached",
        "quota",
        "resets at",
        "reset at",
        "exhausted",
        "try again in",
        "retry-after",
        "retry after",
        "no first byte",
        "degraded",
        "codice 124",
    ];
    if transitori.iter().any(|p| t.contains(p)) {
        return "occupato";
    }
    for code in ["502", "503", "504"] {
        if contains_word(&t, code) {
            return "occupato";
        }
    }
    "rotto"
}

fn contains_word(text: &str, word: &str) -> bool {
    let bytes = text.as_bytes();
    let mut from = 0usize;
    while let Some(rel) = text[from..].find(word) {
        let start = from + rel;
        let end = start + word.len();
        let before_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let after_ok = end >= bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        from = start + 1;
    }
    false
}

/// A definitive failure: a retired model (410) or a function id the account no longer has.
pub fn errore_definitivo(errore: &str) -> bool {
    let lower = errore.to_ascii_lowercase();
    if contains_word(&lower, "410") {
        return true;
    }
    if lower.contains("end of life") || lower.contains("no longer available") {
        return true;
    }
    if let Some(pos) = lower.find("function '")
        && let Some(end) = lower[pos..].find("': not found")
    {
        let _ = end;
        return true;
    }
    false
}

/// Models whose last probe failed with a definitive error, sorted.
pub fn modelli_morti(sonda: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(modelli) = sonda.get("modelli").and_then(Value::as_object) {
        for (nome, voce) in modelli {
            let ok = voce.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let errore = voce.get("errore").and_then(Value::as_str).unwrap_or("");
            if !ok && errore_definitivo(errore) {
                out.push(nome.clone());
            }
        }
    }
    out.sort();
    out
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '\u{1b}' && i + 1 < chars.len() && chars[i + 1] == '[' {
            i += 2;
            while i < chars.len() && !chars[i].is_ascii_alphabetic() {
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

pub struct EsitoProva {
    pub ok: bool,
    pub errore: String,
}

/// Probe result: successful only when the process exits well and the last
/// useful line is exactly `pronto`.
pub fn leggi_prova(codice: i32, uscita: &str) -> EsitoProva {
    let testo = uscita;
    let bassa = testo.to_ascii_lowercase();
    let pulita = strip_ansi(testo);
    let righe_pulite: Vec<&str> = pulita
        .split('\n')
        .map(|r| r.trim())
        .filter(|r| !r.is_empty() && !r.starts_with("> ") && *r != ">")
        .collect();
    let ultima = righe_pulite
        .last()
        .map(|r| r.to_ascii_lowercase())
        .unwrap_or_default();
    let ha_frase = bassa.contains(&FRASE.to_ascii_lowercase());
    if codice == 0 && ultima == "pronto" && !ha_frase && !bassa.contains("error:") {
        return EsitoProva {
            ok: true,
            errore: String::new(),
        };
    }
    let riga = testo
        .split('\n')
        .map(|r| strip_ansi(r).trim().to_string())
        .rev()
        .find(|r| {
            let l = r.to_ascii_lowercase();
            l.contains("error")
                || l.contains("unavailable")
                || l.contains("invalid")
                || l.contains("rejected")
                || l.contains("capacity")
                || l.contains("limit")
                || l.contains("429")
                || l.contains("500")
                || l.contains("502")
                || l.contains("503")
                || l.contains("504")
        });
    let errore = match riga {
        Some(r) => r,
        None => {
            if codice == 0 {
                "nessuna risposta".to_string()
            } else {
                format!("uscito con codice {codice}")
            }
        }
    };
    EsitoProva {
        ok: false,
        errore: errore.chars().take(240).collect(),
    }
}

/// Whether a probe entry is still fresh at `adesso` (epoch millis).
pub fn sonda_fresca(voce: Option<&Value>, adesso_ms: i64) -> bool {
    let Some(voce) = voce else { return false };
    let Some(quando) = voce
        .get("quando")
        .and_then(Value::as_str)
        .and_then(parse_iso_ms)
    else {
        return false;
    };
    let ok = voce.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let tipo = voce.get("tipo").and_then(Value::as_str).unwrap_or("");
    if !ok && tipo == "occupato" {
        let limite = voce
            .get("riprovaDopo")
            .and_then(Value::as_str)
            .and_then(parse_iso_ms)
            .unwrap_or(quando + VALIDITA_OCCUPATO_MINUTI * 60_000);
        return adesso_ms < limite && adesso_ms >= quando - 60_000;
    }
    adesso_ms - quando < VALIDITA_SONDA_MINUTI * 60_000 && adesso_ms >= quando - 60_000
}

fn modello_assente(errore: &str) -> bool {
    let l = errore.to_ascii_lowercase();
    l.contains("model unavailable")
        || l.contains("model not found")
        || l.contains("no such model")
        || l.contains("unknown model")
}

/// Probe state: `buono`, `rotto`, `occupato` or `ignoto`.
pub fn stato_sonda(sonda: &Value, modello: &str, adesso_ms: i64) -> &'static str {
    let Some(voce) = sonda
        .get("modelli")
        .and_then(Value::as_object)
        .and_then(|m| m.get(modello))
    else {
        return "ignoto";
    };
    let Some(quando) = voce
        .get("quando")
        .and_then(Value::as_str)
        .and_then(parse_iso_ms)
    else {
        return "ignoto";
    };
    let ok = voce.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let errore = voce.get("errore").and_then(Value::as_str).unwrap_or("");
    if !ok && modello_assente(errore) && adesso_ms - quando < VALIDITA_ASSENTE_GIORNI * 86_400_000 {
        return "rotto";
    }
    if !ok && voce.get("escluso").and_then(Value::as_bool) == Some(true) {
        return "rotto";
    }
    if ok {
        return if sonda_fresca(Some(voce), adesso_ms) {
            "buono"
        } else {
            "ignoto"
        };
    }
    let tipo = voce.get("tipo").and_then(Value::as_str).unwrap_or("");
    if tipo == "occupato" {
        let limite = voce
            .get("riprovaDopo")
            .and_then(Value::as_str)
            .and_then(parse_iso_ms)
            .unwrap_or(quando + VALIDITA_OCCUPATO_MINUTI * 60_000);
        return if adesso_ms < limite {
            "occupato"
        } else {
            "ignoto"
        };
    }
    if sonda_fresca(Some(voce), adesso_ms) {
        "rotto"
    } else {
        "ignoto"
    }
}

/// Marks a model as broken/occupied without mutating the input probe file.
pub fn segna_rotto(sonda: &Value, modello: &str, errore: &str, adesso_ms: i64) -> Value {
    let mut nuovo = sonda.clone();
    if !nuovo.is_object() {
        nuovo = json!({"versione": 1, "modelli": {}});
    }
    let tipo = classifica_errore_sonda(errore);
    let precedente_secondi = sonda
        .pointer(&format!("/modelli/{modello}/secondi"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let mut voce = json!({
        "ok": false,
        "secondi": precedente_secondi,
        "errore": errore.chars().take(240).collect::<String>(),
        "quando": fmt_iso_ms(adesso_ms),
        "tipo": tipo,
    });
    if tipo == "occupato" {
        let lower = errore.to_ascii_lowercase();
        let senza_orario = if lower.contains("usage limit")
            || lower.contains("limit reached")
            || lower.contains("quota")
        {
            ATTESA_LIMITE_SENZA_ORARIO_MINUTI
        } else {
            VALIDITA_OCCUPATO_MINUTI
        };
        let riprova =
            leggi_ripartenza(errore, adesso_ms).unwrap_or(adesso_ms + senza_orario * 60_000);
        voce["riprovaDopo"] = json!(fmt_iso_ms(riprova));
    }
    if let Some(modelli) = nuovo.get_mut("modelli").and_then(Value::as_object_mut) {
        modelli.insert(modello.to_string(), voce);
    }
    nuovo
}

/// Reads the probe file, tolerating missing or broken files.
pub fn leggi_sonda(percorso: &Path) -> Value {
    if let Ok(text) = std::fs::read_to_string(percorso)
        && let Ok(dati) = serde_json::from_str::<Value>(&text)
        && dati.is_object()
        && dati.get("modelli").map(Value::is_object).unwrap_or(false)
    {
        return dati;
    }
    json!({"versione": 1, "modelli": {}})
}

/// Atomic write of the probe file.
pub fn scrivi_sonda(percorso: &Path, sonda: &Value) -> Result<(), String> {
    if let Some(parent) = percorso.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string(sonda).map_err(|e| e.to_string())?;
    let tmp = percorso.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        crate::paths::now_unix()
    ));
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, percorso).map_err(|e| e.to_string())
}

/// List of models whose name declares them free (`provider/name[-:]free`).
pub fn elenca_gratuiti(testo: &str) -> Vec<String> {
    testo
        .lines()
        .map(|r| r.trim())
        .filter(|r| {
            let Some((fornitore, nome)) = r.split_once('/') else {
                return false;
            };
            !fornitore.is_empty()
                && !nome.is_empty()
                && !nome.contains(char::is_whitespace)
                && (nome.ends_with("-free") || nome.ends_with(":free"))
        })
        .map(|r| r.to_string())
        .collect()
}

/// Free models of OpenCode Zen (`opencode/big-pickle` or `opencode/*-free`).
pub fn elenca_zen(testo: &str) -> Vec<String> {
    testo
        .lines()
        .map(|r| r.trim())
        .filter(|r| {
            if let Some(nome) = r.strip_prefix("opencode/") {
                nome == "big-pickle"
                    || (nome.ends_with("-free")
                        && !nome.contains('/')
                        && nome
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_'))
            } else {
                false
            }
        })
        .map(|r| r.to_string())
        .collect()
}

/// Table of probed models: good first by speed, then broken.
pub fn tabella_sonda(sonda: &Value, adesso_ms: i64) -> String {
    let Some(modelli) = sonda.get("modelli").and_then(Value::as_object) else {
        return "Nessun modello provato. Lancia: teamswarm --sonda".to_string();
    };
    if modelli.is_empty() {
        return "Nessun modello provato. Lancia: teamswarm --sonda".to_string();
    }
    let mut righe: Vec<(&String, &Value)> = modelli.iter().collect();
    righe.sort_by(|a, b| {
        let oka = a.1.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let okb = b.1.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let sa = a.1.get("secondi").and_then(Value::as_f64).unwrap_or(9999.0);
        let sb = b.1.get("secondi").and_then(Value::as_f64).unwrap_or(9999.0);
        okb.cmp(&oka).then(sa.total_cmp(&sb))
    });
    righe
        .iter()
        .map(|(nome, v)| {
            let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let tipo = v.get("tipo").and_then(Value::as_str).unwrap_or("");
            let secondi = v.get("secondi").and_then(Value::as_f64).unwrap_or(0.0);
            let errore = v.get("errore").and_then(Value::as_str).unwrap_or("");
            let fresca = sonda_fresca(Some(v), adesso_ms);
            let etichetta = if ok {
                "OK    "
            } else if tipo == "occupato" {
                "ATTESA"
            } else {
                "ROTTO "
            };
            let mut riga = format!("{etichetta} {:>6}s  {nome}", secondi as i64);
            if !ok {
                riga.push_str(&format!("  → {errore}"));
                if tipo == "occupato"
                    && let Some(riparte) = v.get("riprovaDopo").and_then(Value::as_str)
                {
                    let breve: String = riparte.chars().take(16).collect();
                    riga.push_str(&format!("  [riparte {} UTC]", breve.replace('T', " ")));
                }
            }
            if !fresca {
                riga.push_str("  (vecchia)");
            }
            riga
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub struct VoceDisponibile {
    pub modello: String,
    pub pubblico: Option<f64>,
    pub nostro: Option<f64>,
    pub secondi: f64,
    pub quando: String,
}

pub struct Disponibili {
    pub vivi: Vec<VoceDisponibile>,
    pub esclusi: Vec<String>,
    pub in_attesa: Vec<String>,
}

/// Models that answered the last probe, best public score first.
pub fn elenco_disponibili<F, G>(
    sonda: &Value,
    modelli: &[String],
    pubblico: F,
    nostro: G,
) -> Disponibili
where
    F: Fn(&str) -> Option<f64>,
    G: Fn(&str) -> Option<f64>,
{
    let Some(mappa) = sonda.get("modelli").and_then(Value::as_object) else {
        return Disponibili {
            vivi: Vec::new(),
            esclusi: Vec::new(),
            in_attesa: Vec::new(),
        };
    };
    let mut visti: Vec<&String> = Vec::new();
    for m in modelli {
        if mappa.contains_key(m) && !visti.contains(&m) {
            visti.push(m);
        }
    }
    let voce = |m: &str| mappa.get(m);
    let mut vivi: Vec<VoceDisponibile> = visti
        .iter()
        .filter(|m| {
            voce(m)
                .and_then(|v| v.get("ok"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .map(|m| VoceDisponibile {
            modello: m.to_string(),
            pubblico: pubblico(m),
            nostro: nostro(m),
            secondi: voce(m)
                .and_then(|v| v.get("secondi"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0),
            quando: voce(m)
                .and_then(|v| v.get("quando"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        })
        .collect();
    vivi.sort_by(|a, b| {
        let pa = a.pubblico.unwrap_or(-1.0);
        let pb = b.pubblico.unwrap_or(-1.0);
        let na = a.nostro.unwrap_or(-1.0);
        let nb = b.nostro.unwrap_or(-1.0);
        pb.total_cmp(&pa)
            .then(nb.total_cmp(&na))
            .then(a.secondi.total_cmp(&b.secondi))
    });
    let esclusi = visti
        .iter()
        .filter(|m| {
            let v = voce(m).unwrap_or(&Value::Null);
            !v.get("ok").and_then(Value::as_bool).unwrap_or(false)
                && v.get("escluso").and_then(Value::as_bool) == Some(true)
        })
        .map(|m| m.to_string())
        .collect();
    let in_attesa = visti
        .iter()
        .filter(|m| {
            let v = voce(m).unwrap_or(&Value::Null);
            !v.get("ok").and_then(Value::as_bool).unwrap_or(false)
                && v.get("escluso").and_then(Value::as_bool) != Some(true)
        })
        .map(|m| m.to_string())
        .collect();
    Disponibili {
        vivi,
        esclusi,
        in_attesa,
    }
}

pub fn tabella_disponibili(elenco: &Disponibili) -> String {
    let voto = |v: Option<f64>| match v {
        None => "—".to_string(),
        Some(n) => format!("{:.1}", n * 10.0),
    };
    let mut righe = vec![
        "| Modello | Voto pubblico | Prova nostra | Secondi | Provato (UTC) |".to_string(),
        "| --- | --- | --- | --- | --- |".to_string(),
    ];
    for v in &elenco.vivi {
        let quando: String = v.quando.chars().take(16).collect();
        righe.push(format!(
            "| {} | {} | {} | {} | {} |",
            v.modello,
            voto(v.pubblico),
            voto(v.nostro),
            v.secondi as i64,
            quando.replace('T', " ")
        ));
    }
    if !elenco.in_attesa.is_empty() {
        righe.push(format!(
            "In attesa della quota: {}",
            elenco.in_attesa.join(", ")
        ));
    }
    if !elenco.esclusi.is_empty() {
        righe.push(format!(
            "Esclusi fino al prossimo controllo: {}",
            elenco.esclusi.join(", ")
        ));
    }
    righe.join("\n")
}

/// Providers with no answering model: those to warn about.
pub fn fornitori_muti(fornitori: &Value) -> Vec<String> {
    let mut out: Vec<String> = fornitori
        .as_object()
        .map(|obj| {
            obj.iter()
                .filter(|(_, f)| {
                    let buoni = f
                        .get("buoni")
                        .and_then(Value::as_array)
                        .map(|a| a.len())
                        .unwrap_or(0);
                    let rotti = f
                        .get("rotti")
                        .and_then(Value::as_array)
                        .map(|a| a.len())
                        .unwrap_or(0);
                    buoni == 0 && rotti > 0
                })
                .map(|(n, _)| n.clone())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// One line per provider, then the changes against the previous probe.
pub fn tabella_fornitori(fornitori: &Value) -> String {
    let mut righe = vec![
        "| Provider | Rispondono | Rotti | In attesa | Non provati |".to_string(),
        "| --- | --- | --- | --- | --- |".to_string(),
    ];
    let mut nomi: Vec<String> = fornitori
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    nomi.sort();
    let conta = |f: &Value, campo: &str| {
        f.get(campo)
            .and_then(Value::as_array)
            .map(|a| a.len())
            .unwrap_or(0)
    };
    for n in &nomi {
        let f = &fornitori[n];
        righe.push(format!(
            "| {n} | {} | {} | {} | {} |",
            conta(f, "buoni"),
            conta(f, "rotti"),
            conta(f, "inAttesa"),
            conta(f, "nonProvati")
        ));
    }
    let lista = |f: &Value, campo: &str| -> Vec<String> {
        f.get(campo)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    for n in &nomi {
        let f = &fornitori[n];
        let caduti = lista(f, "caduti");
        if !caduti.is_empty() {
            righe.push(format!("Caduti: {}", caduti.join(", ")));
        }
        let tornati = lista(f, "tornati");
        if !tornati.is_empty() {
            righe.push(format!("Tornati: {}", tornati.join(", ")));
        }
    }
    righe.join("\n")
}

/// Builds a probe entry for a tested model (seconds rounded to tenths).
pub fn voce_prova(ok: bool, ms: f64, errore: &str, quando_ms: i64) -> Value {
    let mut mappa = Map::new();
    mappa.insert("ok".to_string(), json!(ok));
    mappa.insert("secondi".to_string(), json!((ms / 100.0).round() / 10.0));
    mappa.insert("errore".to_string(), json!(errore));
    mappa.insert("quando".to_string(), json!(fmt_iso_ms(quando_ms)));
    Value::Object(mappa)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(s: &str) -> i64 {
        parse_iso_ms(s).unwrap()
    }

    #[test]
    fn leggi_prova_accepts_only_exact_final_pronto() {
        assert!(leggi_prova(0, "> build\npronto").ok);
        assert!(leggi_prova(0, "pronto\n\n\n> build · nvidia/nemotron-3.5-bolt-e4b\n").ok);
        assert!(!leggi_prova(0, "\n> build · nvidia/nemotron-3.5-bolt-e4b\n").ok);
        let r = leggi_prova(1, "Error: Model unavailable: openvidia/z-ai/glm-5.3-flash");
        assert!(!r.ok);
        assert!(r.errore.contains("unavailable"));
        assert!(!leggi_prova(0, "Error: upstream rejected (400) pronto").ok);
        assert_eq!(leggi_prova(0, "").errore, "nessuna risposta");
        assert!(leggi_prova(124, "").errore.contains("124"));
        assert!(!leggi_prova(0, "Rispondi solo con la parola: pronto\npronto").ok);
        assert!(!leggi_prova(0, "sono pronto a...\n").ok);
        assert!(!leggi_prova(0, "pronto\naltro testo").ok);
        assert!(leggi_prova(0, "  pronto  \n").ok);
    }

    #[test]
    fn sonda_fresca_accepts_60_minutes_and_rejects_future() {
        let adesso = ms("2026-12-09T14:00:00Z");
        assert!(sonda_fresca(
            Some(&json!({"quando": "2026-12-09T13:30:00Z"})),
            adesso
        ));
        assert!(!sonda_fresca(
            Some(&json!({"quando": "2026-12-09T12:30:00Z"})),
            adesso
        ));
        assert!(!sonda_fresca(
            Some(&json!({"quando": "2026-12-09T16:00:00Z"})),
            adesso
        ));
        assert!(!sonda_fresca(None, adesso));
    }

    #[test]
    fn stato_sonda_reports_buono_rotto_ignoto() {
        let adesso = ms("2026-12-09T14:00:00Z");
        let sonda = json!({"versione": 1, "modelli": {
            "a": {"ok": true, "secondi": 4, "errore": "", "quando": "2026-12-09T13:50:00Z"},
            "b": {"ok": false, "secondi": 2, "errore": "x", "quando": "2026-12-09T13:50:00Z"},
            "c": {"ok": true, "secondi": 4, "errore": "", "quando": "2026-12-08T13:50:00Z"}
        }});
        assert_eq!(stato_sonda(&sonda, "a", adesso), "buono");
        assert_eq!(stato_sonda(&sonda, "b", adesso), "rotto");
        assert_eq!(stato_sonda(&sonda, "c", adesso), "ignoto");
        assert_eq!(stato_sonda(&sonda, "d", adesso), "ignoto");
    }

    #[test]
    fn segna_rotto_marks_occupato_with_retry() {
        let adesso = ms("2026-12-09T14:00:00Z");
        let base = json!({"versione": 1, "modelli": {}});
        let fuori = segna_rotto(&base, "p/x", "Error: at capacity (429)", adesso);
        assert_eq!(base["modelli"], json!({}));
        assert_eq!(fuori["modelli"]["p/x"]["tipo"], "occupato");
        assert_eq!(
            fuori["modelli"]["p/x"]["riprovaDopo"],
            "2026-12-09T14:10:00.000Z"
        );
        assert_eq!(stato_sonda(&fuori, "p/x", adesso), "occupato");
        assert_eq!(
            stato_sonda(&fuori, "p/x", ms("2026-12-09T14:11:00Z")),
            "ignoto"
        );
        let duro = segna_rotto(&base, "p/z", "model not found", adesso);
        assert_eq!(duro["modelli"]["p/z"]["tipo"], "rotto");
        assert_eq!(stato_sonda(&duro, "p/z", adesso), "rotto");
    }

    #[test]
    fn segna_rotto_uses_reset_time_from_text() {
        let ora = ms("2026-12-12T16:12:00Z");
        let testo = "You've reached the daily free limit for gpt-6.3-astra:free. It resets at 00:00 UTC on Dec 13, in about 9 hours.";
        let sonda = segna_rotto(
            &json!({"versione": 1, "modelli": {}}),
            "experiential/astra:free",
            testo,
            ora,
        );
        assert_eq!(
            sonda["modelli"]["experiential/astra:free"]["riprovaDopo"],
            "2026-12-13T00:01:00.000Z"
        );
        assert_eq!(
            stato_sonda(
                &sonda,
                "experiential/astra:free",
                ms("2026-12-12T20:00:00Z")
            ),
            "occupato"
        );
        assert_ne!(
            stato_sonda(
                &sonda,
                "experiential/astra:free",
                ms("2026-12-13T00:02:00Z")
            ),
            "occupato"
        );

        let fisso = segna_rotto(
            &json!({"versione": 1, "modelli": {}}),
            "p/a",
            "429 too many requests",
            ora,
        );
        assert_eq!(
            fisso["modelli"]["p/a"]["riprovaDopo"],
            "2026-12-12T16:22:00.000Z"
        );

        let errore = "Error: Free usage limit reached. Connect a provider or subscribe.";
        let zen = segna_rotto(
            &json!({"versione": 1, "modelli": {}}),
            "opencode/mimo-v2.6-flash-free",
            errore,
            ora,
        );
        assert_eq!(
            zen["modelli"]["opencode/mimo-v2.6-flash-free"]["riprovaDopo"],
            "2026-12-12T17:12:00.000Z"
        );
        assert_eq!(
            stato_sonda(
                &zen,
                "opencode/mimo-v2.6-flash-free",
                ms("2026-12-12T16:50:00Z")
            ),
            "occupato"
        );
    }

    #[test]
    fn classifica_errori_transitori_e_definitivi() {
        assert_eq!(
            classifica_errore_sonda("You've reached the daily free limit. It resets at 00:00 UTC"),
            "occupato"
        );
        assert_eq!(
            classifica_errore_sonda("quota exceeded for today"),
            "occupato"
        );
        assert_eq!(classifica_errore_sonda("model not found"), "rotto");
        assert_eq!(
            classifica_errore_sonda(
                "Error: No available capacity for model tencent/hy3-free right now."
            ),
            "occupato"
        );
        assert_eq!(
            classifica_errore_sonda("Error: your orcarouter/free allowance is used up"),
            "occupato"
        );
        assert_eq!(
            classifica_errore_sonda("Error: This model is unavailable for free."),
            "rotto"
        );
        assert_eq!(
            classifica_errore_sonda("Error: upstream 504: model produced no first byte"),
            "occupato"
        );
        assert_eq!(
            classifica_errore_sonda(
                "Error: upstream rejected the request (400): Function id 'x': DEGRADED function cannot be invoked"
            ),
            "occupato"
        );
        assert_eq!(classifica_errore_sonda("uscito con codice 124"), "occupato");
        assert_eq!(
            classifica_errore_sonda("Error: upstream 404: 404 page not found"),
            "rotto"
        );
        assert_eq!(
            classifica_errore_sonda("Error: Free usage limit reached."),
            "occupato"
        );
    }

    #[test]
    fn modelli_configurati_reads_config_order_and_chat_filter() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("opencode.json");
        std::fs::write(
            &file,
            r#"{"provider":{"openvidia":{"models":{"nvidia/nemotron-3-ultra":{},"nvidia/embed-qa-4":{}}},"tokenlab":{"models":{"Clef":{}}}}}"#,
        )
        .unwrap();
        let tutti = modelli_configurati(&file);
        assert_eq!(
            tutti,
            vec![
                "openvidia/nvidia/nemotron-3-ultra",
                "openvidia/nvidia/embed-qa-4",
                "tokenlab/Clef"
            ]
        );
        let chat: Vec<&String> = tutti.iter().filter(|m| modello_di_chat(m)).collect();
        assert_eq!(
            chat,
            vec!["openvidia/nvidia/nemotron-3-ultra", "tokenlab/Clef"]
        );
        assert!(modelli_configurati(&dir.path().join("manca.json")).is_empty());
    }

    #[test]
    fn sonda_file_round_trips_and_tolerates_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sonda.json");
        let adesso = ms("2026-12-09T14:00:00Z");
        scrivi_sonda(&file, &json!({"versione": 1, "modelli": {"a": {"ok": true, "secondi": 1, "errore": "", "quando": fmt_iso_ms(adesso)}}})).unwrap();
        assert_eq!(leggi_sonda(&file)["modelli"]["a"]["ok"], true);
        std::fs::write(&file, "{rotto").unwrap();
        assert_eq!(leggi_sonda(&file), json!({"versione": 1, "modelli": {}}));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{rotto");
    }

    #[test]
    fn tabella_sonda_puts_good_fast_models_first() {
        let adesso = ms("2026-12-09T14:00:00Z");
        let sonda = json!({"versione": 1, "modelli": {
            "lento": {"ok": true, "secondi": 80, "errore": "", "quando": fmt_iso_ms(adesso)},
            "veloce": {"ok": true, "secondi": 4, "errore": "", "quando": fmt_iso_ms(adesso)},
            "rotto": {"ok": false, "secondi": 2, "errore": "Error: 400", "quando": fmt_iso_ms(adesso)}
        }});
        let testo = tabella_sonda(&sonda, adesso);
        let righe: Vec<&str> = testo.split('\n').collect();
        assert!(righe[0].contains("veloce"));
        assert!(righe[1].contains("lento"));
        assert!(righe[2].contains("ROTTO"));
    }

    #[test]
    fn elenca_gratuiti_and_zen_filter_names() {
        assert_eq!(
            elenca_gratuiti(
                "opencode/flint-free\nopencode/big-pickle\nopenrouter-free/a/b:free\ntokenrouter/z/glm-free\ntokenlab/grok\nvercel/x/paid\n"
            ),
            vec![
                "opencode/flint-free",
                "openrouter-free/a/b:free",
                "tokenrouter/z/glm-free"
            ]
        );
        assert_eq!(
            elenca_zen(
                "opencode/big-pickle\nopencode/hy4-flash-free\nopencode/claude-opus-5\nopenrouter/x/y\nopencode/mimo-v2.6-flash-free\n"
            ),
            vec![
                "opencode/big-pickle",
                "opencode/hy4-flash-free",
                "opencode/mimo-v2.6-flash-free"
            ]
        );
    }

    #[test]
    fn modelli_morti_lists_retired_and_missing_functions() {
        let sonda = json!({"versione": 1, "modelli": {
            "openvidia/a": {"ok": false, "errore": "Error: upstream 410: The model 'a' has reached its end of life on 2026-12-15T09:00:00Z and is no longer available."},
            "openvidia/b": {"ok": false, "errore": "Error: upstream 404: Function 'ee47': Not found for account 'x'"},
            "openvidia/c": {"ok": false, "errore": "Error: upstream 504: model produced no first byte"},
            "openvidia/d": {"ok": true, "errore": ""}
        }});
        assert_eq!(modelli_morti(&sonda), vec!["openvidia/a", "openvidia/b"]);
    }

    #[test]
    fn elenco_disponibili_orders_by_public_score() {
        let adesso = ms("2026-12-09T14:00:00Z");
        let v = |ok: bool, extra: Value| {
            let mut base =
                json!({"ok": ok, "secondi": 2, "errore": "", "quando": fmt_iso_ms(adesso)});
            if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
                for (k, val) in e {
                    b.insert(k.clone(), val.clone());
                }
            }
            base
        };
        let sonda = json!({"modelli": {
            "a/basso": v(true, json!({})),
            "a/alto": v(true, json!({})),
            "a/senza": v(true, json!({})),
            "a/morto": v(false, json!({"escluso": true})),
            "a/quota": v(false, json!({}))
        }});
        let modelli = vec![
            "a/basso", "a/alto", "a/senza", "a/morto", "a/quota", "a/mai",
        ]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
        let e = elenco_disponibili(
            &sonda,
            &modelli,
            |m| match m {
                "a/basso" => Some(0.4),
                "a/alto" => Some(0.8),
                _ => None,
            },
            |_| None,
        );
        let nomi: Vec<&str> = e.vivi.iter().map(|x| x.modello.as_str()).collect();
        assert_eq!(nomi, vec!["a/alto", "a/basso", "a/senza"]);
        assert_eq!(e.esclusi, vec!["a/morto"]);
        assert_eq!(e.in_attesa, vec!["a/quota"]);
        assert!(tabella_disponibili(&e).contains("| a/alto | 8.0 | — | 2 |"));
    }

    #[test]
    fn tabella_fornitori_and_muti() {
        let fornitori = json!({
            "a": {"buoni": [], "rotti": ["a/uno"], "inAttesa": [], "nonProvati": [], "caduti": ["a/uno"], "tornati": []},
            "b": {"buoni": ["b/uno"], "rotti": [], "inAttesa": [], "nonProvati": [], "caduti": [], "tornati": ["b/uno"]}
        });
        assert_eq!(fornitori_muti(&fornitori), vec!["a"]);
        let tabella = tabella_fornitori(&fornitori);
        assert!(tabella.contains("| a | 0 | 1 | 0 | 0 |"));
        assert!(tabella.contains("Caduti: a/uno"));
    }

    #[test]
    fn chat_filter_excludes_decision_and_clef_models() {
        assert!(!modello_di_chat("experiential/clef:free"));
        assert!(!modello_di_chat("experiential2/gpt-6-luna-decisions:free"));
        assert!(modello_di_chat("openvidia/nvidia/nemotron-3.5-decision-8b"));
    }
}
