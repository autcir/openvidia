//! Native port of the TeamSwarm provider module (`provider.mjs`): free model
//! rules, failure classification, reset computation, per-model provider state
//! (`provider-stato.json`) and substitution of a stopped model.
//!
//! Pure functions take `adesso` explicitly as milliseconds since the Unix
//! epoch (UTC); the tests pass fixed instants.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::paths::cache_dir;

/// Free model allow list of the Node TeamSwarm (`provider.mjs`).
pub fn e_gratuito(modello: &str) -> bool {
    let m = modello;
    if m.starts_with("openvidia/") {
        return true;
    }
    if m.starts_with("opencode/") && (m.ends_with("-free") || m == "opencode/big-pickle") {
        return true;
    }
    if m.starts_with("tokenrouter/") && m.contains("free") {
        return true;
    }
    if (m.starts_with("experiential/") || m.starts_with("experiential2/")) && m.ends_with(":free") {
        return true;
    }
    if m.starts_with("openrouter/") && m.ends_with(":free") {
        return true;
    }
    if m.starts_with("openrouter-free/") && m.ends_with(":free") {
        return true;
    }
    if m.starts_with("orcarouter/") && m.contains("free") {
        return true;
    }
    false
}

/// Provider prefix of a model id; `openrouter-free` counts as `openrouter`.
pub fn fornitore_di(modello: &str) -> String {
    let fornitore = modello.split('/').next().unwrap_or(modello);
    if fornitore == "openrouter-free" {
        "openrouter".to_string()
    } else {
        fornitore.to_string()
    }
}

pub fn percorso_stato() -> PathBuf {
    cache_dir().join("provider-stato.json")
}

// ---------------------------------------------------------------------------
// Date helpers: instants are milliseconds since the Unix epoch, UTC only.
// ---------------------------------------------------------------------------

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn instant_from_parts(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
    days_from_civil(year, month, day) * 86_400_000
        + hour * 3_600_000
        + minute * 60_000
        + second * 1000
}

fn utc_date(ms: i64) -> (i64, i64, i64) {
    civil_from_days(ms.div_euclid(86_400_000))
}

/// Parse an ISO instant (`YYYY-MM-DDTHH:MM:SSZ`, optional fractional part).
pub fn parse_iso_ms(text: &str) -> Option<i64> {
    let t = text.trim();
    let t = t.strip_suffix('Z').or_else(|| t.strip_suffix('z'))?;
    let base = t.split('.').next()?;
    let (date, time) = base.split_once('T')?;
    let d: Vec<&str> = date.split('-').collect();
    let hms: Vec<&str> = time.split(':').collect();
    if d.len() != 3 || hms.len() < 2 {
        return None;
    }
    let year: i64 = d[0].parse().ok()?;
    let month: i64 = d[1].parse().ok()?;
    let day: i64 = d[2].parse().ok()?;
    let hour: i64 = hms[0].parse().ok()?;
    let minute: i64 = hms[1].parse().ok()?;
    let second: i64 = hms.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some(instant_from_parts(
        year,
        month,
        day,
        hour,
        minute,
        second.min(59),
    ))
}

/// Format an instant as the JavaScript `Date.toISOString()` shape.
pub fn fmt_iso_ms(ms: i64) -> String {
    let (y, m, d) = utc_date(ms);
    let rem = ms.rem_euclid(86_400_000);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z",
        rem / 3_600_000,
        (rem % 3_600_000) / 60_000,
        (rem % 60_000) / 1000
    )
}

/// Date only (`YYYY-MM-DD`) in UTC.
pub fn giorno_utc(ms: i64) -> String {
    let (y, m, d) = utc_date(ms);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Clock `HH:MM` in UTC.
pub fn ora_utc(ms: i64) -> String {
    let rem = ms.rem_euclid(86_400_000);
    format!("{:02}:{:02}", rem / 3_600_000, (rem % 3_600_000) / 60_000)
}

const MESI: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

fn mese_index(nome: &str) -> Option<i64> {
    let nome: String = nome
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .take(3)
        .collect::<String>()
        .to_ascii_lowercase();
    MESI.iter().position(|m| *m == nome).map(|i| i as i64)
}

// ---------------------------------------------------------------------------
// Waiting-time extraction from an error screen.
// ---------------------------------------------------------------------------

const PAROLE_LIMITE: [&str; 12] = [
    "429",
    "rate limit",
    "too many requests",
    "quota",
    "exceeded",
    "free-models-per-day",
    "per day",
    "daily",
    "resource exhausted",
    "insufficient credits",
    "capacity is limited",
    "retry shortly",
];

const PAROLE_MODELLO: [&str; 5] = ["model not found", "unavailable", "overloaded", "502", "503"];

fn unita_secondi(unita: &str) -> i64 {
    let u = unita.to_ascii_lowercase();
    if u.is_empty() {
        return 1;
    }
    if u.starts_with("min") || u == "m" || u == "mo" {
        return 60;
    }
    if u.starts_with("hour") || u.starts_with("hr") || u.starts_with("ore") || u == "h" {
        return 3600;
    }
    1
}

/// Split a leading number from its unit in one token (`12m` -> `("12", "m")`).
fn numero_unita_dentro(token: &str) -> Option<(f64, String)> {
    let end = token
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(token.len());
    if end == 0 {
        return None;
    }
    let numero: f64 = token[..end].parse().ok()?;
    Some((numero, token[end..].to_string()))
}

/// Split a leading number token and the following unit token (`2 hours`).
fn numero_unita_rest(rest: &str) -> Option<(f64, String)> {
    let mut parts = rest.split_whitespace();
    let first = parts.next()?;
    if let Some((n, u)) = numero_unita_dentro(first) {
        if !u.is_empty() {
            return Some((n, u));
        }
        if let Some(second) = parts.next() {
            return Some((n, second.to_string()));
        }
        return Some((n, String::new()));
    }
    None
}

/// Explicit wait in text: `retry-after: 30`, `try again in 12m`, `in 2 hours`.
pub fn attesa_da(testo: &str) -> Option<i64> {
    let basso = testo.to_ascii_lowercase();
    if let Some(pos) = basso.find("retry-after") {
        let after = testo[pos + "retry-after".len()..].trim_start();
        let after = after.trim_start_matches(':').trim_start();
        let token = after.split_whitespace().next().unwrap_or("");
        if let Some((n, unita)) = numero_unita_dentro(token) {
            let unita = if !unita.is_empty() {
                unita
            } else {
                after.split_whitespace().nth(1).unwrap_or("").to_string()
            };
            return Some((n * unita_secondi(&unita) as f64) as i64);
        }
    }
    if let Some(pos) = basso.find("try again in") {
        let rest = testo[pos + "try again in".len()..].trim_start();
        if let Some((n, unita)) = numero_unita_rest(rest) {
            return Some((n * unita_secondi(&unita) as f64) as i64);
        }
    }
    // Any `in <N> <unit>` where the unit is hours/minutes/seconds.
    let mut from = 0usize;
    while let Some(rel) = basso[from..].find("in ") {
        let start = from + rel + 3;
        let rest = testo[start..].trim_start();
        if let Some((n, unita)) = numero_unita_rest(rest) {
            let u = unita.to_ascii_lowercase();
            let ok = u.starts_with("hour")
                || u.starts_with("hr")
                || u.starts_with("ore")
                || u == "h"
                || u.starts_with("min")
                || u == "m"
                || u.starts_with("sec")
                || u == "s";
            if ok {
                return Some((n * unita_secondi(&u) as f64) as i64);
            }
        }
        from = start;
    }
    None
}

fn parse_hms(text: &str) -> Option<(i64, i64, i64, usize)> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let hstart = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == hstart || i >= bytes.len() || bytes[i] != b':' {
        return None;
    }
    let h: i64 = text[hstart..i].parse().ok()?;
    i += 1;
    let mstart = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i - mstart != 2 {
        return None;
    }
    let m: i64 = text[mstart..i].parse().ok()?;
    let mut s = 0i64;
    if i < bytes.len() && bytes[i] == b':' {
        i += 1;
        let sstart = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i - sstart != 2 {
            return None;
        }
        s = text[sstart..i].parse().ok()?;
    }
    Some((h, m, s, i))
}

fn attesa_relativa_breve(testo: &str) -> Option<i64> {
    let basso = testo.to_ascii_lowercase();
    let mut from = 0usize;
    while let Some(rel) = basso[from..].find("in ") {
        let start = from + rel + 3;
        let mut rest = testo[start..].trim_start();
        for pref in ["about ", "around ", "~"] {
            if rest.to_ascii_lowercase().starts_with(pref) {
                rest = rest[pref.len()..].trim_start();
            }
        }
        if let Some((n, unita)) = numero_unita_rest(rest) {
            let u = unita.to_ascii_lowercase();
            if u.starts_with("hour")
                || u.starts_with("hr")
                || u == "h"
                || u.starts_with("min")
                || u == "m"
                || u.starts_with("sec")
                || u == "s"
            {
                return Some((n * unita_secondi(&u) as f64) as i64);
            }
        }
        from = start;
    }
    None
}

const MARGINE_RESET_MS: i64 = 60_000;

/// When a model comes back, read from the error text. Order: absolute UTC
/// time (`resets at 00:00 UTC on Dec 13`), relative wait (`in about 9 hours`),
/// explicit wait (`retry-after: 30`). Returns `None` when there is no hint.
pub fn leggi_ripartenza(testo: &str, adesso_ms: i64) -> Option<i64> {
    let basso = testo.to_ascii_lowercase();
    if let Some(pos) = basso.find("reset") {
        let after = &testo[pos..];
        let low_after = after.to_ascii_lowercase();
        if let Some(at) = low_after.find(" at ") {
            let rest = after[at + 4..].trim_start();
            if let Some((h, mi, s, consumed)) = parse_hms(rest) {
                let tail = rest[consumed..].trim_start();
                let low_tail = tail.to_ascii_lowercase();
                let zone_len = if low_tail.starts_with("utc") || low_tail.starts_with("gmt") {
                    3
                } else {
                    0
                };
                if zone_len == 0 {
                    return None;
                }
                if !(h < 24 && mi < 60 && s < 60) {
                    return None;
                }
                let after_zone = &tail[zone_len..];
                let low_zone = after_zone.to_ascii_lowercase();
                let (ay, am, ad) = utc_date(adesso_ms);
                if let Some(on) = low_zone.find(" on ") {
                    let mut parts = after_zone[on + 4..].split_whitespace();
                    let mese = parts.next().and_then(mese_index);
                    let giorno = parts.next().and_then(|d| d.parse::<i64>().ok());
                    if let (Some(mm), Some(dd)) = (mese, giorno) {
                        let mut when = instant_from_parts(ay, mm + 1, dd, h, mi, s);
                        if when < adesso_ms - 180 * 86_400_000 {
                            when = instant_from_parts(ay + 1, mm + 1, dd, h, mi, s);
                        }
                        return Some(when + MARGINE_RESET_MS);
                    }
                }
                let mut when = instant_from_parts(ay, am, ad, h, mi, s);
                if when <= adesso_ms {
                    when += 86_400_000;
                }
                return Some(when + MARGINE_RESET_MS);
            }
            return None;
        }
    }
    if let Some(secs) = attesa_relativa_breve(testo) {
        return Some(adesso_ms + secs * 1000 + MARGINE_RESET_MS);
    }
    attesa_da(testo).map(|secs| adesso_ms + secs * 1000 + MARGINE_RESET_MS)
}

fn dice_giornaliera(righe: &[String], indice: usize) -> bool {
    for riga in righe.iter().skip(indice).take(3) {
        if riga.trim().is_empty() {
            return false;
        }
        let bassa = riga.to_ascii_lowercase();
        if bassa.contains("daily")
            || bassa
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|w| w == "day")
        {
            return true;
        }
    }
    false
}

fn riga_motivo(riga: &str) -> String {
    riga.trim().chars().take(160).collect()
}

pub struct ClassificaEsito {
    pub tipo: String,
    pub attesa_secondi: Option<i64>,
    pub motivo: String,
}

/// Classify an agent screen: ok, daily quota, rate limit or model error.
pub fn classifica_esito(testo: &str) -> ClassificaEsito {
    let righe: Vec<String> = testo.split('\n').map(|l| l.to_string()).collect();
    let joined = righe.join("\n");
    let attesa_secondi = attesa_da(&joined);
    let contiene = |riga: &str, parole: &[&str]| {
        let bassa = riga.to_ascii_lowercase();
        parole.iter().any(|p| bassa.contains(p))
    };
    if let Some(indice) = righe.iter().position(|r| contiene(r, &PAROLE_LIMITE)) {
        return ClassificaEsito {
            tipo: if dice_giornaliera(&righe, indice) {
                "quota_giornaliera".to_string()
            } else {
                "limite_frequenza".to_string()
            },
            attesa_secondi,
            motivo: riga_motivo(&righe[indice]),
        };
    }
    if let Some(riga) = righe.iter().find(|r| contiene(r, &PAROLE_MODELLO)) {
        return ClassificaEsito {
            tipo: "errore_modello".to_string(),
            attesa_secondi,
            motivo: riga_motivo(riga),
        };
    }
    if attesa_secondi.is_some()
        && let Some(riga) = righe.iter().find(|r| attesa_da(r).is_some())
    {
        return ClassificaEsito {
            tipo: "limite_frequenza".to_string(),
            attesa_secondi,
            motivo: riga_motivo(riga),
        };
    }
    ClassificaEsito {
        tipo: "ok".to_string(),
        attesa_secondi: None,
        motivo: String::new(),
    }
}

/// When a model may restart: explicit wait, UTC midnight or doubled backoff.
pub fn ripartenza(tipo: &str, attesa_secondi: Option<i64>, errori: u64, adesso_ms: i64) -> i64 {
    if let Some(secs) = attesa_secondi
        && secs >= 0
    {
        return adesso_ms + secs * 1000;
    }
    let consecutivi = errori.max(1);
    if tipo == "quota_giornaliera" {
        let (y, m, d) = utc_date(adesso_ms);
        return instant_from_parts(y, m, d + 1, 0, 0, 0);
    }
    let minuti: i64 = match tipo {
        "fallito" => 5,
        "limite_frequenza" => {
            let exp = 5i64.saturating_mul(1i64 << (consecutivi.saturating_sub(1)).min(10));
            exp.min(60)
        }
        "errore_modello" => {
            let exp = 10i64.saturating_mul(1i64 << (consecutivi.saturating_sub(1)).min(10));
            exp.min(120)
        }
        _ => 0,
    };
    adesso_ms + minuti * 60_000
}

// ---------------------------------------------------------------------------
// Provider state.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Voce {
    pub tentativi: u64,
    pub riusciti: u64,
    pub quota_finita: bool,
    pub riparti_alle: Option<String>,
    pub ultimo_motivo: String,
    pub errori: u64,
    pub minuti: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stato {
    pub giorno: String,
    pub modelli: BTreeMap<String, Voce>,
}

fn num_field(value: Option<&Value>) -> u64 {
    match value {
        Some(Value::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_f64().map(|f| f.max(0.0) as u64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn normalizza_voce(value: Option<&Value>) -> Voce {
    let Some(v) = value else {
        return Voce::default();
    };
    Voce {
        tentativi: num_field(v.get("tentativi")),
        riusciti: num_field(v.get("riusciti")),
        quota_finita: v
            .get("quotaFinita")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        riparti_alle: v
            .get("ripartiAlle")
            .and_then(Value::as_str)
            .map(|s| s.to_string()),
        ultimo_motivo: v
            .get("ultimoMotivo")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        errori: num_field(v.get("errori")),
        minuti: num_field(v.get("minuti")),
    }
}

impl Stato {
    pub fn to_value(&self) -> Value {
        let mut modelli = serde_json::Map::new();
        for (nome, voce) in &self.modelli {
            modelli.insert(
                nome.clone(),
                json!({
                    "tentativi": voce.tentativi,
                    "riusciti": voce.riusciti,
                    "quotaFinita": voce.quota_finita,
                    "ripartiAlle": voce.riparti_alle,
                    "ultimoMotivo": voce.ultimo_motivo,
                    "errori": voce.errori,
                    "minuti": voce.minuti,
                }),
            );
        }
        json!({"giorno": self.giorno, "modelli": Value::Object(modelli)})
    }

    pub fn from_value(value: &Value) -> Option<Stato> {
        let obj = value.as_object()?;
        let modelli_value = obj.get("modelli")?;
        let modelli_obj = modelli_value.as_object()?;
        let giorno = obj
            .get("giorno")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let mut modelli = BTreeMap::new();
        for (nome, voce) in modelli_obj {
            modelli.insert(nome.clone(), normalizza_voce(Some(voce)));
        }
        Some(Stato { giorno, modelli })
    }
}

/// Read provider state from disk; missing/broken files give today's empty state.
pub fn leggi_stato(percorso: &Path, adesso_ms: i64) -> Stato {
    if let Ok(text) = std::fs::read_to_string(percorso)
        && let Ok(value) = serde_json::from_str::<Value>(&text)
        && value.is_object()
        && value.get("modelli").map(Value::is_object).unwrap_or(false)
        && let Some(mut stato) = Stato::from_value(&value)
    {
        if stato.giorno.is_empty() {
            // JS keeps an empty day when the field is not a string.
            stato.giorno = String::new();
        }
        return stato;
    }
    Stato {
        giorno: giorno_utc(adesso_ms),
        modelli: BTreeMap::new(),
    }
}

/// Atomic write of the provider state.
pub fn scrivi_stato(percorso: &Path, stato: &Stato) -> Result<(), String> {
    if let Some(parent) = percorso.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(&stato.to_value()).map_err(|e| e.to_string())?;
    let temporaneo = percorso.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        crate::paths::now_unix()
    ));
    std::fs::write(&temporaneo, format!("{text}\n")).map_err(|e| e.to_string())?;
    std::fs::rename(&temporaneo, percorso).map_err(|e| e.to_string())
}

/// Outcome used by `registra_esito`.
#[derive(Clone, Debug)]
pub struct Esito {
    pub tipo: String,
    pub attesa_secondi: Option<i64>,
    pub motivo: String,
}

impl From<&ClassificaEsito> for Esito {
    fn from(c: &ClassificaEsito) -> Self {
        Esito {
            tipo: c.tipo.clone(),
            attesa_secondi: c.attesa_secondi,
            motivo: c.motivo.clone(),
        }
    }
}

/// Record an outcome without touching the input state.
pub fn registra_esito(
    stato: Option<&Stato>,
    modello: &str,
    esito: &Esito,
    adesso_ms: i64,
    minuti: u64,
    applicato: bool,
) -> Stato {
    let oggi = giorno_utc(adesso_ms);
    let mut nuovo = stato.cloned().unwrap_or_default();
    if nuovo.giorno != oggi {
        let chiavi: Vec<String> = nuovo.modelli.keys().cloned().collect();
        for nome in chiavi {
            let mut voce = normalizza_voce(Some(&nuovo.modelli[&nome].to_value_ref()));
            let in_futuro = voce
                .riparti_alle
                .as_deref()
                .and_then(parse_iso_ms)
                .map(|t| t > adesso_ms)
                .unwrap_or(false);
            voce.tentativi = 0;
            voce.riusciti = 0;
            voce.errori = 0;
            voce.minuti = 0;
            voce.quota_finita = false;
            if !in_futuro {
                voce.riparti_alle = None;
            }
            nuovo.modelli.insert(nome, voce);
        }
        nuovo.giorno = oggi;
    }
    let mut voce = normalizza_voce(
        nuovo
            .modelli
            .get(modello)
            .map(|v| v.to_value_ref())
            .as_ref(),
    );
    let tipo_effettivo = if esito.tipo == "ok" && !applicato {
        "fallito"
    } else {
        esito.tipo.as_str()
    };
    voce.tentativi += 1;
    if tipo_effettivo == "ok" {
        voce.errori = 0;
        voce.quota_finita = false;
        voce.riparti_alle = None;
        voce.riusciti += 1;
    } else {
        voce.errori += 1;
        voce.quota_finita = tipo_effettivo == "quota_giornaliera";
        voce.riparti_alle = Some(fmt_iso_ms(ripartenza(
            tipo_effettivo,
            esito.attesa_secondi,
            voce.errori,
            adesso_ms,
        )));
        voce.ultimo_motivo = esito.motivo.clone();
    }
    voce.minuti += minuti;
    nuovo.modelli.insert(modello.to_string(), voce);
    nuovo
}

impl Voce {
    /// Draft helper: read a `Voce` back as JSON without cloning the whole state.
    fn to_value_ref(&self) -> Value {
        json!({
            "tentativi": self.tentativi,
            "riusciti": self.riusciti,
            "quotaFinita": self.quota_finita,
            "ripartiAlle": self.riparti_alle,
            "ultimoMotivo": self.ultimo_motivo,
            "errori": self.errori,
            "minuti": self.minuti,
        })
    }
}

pub struct Disponibilita {
    pub libero: bool,
    pub riparti_alle: Option<i64>,
    pub mancano_secondi: i64,
}

/// A model without an entry is free; a past restart means free.
pub fn disponibilita(stato: Option<&Stato>, modello: &str, adesso_ms: i64) -> Disponibilita {
    let voce = stato.and_then(|s| s.modelli.get(modello));
    let Some(riparti) = voce.and_then(|v| v.riparti_alle.as_deref()) else {
        return Disponibilita {
            libero: true,
            riparti_alle: None,
            mancano_secondi: 0,
        };
    };
    let Some(riparti_alle) = parse_iso_ms(riparti) else {
        return Disponibilita {
            libero: true,
            riparti_alle: None,
            mancano_secondi: 0,
        };
    };
    let mancano = riparti_alle - adesso_ms;
    if mancano <= 0 {
        return Disponibilita {
            libero: true,
            riparti_alle: Some(riparti_alle),
            mancano_secondi: 0,
        };
    }
    Disponibilita {
        libero: false,
        riparti_alle: Some(riparti_alle),
        mancano_secondi: (mancano + 999) / 1000,
    }
}

pub struct Scelta {
    pub modello: Option<String>,
    pub sostituito: bool,
    pub motivo: String,
    pub riparti_alle: Option<i64>,
}

/// If the requested model is stopped, pick the first free available model of
/// the ranking, preferring a provider not already in use.
pub fn scegli_modello(
    richiesto: &str,
    classifica: &Value,
    stato: Option<&Stato>,
    adesso_ms: i64,
    in_uso: &[String],
) -> Scelta {
    let fermo = disponibilita(stato, richiesto, adesso_ms);
    if fermo.libero {
        return Scelta {
            modello: Some(richiesto.to_string()),
            sostituito: false,
            motivo: String::new(),
            riparti_alle: None,
        };
    }
    let ranking = classifica.get("ranking").and_then(Value::as_array);
    let mut candidati: Vec<(usize, &Value)> = ranking
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, voce)| {
            let Some(opencode) = voce.get("opencode").and_then(Value::as_str) else {
                return false;
            };
            if !e_gratuito(opencode) {
                return false;
            }
            let probe_ok = match voce.get("probe") {
                None | Some(Value::Null) => true,
                Some(Value::String(s)) => s == "ok",
                _ => false,
            };
            probe_ok && disponibilita(stato, opencode, adesso_ms).libero
        })
        .collect();
    candidati.sort_by(|a, b| {
        let sa = a.1.get("score").and_then(Value::as_f64).unwrap_or(0.0);
        let sb = b.1.get("score").and_then(Value::as_f64).unwrap_or(0.0);
        sb.total_cmp(&sa).then(a.0.cmp(&b.0))
    });
    let fornitori_in_uso: std::collections::BTreeSet<String> =
        in_uso.iter().map(|m| fornitore_di(m)).collect();
    let scelto = candidati
        .iter()
        .find(|(_, voce)| {
            voce.get("opencode")
                .and_then(Value::as_str)
                .map(|m| !fornitori_in_uso.contains(&fornitore_di(m)))
                .unwrap_or(false)
        })
        .or_else(|| candidati.first())
        .copied();
    let fino = fermo
        .riparti_alle
        .map(|t| format!(" fino alle {} UTC", ora_utc(t)))
        .unwrap_or_default();
    if let Some((_, voce)) = scelto
        && let Some(opencode) = voce.get("opencode").and_then(Value::as_str)
    {
        return Scelta {
            modello: Some(opencode.to_string()),
            sostituito: true,
            motivo: format!("«{richiesto}» è fermo{fino}; al suo posto uso «{opencode}»."),
            riparti_alle: None,
        };
    }
    let mut vicina = fermo.riparti_alle;
    if let Some(stato) = stato {
        for nome in stato.modelli.keys() {
            let quando = disponibilita(Some(stato), nome, adesso_ms);
            if !quando.libero
                && let Some(t) = quando.riparti_alle
                && vicina.map(|v| t < v).unwrap_or(true)
            {
                vicina = Some(t);
            }
        }
    }
    let motivo = format!("«{richiesto}» è fermo{fino} e non c'è nessun altro modello libero.");
    let motivo = match vicina {
        Some(t) => format!("{motivo} Il primo a tornare è alle {} UTC.", ora_utc(t)),
        None => motivo,
    };
    Scelta {
        modello: None,
        sostituito: true,
        motivo,
        riparti_alle: vicina,
    }
}

fn testo_valore(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(f) = n.as_f64() {
                if f.fract() == 0.0 {
                    format!("{}", f as i64)
                } else {
                    format!("{f}")
                }
            } else {
                n.to_string()
            }
        }
        Some(other) => other.to_string(),
    }
}

fn fra(secondi: i64) -> String {
    let minuti = (secondi as f64 / 60.0).ceil().max(1.0) as i64;
    if minuti < 60 {
        return format!("fra {minuti} min");
    }
    let ore = minuti / 60;
    let resto = minuti % 60;
    if resto == 0 {
        format!("fra {ore} h")
    } else {
        format!("fra {ore} h {resto} min")
    }
}

/// Markdown table of free models ordered by score, with availability.
pub fn tabella_provider(classifica: &Value, stato: Option<&Stato>, adesso_ms: i64) -> String {
    let ranking = classifica.get("ranking").and_then(Value::as_array);
    let mut righe: Vec<(usize, &Value)> = ranking
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, voce)| {
            voce.get("opencode")
                .and_then(Value::as_str)
                .map(e_gratuito)
                .unwrap_or(false)
        })
        .collect();
    righe.sort_by(|a, b| {
        let sa = a.1.get("score").and_then(Value::as_f64).unwrap_or(0.0);
        let sb = b.1.get("score").and_then(Value::as_f64).unwrap_or(0.0);
        sb.total_cmp(&sa).then(a.0.cmp(&b.0))
    });
    let mut tabella = vec![
        "| Provider | Modello | Voto | Errori | Secondi | Oggi | Stato |".to_string(),
        "|---|---|---|---|---|---|---|".to_string(),
    ];
    for (_, voce) in righe {
        let Some(opencode) = voce.get("opencode").and_then(Value::as_str) else {
            continue;
        };
        let quando = disponibilita(stato, opencode, adesso_ms);
        let conti = stato.and_then(|s| s.modelli.get(opencode));
        let errori = voce
            .get("error_rate")
            .and_then(Value::as_f64)
            .map(|f| format!("{}%", (f * 100.0).round() as i64))
            .unwrap_or_default();
        let oggi = format!(
            "{}/{}",
            conti.map(|c| c.riusciti).unwrap_or(0),
            conti.map(|c| c.tentativi).unwrap_or(0)
        );
        let stato_riga = if quando.libero {
            "libero".to_string()
        } else {
            format!(
                "fermo, torna alle {} UTC ({})",
                ora_utc(quando.riparti_alle.unwrap_or(0)),
                fra(quando.mancano_secondi)
            )
        };
        tabella.push(format!(
            "| {} | {} | {} | {} | {} | {} | {} |",
            fornitore_di(opencode),
            opencode,
            testo_valore(voce.get("score")),
            errori,
            testo_valore(voce.get("avg_seconds")),
            oggi,
            stato_riga
        ));
    }
    tabella.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(s: &str) -> i64 {
        parse_iso_ms(s).unwrap()
    }

    const ADESSO: &str = "2026-12-09T12:16:00Z";

    fn classifica() -> Value {
        json!({
            "generated_at": "2026-12-09T06:00:00Z",
            "ranking": [
                {"src": "banco", "opencode": "anthropic/claude-opus-5-5", "score": 9.9, "probe": "ok", "error_rate": 0, "avg_seconds": 8},
                {"src": "banco", "opencode": "openvidia/nvidia/nemotron-3-ultra", "score": 9.4, "probe": "ok", "error_rate": 0.02, "avg_seconds": 20},
                {"src": "lavoro", "opencode": "opencode/deepseek-v4.1-flash-free", "score": 9.1, "probe": "ok", "error_rate": 0.05, "avg_seconds": 30},
                {"src": "lavoro", "opencode": "tokenrouter/deepseek/deepseek-v4.1-flash-free", "score": 8.9, "probe": "ok", "error_rate": 0.01, "avg_seconds": 40},
                {"src": "banco", "opencode": "openrouter-free/nvidia/nemotron:free", "score": 8.5, "probe": "errore", "error_rate": 0.2, "avg_seconds": 50}
            ]
        })
    }

    #[test]
    fn fornitore_takes_first_segment_and_merges_openrouter_free() {
        assert_eq!(
            fornitore_di("openvidia/nvidia/nemotron-3-ultra"),
            "openvidia"
        );
        assert_eq!(
            fornitore_di("openrouter/nvidia/nemotron:free"),
            "openrouter"
        );
        assert_eq!(
            fornitore_di("openrouter-free/nvidia/nemotron:free"),
            "openrouter"
        );
        assert_eq!(
            fornitore_di("opencode/deepseek-v4.1-flash-free"),
            "opencode"
        );
    }

    #[test]
    fn classifica_limit_rate_and_daily_quota() {
        let e = classifica_esito("⨯ AI_APICallError: 429 Too Many Requests");
        assert_eq!(e.tipo, "limite_frequenza");
        assert_eq!(e.attesa_secondi, None);
        assert!(e.motivo.contains("429 Too Many Requests"));

        let e = classifica_esito("Error: free-models-per-day limit reached");
        assert_eq!(e.tipo, "quota_giornaliera");
        assert!(e.motivo.contains("free-models-per-day"));

        let e = classifica_esito("retry-after: 90");
        assert_eq!(e.tipo, "limite_frequenza");
        assert_eq!(e.attesa_secondi, Some(90));
        assert_eq!(e.motivo, "retry-after: 90");

        let e = classifica_esito("429 Too Many Requests\nRetry-After: 90");
        assert_eq!(e.tipo, "limite_frequenza");
        assert_eq!(e.attesa_secondi, Some(90));
        assert!(e.motivo.contains("429"));

        let e = classifica_esito("rate limit reached, try again in 12m");
        assert_eq!(e.tipo, "limite_frequenza");
        assert_eq!(e.attesa_secondi, Some(720));

        let e = classifica_esito("quota exceeded, retry in 2 hours");
        assert_eq!(e.tipo, "limite_frequenza");
        assert_eq!(e.attesa_secondi, Some(7200));

        let e = classifica_esito("Scritto tools/herdr-squadra/provider.mjs\nFatto, nessun errore.");
        assert_eq!(e.tipo, "ok");
        assert_eq!(e.attesa_secondi, None);
        assert_eq!(e.motivo, "");

        assert_eq!(classifica_esito("model not found").tipo, "errore_modello");
        assert_eq!(
            classifica_esito("503 Service Unavailable").tipo,
            "errore_modello"
        );
        assert_eq!(classifica_esito("502 Bad Gateway").tipo, "errore_modello");

        let e = classifica_esito(&format!("{} 429", "A".repeat(200)));
        assert_eq!(e.motivo.chars().count(), 160);

        let e = classifica_esito(
            "Giro chiuso, nessun errore.\npoi at the end of day il resto.\n429 Too Many Requests",
        );
        assert_eq!(e.tipo, "limite_frequenza");
        assert!(e.motivo.contains("429 Too Many Requests"));

        let e = classifica_esito(
            "Error: Free model capacity is limited right now. Retry shortly, or add credits.",
        );
        assert_eq!(e.tipo, "limite_frequenza");
        assert!(e.motivo.to_ascii_lowercase().contains("capacity"));
    }

    #[test]
    fn ripartenza_rules() {
        let quando = ripartenza("quota_giornaliera", None, 1, ms("2026-12-09T13:00:00Z"));
        assert_eq!(fmt_iso_ms(quando), "2026-12-10T00:00:00.000Z");

        let adesso = ms("2026-12-09T12:00:00Z");
        let dopo =
            |errori| (ripartenza("limite_frequenza", None, errori, adesso) - adesso) / 60_000;
        assert_eq!(dopo(1), 5);
        assert_eq!(dopo(2), 10);
        assert_eq!(dopo(3), 20);
        assert_eq!(dopo(4), 40);
        assert_eq!(dopo(5), 60);
        assert_eq!(dopo(9), 60);

        let dopo = |errori| (ripartenza("errore_modello", None, errori, adesso) - adesso) / 60_000;
        assert_eq!(dopo(1), 10);
        assert_eq!(dopo(2), 20);
        assert_eq!(dopo(5), 120);
        assert_eq!(dopo(8), 120);

        assert_eq!(
            (ripartenza("fallito", None, 1, adesso) - adesso) / 60_000,
            5
        );

        let quando = ripartenza("quota_giornaliera", Some(90), 1, adesso);
        assert_eq!(fmt_iso_ms(quando), "2026-12-09T12:01:30.000Z");
    }

    fn stato_base() -> Stato {
        let mut modelli = BTreeMap::new();
        modelli.insert(
            "opencode/a-free".to_string(),
            Voce {
                tentativi: 2,
                riusciti: 1,
                quota_finita: false,
                riparti_alle: None,
                ultimo_motivo: "vecchio motivo".to_string(),
                errori: 1,
                minuti: 7,
            },
        );
        Stato {
            giorno: "2026-12-09".to_string(),
            modelli,
        }
    }

    #[test]
    fn registra_esito_counts_and_does_not_mutate_input() {
        let stato = stato_base();
        let prima = stato.to_value();
        let nuovo = registra_esito(
            Some(&stato),
            "opencode/a-free",
            &Esito {
                tipo: "limite_frequenza".to_string(),
                attesa_secondi: None,
                motivo: "429 Too Many Requests".to_string(),
            },
            ms("2026-12-09T12:00:00Z"),
            3,
            false,
        );
        assert_eq!(stato.to_value(), prima);
        let voce = &nuovo.modelli["opencode/a-free"];
        assert_eq!(voce.tentativi, 3);
        assert_eq!(voce.riusciti, 1);
        assert_eq!(voce.errori, 2);
        assert_eq!(voce.minuti, 10);
        assert!(!voce.quota_finita);
        assert_eq!(
            voce.riparti_alle.as_deref(),
            Some("2026-12-09T12:10:00.000Z")
        );
        assert_eq!(voce.ultimo_motivo, "429 Too Many Requests");
    }

    #[test]
    fn registra_esito_daily_quota_closes_until_midnight() {
        let nuovo = registra_esito(
            Some(&Stato {
                giorno: "2026-12-09".to_string(),
                modelli: BTreeMap::new(),
            }),
            "opencode/a-free",
            &Esito {
                tipo: "quota_giornaliera".to_string(),
                attesa_secondi: None,
                motivo: "free-models-per-day".to_string(),
            },
            ms("2026-12-09T13:00:00Z"),
            0,
            false,
        );
        let voce = &nuovo.modelli["opencode/a-free"];
        assert_eq!(voce.tentativi, 1);
        assert_eq!(voce.errori, 1);
        assert!(voce.quota_finita);
        assert_eq!(
            voce.riparti_alle.as_deref(),
            Some("2026-12-10T00:00:00.000Z")
        );
    }

    #[test]
    fn registra_esito_ok_resets_and_unapplied_ok_is_failure() {
        let mut stato = stato_base();
        let voce = stato.modelli.get_mut("opencode/a-free").unwrap();
        voce.quota_finita = true;
        voce.riparti_alle = Some("2026-12-09T14:00:00.000Z".to_string());
        let nuovo = registra_esito(
            Some(&stato),
            "opencode/a-free",
            &Esito {
                tipo: "ok".to_string(),
                attesa_secondi: None,
                motivo: String::new(),
            },
            ms("2026-12-09T13:00:00Z"),
            0,
            true,
        );
        let voce = &nuovo.modelli["opencode/a-free"];
        assert_eq!(voce.errori, 0);
        assert!(!voce.quota_finita);
        assert_eq!(voce.riparti_alle, None);
        assert_eq!(voce.riusciti, 2);
        assert_eq!(voce.tentativi, 3);

        let nuovo = registra_esito(
            Some(&Stato {
                giorno: "2026-12-09".to_string(),
                modelli: BTreeMap::new(),
            }),
            "opencode/a-free",
            &Esito {
                tipo: "ok".to_string(),
                attesa_secondi: None,
                motivo: String::new(),
            },
            ms("2026-12-09T12:00:00Z"),
            0,
            false,
        );
        let voce = &nuovo.modelli["opencode/a-free"];
        assert_eq!(voce.riusciti, 0);
        assert_eq!(voce.errori, 1);
        assert!(!voce.quota_finita);
        assert_eq!(
            voce.riparti_alle.as_deref(),
            Some("2026-12-09T12:05:00.000Z")
        );
    }

    #[test]
    fn registra_esito_day_change_resets_counters_but_keeps_future_block() {
        let mut modelli = BTreeMap::new();
        modelli.insert(
            "opencode/a-free".to_string(),
            Voce {
                tentativi: 4,
                riusciti: 2,
                quota_finita: true,
                riparti_alle: Some("2026-12-09T13:00:00.000Z".to_string()),
                ultimo_motivo: "quota".to_string(),
                errori: 3,
                minuti: 12,
            },
        );
        modelli.insert(
            "opencode/b-free".to_string(),
            Voce {
                tentativi: 1,
                riusciti: 0,
                quota_finita: false,
                riparti_alle: Some("2026-12-09T11:00:00.000Z".to_string()),
                ultimo_motivo: "429".to_string(),
                errori: 1,
                minuti: 2,
            },
        );
        let stato = Stato {
            giorno: "2026-12-08".to_string(),
            modelli,
        };
        let nuovo = registra_esito(
            Some(&stato),
            "opencode/c-free",
            &Esito {
                tipo: "ok".to_string(),
                attesa_secondi: None,
                motivo: String::new(),
            },
            ms("2026-12-09T12:00:00Z"),
            0,
            true,
        );
        assert_eq!(nuovo.giorno, "2026-12-09");
        let a = &nuovo.modelli["opencode/a-free"];
        assert_eq!((a.tentativi, a.riusciti, a.errori, a.minuti), (0, 0, 0, 0));
        assert!(!a.quota_finita);
        assert_eq!(a.riparti_alle.as_deref(), Some("2026-12-09T13:00:00.000Z"));
        let b = &nuovo.modelli["opencode/b-free"];
        assert_eq!((b.tentativi, b.errori), (0, 0));
        assert_eq!(b.riparti_alle, None);
        assert_eq!(nuovo.modelli["opencode/c-free"].riusciti, 1);
    }

    #[test]
    fn disponibilita_past_is_free_future_is_not() {
        let adesso = ms(ADESSO);
        let vuoto = Stato {
            giorno: "2026-12-09".to_string(),
            modelli: BTreeMap::new(),
        };
        let d = disponibilita(Some(&vuoto), "openvidia/x", adesso);
        assert!(d.libero);
        assert_eq!(d.mancano_secondi, 0);

        let mut passata = Stato::default();
        passata.modelli.insert(
            "openvidia/x".to_string(),
            Voce {
                riparti_alle: Some("2026-12-09T11:00:00.000Z".to_string()),
                ..Default::default()
            },
        );
        assert!(disponibilita(Some(&passata), "openvidia/x", adesso).libero);

        let mut futura = Stato::default();
        futura.modelli.insert(
            "openvidia/x".to_string(),
            Voce {
                riparti_alle: Some("2026-12-09T12:26:00.000Z".to_string()),
                ..Default::default()
            },
        );
        let d = disponibilita(Some(&futura), "openvidia/x", adesso);
        assert!(!d.libero);
        assert_eq!(d.mancano_secondi, 600);
        assert_eq!(
            fmt_iso_ms(d.riparti_alle.unwrap()),
            "2026-12-09T12:26:00.000Z"
        );
    }

    #[test]
    fn scegli_modello_free_prefers_unused_provider() {
        let adesso = ms(ADESSO);
        let vuoto = Stato {
            giorno: "2026-12-09".to_string(),
            modelli: BTreeMap::new(),
        };
        let scelta = scegli_modello(
            "opencode/deepseek-v4.1-flash-free",
            &classifica(),
            Some(&vuoto),
            adesso,
            &[],
        );
        assert!(!scelta.sostituito);
        assert_eq!(
            scelta.modello.as_deref(),
            Some("opencode/deepseek-v4.1-flash-free")
        );

        let mut stato = Stato::default();
        stato.modelli.insert(
            "openvidia/nvidia/nemotron-3-ultra".to_string(),
            Voce {
                riparti_alle: Some("2026-12-09T14:00:00.000Z".to_string()),
                ..Default::default()
            },
        );
        let scelta = scegli_modello(
            "openvidia/nvidia/nemotron-3-ultra",
            &classifica(),
            Some(&stato),
            adesso,
            &["opencode/deepseek-v4.1-flash-free".to_string()],
        );
        assert!(scelta.sostituito);
        assert_eq!(
            scelta.modello.as_deref(),
            Some("tokenrouter/deepseek/deepseek-v4.1-flash-free")
        );
        assert!(
            scelta
                .motivo
                .contains("«openvidia/nvidia/nemotron-3-ultra» è fermo fino alle 14:00 UTC")
        );
    }

    #[test]
    fn scegli_modello_never_picks_paid_models() {
        let adesso = ms(ADESSO);
        let classifica = json!({"ranking": [
            {"opencode": "anthropic/claude-opus-5-5", "score": 99, "probe": "ok"},
            {"opencode": "tokenrouter/openai/gpt-6", "score": 98, "probe": "ok"}
        ]});
        let mut stato = Stato::default();
        stato.modelli.insert(
            "opencode/deepseek-v4.1-flash-free".to_string(),
            Voce {
                riparti_alle: Some("2026-12-09T14:00:00.000Z".to_string()),
                ..Default::default()
            },
        );
        let scelta = scegli_modello(
            "opencode/deepseek-v4.1-flash-free",
            &classifica,
            Some(&stato),
            adesso,
            &[],
        );
        assert_eq!(scelta.modello, None);
    }

    #[test]
    fn scegli_modello_without_probe_field_knows_experiential() {
        let adesso = ms("2026-12-09T10:00:00Z");
        let classifica = json!({"ranking": [
            {"opencode": "experiential/gpt-6-luna:free", "score": 0.7},
            {"opencode": "abbonamento/modello-a-pagamento", "score": 1}
        ]});
        let mut stato = Stato::default();
        stato.modelli.insert(
            "opencode/a-free".to_string(),
            Voce {
                tentativi: 1,
                riparti_alle: Some("2026-12-09T14:00:00.000Z".to_string()),
                errori: 1,
                ..Default::default()
            },
        );
        let scelta = scegli_modello("opencode/a-free", &classifica, Some(&stato), adesso, &[]);
        assert_eq!(
            scelta.modello.as_deref(),
            Some("experiential/gpt-6-luna:free")
        );
    }

    #[test]
    fn scegli_modello_all_stopped_returns_nearest_restart() {
        let adesso = ms(ADESSO);
        let mut stato = Stato::default();
        for (m, t) in [
            (
                "openvidia/nvidia/nemotron-3-ultra",
                "2026-12-09T14:00:00.000Z",
            ),
            (
                "opencode/deepseek-v4.1-flash-free",
                "2026-12-09T13:00:00.000Z",
            ),
            (
                "tokenrouter/deepseek/deepseek-v4.1-flash-free",
                "2026-12-09T15:00:00.000Z",
            ),
        ] {
            stato.modelli.insert(
                m.to_string(),
                Voce {
                    riparti_alle: Some(t.to_string()),
                    ..Default::default()
                },
            );
        }
        let scelta = scegli_modello(
            "openvidia/nvidia/nemotron-3-ultra",
            &classifica(),
            Some(&stato),
            adesso,
            &[],
        );
        assert!(scelta.sostituito);
        assert_eq!(scelta.modello, None);
        assert_eq!(
            fmt_iso_ms(scelta.riparti_alle.unwrap()),
            "2026-12-09T13:00:00.000Z"
        );
        assert!(
            scelta
                .motivo
                .contains("non c'è nessun altro modello libero")
        );
    }

    #[test]
    fn tabella_provider_lists_free_models_sorted() {
        let adesso = ms(ADESSO);
        let mut stato = Stato::default();
        stato.modelli.insert(
            "openvidia/nvidia/nemotron-3-ultra".to_string(),
            Voce {
                riusciti: 3,
                tentativi: 4,
                ..Default::default()
            },
        );
        stato.modelli.insert(
            "opencode/deepseek-v4.1-flash-free".to_string(),
            Voce {
                tentativi: 2,
                riparti_alle: Some("2026-12-09T14:30:00.000Z".to_string()),
                ..Default::default()
            },
        );
        let tabella = tabella_provider(&classifica(), Some(&stato), adesso);
        let righe: Vec<&str> = tabella.split('\n').collect();
        assert_eq!(
            righe[0],
            "| Provider | Modello | Voto | Errori | Secondi | Oggi | Stato |"
        );
        assert!(tabella.contains(
            "| openvidia | openvidia/nvidia/nemotron-3-ultra | 9.4 | 2% | 20 | 3/4 | libero |"
        ));
        assert!(tabella.contains("| opencode | opencode/deepseek-v4.1-flash-free | 9.1 | 5% | 30 | 0/2 | fermo, torna alle 14:30 UTC (fra 2 h 14 min) |"));
        assert!(
            tabella.find("openvidia/nvidia/nemotron-3-ultra").unwrap()
                < tabella.find("opencode/deepseek-v4.1-flash-free").unwrap()
        );
        assert!(!tabella.contains("anthropic"));
    }

    #[test]
    fn state_file_missing_or_broken_gives_todays_empty_state() {
        let dir = tempfile::tempdir().unwrap();
        let adesso = ms(ADESSO);
        let vuoto = Stato {
            giorno: "2026-12-09".to_string(),
            modelli: BTreeMap::new(),
        };
        assert_eq!(leggi_stato(&dir.path().join("manca.json"), adesso), vuoto);
        let rotto = dir.path().join("rotto.json");
        std::fs::write(&rotto, "{non json").unwrap();
        assert_eq!(leggi_stato(&rotto, adesso), vuoto);
    }

    #[test]
    fn state_file_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let percorso = dir.path().join("sotto").join("provider-stato.json");
        let mut modelli = BTreeMap::new();
        modelli.insert(
            "opencode/a-free".to_string(),
            Voce {
                tentativi: 1,
                riusciti: 1,
                errori: 0,
                minuti: 2,
                ..Default::default()
            },
        );
        let stato = Stato {
            giorno: "2026-12-09".to_string(),
            modelli,
        };
        scrivi_stato(&percorso, &stato).unwrap();
        assert_eq!(leggi_stato(&percorso, ms("2026-12-10T00:00:00Z")), stato);
    }

    #[test]
    fn leggi_ripartenza_handles_absolute_and_relative_waits() {
        let ora = ms("2026-12-12T16:12:00Z");
        assert_eq!(
            fmt_iso_ms(
                leggi_ripartenza(
                    "daily free limit. It resets at 00:00 UTC on Dec 13, in about 9 hours",
                    ora
                )
                .unwrap()
            ),
            "2026-12-13T00:01:00.000Z"
        );
        assert_eq!(
            fmt_iso_ms(
                leggi_ripartenza("resets at 14:30 UTC", ms("2026-12-12T13:00:00Z")).unwrap()
            ),
            "2026-12-12T14:31:00.000Z"
        );
        assert_eq!(
            fmt_iso_ms(
                leggi_ripartenza("resets at 14:30:05 UTC", ms("2026-12-12T15:00:00Z")).unwrap()
            ),
            "2026-12-13T14:31:05.000Z"
        );
        assert_eq!(
            fmt_iso_ms(
                leggi_ripartenza("resets at 00:00 UTC on Jan 2", ms("2026-12-30T10:00:00Z"))
                    .unwrap()
            ),
            "2027-01-02T00:01:00.000Z"
        );
        assert_eq!(
            fmt_iso_ms(leggi_ripartenza("limit, in about 9 hours", ora).unwrap()),
            "2026-12-13T01:13:00.000Z"
        );
        assert_eq!(
            fmt_iso_ms(leggi_ripartenza("retry-after: 30", ora).unwrap()),
            "2026-12-12T16:13:30.000Z"
        );
        assert!(leggi_ripartenza("tutto bene", ora).is_none());
        assert!(leggi_ripartenza("resets at 99:99 UTC", ora).is_none());
    }
}
