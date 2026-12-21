//! Project lessons: the gate writes one line per real error into
//! `.teamswarm/memoria.md`, an order selects at most 40 memory lines by role
//! and touched files, and team/role brains live under `.teamswarm/brain`.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

pub const RIGHE_MEMORIA_ORDINE: usize = 40;
pub const CARTELLA_MEMORIA: &str = ".teamswarm";
pub const NOME_MEMORIA: &str = "memoria.md";
pub const CARTELLA_BRAIN: &str = "brain";
pub const NOME_BRAIN_SQUADRA: &str = "squadra.md";
pub const CARTELLA_BRAIN_RUOLI: &str = "agenti";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RigaLezione {
    pub data: String,
    pub conteggio: i64,
    pub contenuto: String,
}

pub fn percorso_brain(repo: &Path, ruolo: Option<&str>) -> PathBuf {
    let base = repo.join(CARTELLA_MEMORIA).join(CARTELLA_BRAIN);
    match ruolo {
        Some(r) => base.join(CARTELLA_BRAIN_RUOLI).join(format!("{r}.md")),
        None => base.join(NOME_BRAIN_SQUADRA),
    }
}

pub fn percorso_memoria(repo: &Path) -> PathBuf {
    let nuovo = repo.join(CARTELLA_MEMORIA);
    let vecchio = repo.join(".squadra");
    let base = if !nuovo.join(NOME_MEMORIA).exists() && !nuovo.exists() && vecchio.exists() {
        vecchio
    } else {
        nuovo
    };
    base.join(NOME_MEMORIA)
}

pub fn senza_ansi(testo: &str) -> String {
    let mut out = String::new();
    let mut chars = testo.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            while let Some(&n) = chars.peek() {
                chars.next();
                if n == 'm' {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

pub fn pulisci(testo: &str) -> String {
    senza_ansi(testo)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn lunghezze_parola(testo: &str, parola: &str) -> bool {
    let low = testo.to_lowercase();
    let p = parola.to_lowercase();
    let mut da = 0;
    while let Some(pos) = low[da..].find(&p) {
        let start = da + pos;
        let end = start + p.len();
        let prima_ok = low[..start]
            .chars()
            .next_back()
            .map(|c| !c.is_ascii_alphanumeric())
            .unwrap_or(true);
        let dopo_ok = low[end..]
            .chars()
            .next()
            .map(|c| !c.is_ascii_alphanumeric())
            .unwrap_or(true);
        if prima_ok && dopo_ok {
            return true;
        }
        da = end;
    }
    false
}

/// True when a line looks like it carries a credential or private key.
pub fn sembra_segreto(testo: &str) -> bool {
    let t = testo;
    if t.contains("-----BEGIN ") && t.contains("PRIVATE KEY-----") {
        return true;
    }
    let lower = t.to_lowercase();
    if lower.contains("bearer ")
        && let Some(pos) = lower.find("bearer ")
    {
        let rest = &t[pos + 7..];
        let token: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || "._~+/-".contains(*c))
            .collect();
        if token.len() >= 12 {
            return true;
        }
    }
    let prefissi = [
        "sk-",
        "sk_",
        "pk-",
        "pk_",
        "rk-",
        "rk_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "xoxb-",
        "xoxa-",
        "xoxp-",
        "xoxr-",
        "xoxs-",
    ];
    for pref in prefissi {
        let mut da = 0;
        let l = t.to_lowercase();
        while let Some(pos) = l[da..].find(pref) {
            let start = da + pos;
            let before_ok = start == 0
                || !lower[..start]
                    .chars()
                    .next_back()
                    .map(|c| c.is_ascii_alphanumeric())
                    .unwrap_or(false);
            let after = &t[start + pref.len()..];
            let token: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if before_ok && token.len() >= 8 {
                return true;
            }
            da = start + pref.len();
        }
    }
    // Google API keys: AIza + 20+ chars.
    if let Some(pos) = t.find("AIza") {
        let after = &t[pos + 4..];
        let len = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .count();
        if len >= 20 {
            return true;
        }
    }
    for chiave in [
        "api_key", "apikey", "api-key", "token", "secret", "password", "passwd",
    ] {
        if let Some(pos) = lower.find(chiave) {
            let mut rest = &t[pos + chiave.len()..];
            rest = rest.trim_start();
            if let Some(r) = rest.strip_prefix(':').or_else(|| rest.strip_prefix('=')) {
                let r = r.trim_start().trim_start_matches(['\'', '"']);
                let valore: String = r
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || "._/+@-".contains(*c))
                    .collect();
                if valore.len() >= 8 {
                    return true;
                }
            }
        }
    }
    false
}

fn strip_marker(testo: &str) -> String {
    let t = testo.trim_start();
    for pref in ["- ", "* ", "• "] {
        if let Some(rest) = t.strip_prefix(pref) {
            return rest.trim_start().to_string();
        }
    }
    t.to_string()
}

fn data_da_ms(adesso_ms: i64) -> String {
    crate::allerte::ms_iso(adesso_ms).chars().take(10).collect()
}

/// Add one proof-backed lesson to the team brain or a role brain; duplicates only raise the counter.
pub fn registra_lezione_brain(
    repo: &Path,
    riga: &str,
    prova: &str,
    ruolo: Option<&str>,
    squadra: bool,
    adesso_ms: i64,
) -> Result<Value, String> {
    if !repo.exists() {
        return Err("repo non valido".into());
    }
    let testo = strip_marker(&pulisci(riga));
    let p = pulisci(prova);
    if testo.is_empty() {
        return Err("manca la riga della lezione".into());
    }
    if p.is_empty() || p.chars().all(|c| c == '-') {
        return Err("manca la prova: usa --prova \"<comando o file>\"".into());
    }
    if ruolo.is_some() && squadra {
        return Err("scegli --ruolo oppure --squadra, non tutti e due".into());
    }
    if sembra_segreto(&format!("{testo} {p}")) {
        return Err("rifiutata: la riga sembra contenere un segreto".into());
    }
    if let Some(r) = ruolo
        && !ruolo_valido(r)
    {
        return Err("ruolo non valido: usa minuscole, cifre o trattini".into());
    }
    let percorso = percorso_brain(repo, ruolo);
    if let Some(parent) = percorso.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut righe: Vec<String> = std::fs::read_to_string(&percorso)
        .unwrap_or_default()
        .replace("\r\n", "\n")
        .split('\n')
        .map(str::to_string)
        .collect();
    while righe.last().map(|r| r.is_empty()).unwrap_or(false) {
        righe.pop();
    }
    let data = data_da_ms(adesso_ms);
    let contenuto = format!("{testo} | prova: {p}");
    let mut trovata = false;
    let mut conteggio = 1i64;
    for r in righe.iter_mut() {
        if let Some(letta) = parse_riga_lezione(r)
            && letta.contenuto == contenuto
        {
            conteggio = letta.conteggio + 1;
            *r = format!("- {data} [x{conteggio}] {contenuto}");
            trovata = true;
            break;
        }
    }
    if !trovata {
        righe.push(format!("- {data} [x1] {contenuto}"));
    }
    std::fs::write(&percorso, format!("{}\n", righe.join("\n"))).map_err(|e| e.to_string())?;
    Ok(json!({
        "percorso": percorso.to_string_lossy(),
        "nuova": !trovata,
        "conteggio": conteggio,
        "riga": format!("- {data} [x{conteggio}] {contenuto}")
    }))
}

fn ruolo_valido(ruolo: &str) -> bool {
    let mut chars = ruolo.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    ruolo.len() <= 31 && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Move proof-backed lines of a worker LEARNED section into the brain of its role.
pub fn registra_learned_brain(
    repo: &Path,
    ruolo: &str,
    learned: &[String],
    adesso_ms: i64,
) -> Vec<Value> {
    if !repo.exists() || ruolo.is_empty() {
        return Vec::new();
    }
    let mut esiti = Vec::new();
    for voce in learned {
        if let Some((riga, prova)) = split_learned(voce)
            && let Ok(esito) =
                registra_lezione_brain(repo, &riga, &prova, Some(ruolo), false, adesso_ms)
        {
            esiti.push(esito);
        }
    }
    esiti
}

fn split_learned(voce: &str) -> Option<(String, String)> {
    let barra = voce.find('|')?;
    let riga = voce[..barra].trim();
    let resto = voce[barra + 1..].trim_start();
    let low = resto.to_lowercase();
    if !low.starts_with("prova") {
        return None;
    }
    let dopo = resto[5..].trim_start();
    let dopo = dopo.strip_prefix(':')?.trim_start();
    let prova = dopo.trim();
    if riga.is_empty() || prova.is_empty() || prova.chars().all(|c| c == '-') {
        return None;
    }
    Some((riga.to_string(), prova.to_string()))
}

fn e_rumore(riga: &str) -> bool {
    let low = riga.to_lowercase();
    if riga.starts_with('>') || low.starts_with("warning:") {
        return true;
    }
    if (low.starts_with("npm ") || low.starts_with("pnpm ") || low.starts_with("yarn "))
        && (low.contains(" notice") || low.contains(" warn"))
    {
        return true;
    }
    if riga.starts_with("at ")
        || riga.starts_with("❯ ")
        || riga.starts_with("(node:")
        || riga == "#"
    {
        return true;
    }
    let parole = [
        "Test Files",
        "Tests",
        "Snapshots",
        "Duration",
        "Start at",
        "Transform",
        "Collect",
        "Environment",
        "Prepare",
        "RUN",
        "PASS",
        "Watch",
    ];
    for p in parole {
        if let Some(rest) = riga.strip_prefix(p) {
            let dopo_ok = rest
                .chars()
                .next()
                .map(|c| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(true);
            if dopo_ok {
                return true;
            }
        }
    }
    for p in [
        "ELIFECYCLE",
        "Command failed",
        "ERR_PNPM",
        "Lifecycle script",
    ] {
        if riga.starts_with(p) {
            return true;
        }
    }
    if let Some(rest) = riga.strip_prefix(['○', '✓', '✔'])
        && rest.starts_with(char::is_whitespace)
    {
        return true;
    }
    if riga.len() >= 3 && riga.chars().all(|c| c == '-') {
        return true;
    }
    let ui = [
        "build auto",
        "esc interrupt",
        "ctrl+p",
        "⏵",
        "▌",
        "└",
        "├",
        "│",
        "╭",
        "╰",
    ];
    if ui.iter().any(|p| low.starts_with(p)) {
        return true;
    }
    false
}

fn ha_error_ts_o_e(riga: &str) -> bool {
    let low = riga.to_lowercase();
    // error TSxxxx or error Exxx
    if let Some(pos) = low.find("error") {
        let rest = low[pos + 5..].trim_start();
        let mut chars = rest.chars();
        if let Some(pref) = chars.next()
            && (pref == 't' || pref == 'e')
        {
            let dopo: String = chars.collect();
            let _ = dopo;
        }
        // simpler: error + whitespace + (ts|e) + digits
        let mut r = low[pos + 5..].trim_start();
        for p in ["ts", "e"] {
            if let Some(x) = r.strip_prefix(p) {
                let digits = x.chars().take_while(|c| c.is_ascii_digit()).count();
                if digits >= 1 {
                    if p == "e" && digits < 3 {
                        r = x;
                        continue;
                    }
                    return true;
                }
                r = x;
            }
        }
        let _ = r;
    }
    false
}

fn e_forte(riga: &str) -> bool {
    let low = riga.to_lowercase();
    if ha_error_ts_o_e(riga) {
        return true;
    }
    // \bTS\d{4}\b or \bE\d{3}\b
    for (pref, cifre) in [("ts", 4usize), ("e", 3usize)] {
        let mut da = 0;
        while let Some(pos) = low[da..].find(pref) {
            let start = da + pos;
            let before_ok = start == 0
                || !low[..start]
                    .chars()
                    .next_back()
                    .map(|c| c.is_ascii_alphanumeric())
                    .unwrap_or(false);
            if before_ok {
                let after = &low[start + pref.len()..];
                let n = after.chars().take_while(|c| c.is_ascii_digit()).count();
                if n == cifre {
                    let dopo_ok = after[n..]
                        .chars()
                        .next()
                        .map(|c| !c.is_ascii_alphanumeric())
                        .unwrap_or(true);
                    if dopo_ok {
                        return true;
                    }
                }
            }
            da = start + pref.len();
        }
    }
    if let Some(pos) = low.find("error") {
        let rest = &low[pos + 5..];
        // error:[ or error[x]:
        let rest = if let Some(r) = rest.strip_prefix('[') {
            match r.find(']') {
                Some(end) => &r[end + 1..],
                None => rest,
            }
        } else {
            rest
        };
        if rest.trim_start().starts_with(':') {
            return true;
        }
    }
    if riga.split_whitespace().any(|p| p == "FAIL") {
        return true;
    }
    for p in [
        "AssertionError",
        "TypeError",
        "ReferenceError",
        "SyntaxError",
        "RangeError",
    ] {
        if lunghezze_parola(riga, p) {
            return true;
        }
    }
    for p in ["panic", "fatal", "traceback", "exception"] {
        if low.contains(p) {
            return true;
        }
    }
    for p in [
        "mismatched types",
        "cannot find",
        "not assignable",
        "does not exist",
        "failed",
    ] {
        if low.contains(p) {
            return true;
        }
    }
    if low.contains("expected ") && low.contains(" received") {
        return true;
    }
    for p in [
        "manca",
        "mancante",
        "non importa",
        "nessuna risposta",
        "rotto",
        "rotta",
        "fallito",
        "fallita",
    ] {
        if lunghezze_parola(riga, p) {
            return true;
        }
    }
    riga.starts_with('×') || riga.starts_with('✕')
}

/// First real error line from the gate log, skipping runner noise and blank lines.
pub fn estrai_primo_errore(testo: &str, passo: &str) -> String {
    let pulito = senza_ansi(testo);
    let righe: Vec<&str> = pulito
        .split('\n')
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .collect();
    let vere: Vec<&str> = righe.iter().copied().filter(|r| !e_rumore(r)).collect();
    let forte = vere.iter().copied().find(|r| e_forte(r));
    let scelta = forte
        .or_else(|| vere.first().copied())
        .map(str::to_string)
        .unwrap_or_else(|| {
            format!(
                "cancello {} rosso",
                if passo.is_empty() { "passo" } else { passo }
            )
        });
    let una = pulisci(&scelta);
    if una.chars().count() > 220 {
        let mut t: String = una.chars().take(217).collect();
        t.push_str("...");
        t
    } else {
        una
    }
}

/// Short Italian action tied to the gate step and to the error itself.
pub fn cosa_fare(passo: &str, errore: &str) -> String {
    let testo = format!("{passo} {errore}").to_lowercase();
    if [
        "ciclo infinito",
        "nessuna risposta",
        "scaduto",
        "timeout",
        "stato 124",
        "stato 137",
    ]
    .iter()
    .any(|p| testo.contains(p))
    {
        return "togli il ciclo infinito o accorcia la simulazione".into();
    }
    if testo.contains("completezza")
        || (testo.contains("manca") && testo.contains("file"))
        || (testo.contains("file") && testo.contains("manca"))
    {
        return "scrivi tutti i file richiesti dall'ordine".into();
    }
    if lunghezze_parola(&testo, "import") || testo.contains("non importa") {
        return "importa le funzioni vere dal modulo sotto test".into();
    }
    if testo.contains("sculta") {
        return "correggi lo script .sculta seguendo la guida del mandato".into();
    }
    if testo.contains("cannot find module") || testo.contains("ts2307") {
        return "usa solo nomi e import già presenti nell'ordine o nei file".into();
    }
    if testo.contains("not assignable") || testo.contains("tipo sbagliato") || ha_ts_quattro(&testo)
    {
        return "correggi il tipo o il valore segnalato da tsc senza cambiare il comportamento"
            .into();
    }
    if testo.contains("mismatched types") || testo.contains("error[e") {
        return "correggi il tipo segnalato da rustc senza cambiare il comportamento".into();
    }
    let azione = match passo {
        "tsc" => "correggi il tipo o l'import segnalato da tsc senza cambiare il comportamento",
        "test" => "correggi il codice o il test vero senza indebolire le prove",
        "rustfmt" => "formatta i file Rust con cargo fmt e committa",
        "clippy" => "togli il warning clippy indicato senza allow o ignore",
        "cargo-test" => "correggi il test Rust che fallisce senza ridurre le prove",
        "completezza" => "scrivi tutti i file richiesti dall'ordine",
        "import" => "importa le funzioni vere dal modulo sotto test",
        "sculta" => "correggi lo script .sculta seguendo la guida del mandato",
        _ => "correggi l'errore del cancello e riprova",
    };
    azione.to_string()
}

fn ha_ts_quattro(testo: &str) -> bool {
    let bytes = testo.as_bytes();
    let mut i = 0;
    while i + 6 <= bytes.len() {
        if (bytes[i] == b't' || bytes[i] == b'T') && bytes[i + 1] == b's' {
            let prima_ok =
                i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            let dopo = &testo[i + 2..];
            let n = dopo.chars().take_while(|c| c.is_ascii_digit()).count();
            if prima_ok && n == 4 {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn estensione_ammessa(coda: &str) -> bool {
    matches!(
        coda,
        "ts" | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "rs"
            | "sculta"
            | "json"
            | "md"
            | "py"
            | "go"
            | "java"
            | "rb"
            | "sh"
            | "yml"
            | "yaml"
            | "toml"
    )
}

fn trovati_file(errore: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut token = String::new();
    let mut tokens: Vec<String> = Vec::new();
    for c in errore.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | '-' | '/') {
            token.push(c);
        } else {
            if !token.is_empty() {
                tokens.push(std::mem::take(&mut token));
            }
        }
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    for t in tokens {
        let mut t = t.trim_end_matches(['.', ':', ',', ';', ')']).to_string();
        if let Some(rest) = t.strip_prefix("./") {
            t = rest.to_string();
        }
        if let Some(dot) = t.rfind('.') {
            let base = &t[..dot];
            let ext = &t[dot + 1..];
            if !base.is_empty()
                && !base.ends_with('/')
                && estensione_ammessa(ext)
                && !out.iter().any(|x| x == &t)
            {
                out.push(t);
            }
        }
    }
    out
}

/// Proof file named by the error, or the closest test/file from the worker changes.
pub fn file_di_prova(errore: &str, buoni: &[String]) -> String {
    let fonti: Vec<String> = buoni
        .iter()
        .map(|f| f.strip_prefix("./").unwrap_or(f).to_string())
        .collect();
    let trovati = trovati_file(errore);
    if let Some(f) = trovati.iter().find(|f| fonti.contains(f)) {
        return f.clone();
    }
    if let Some(f) = trovati.first() {
        return f.clone();
    }
    if let Some(f) = fonti.iter().find(|f| {
        [".test.ts", ".test.tsx", ".test.mjs", ".test.js"]
            .iter()
            .any(|s| f.ends_with(s))
    }) {
        return f.clone();
    }
    fonti.first().cloned().unwrap_or_else(|| "-".into())
}

fn contenuto_lezione(errore: &str, azione: &str, prova: &str) -> String {
    let e = {
        let p = pulisci(errore);
        if p.is_empty() {
            "errore del cancello".to_string()
        } else {
            p
        }
    };
    let c = {
        let p = pulisci(azione);
        if p.is_empty() {
            "correggi l'errore del cancello e riprova".to_string()
        } else {
            p
        }
    };
    let p = {
        let x = pulisci(prova);
        if x.is_empty() { "-".to_string() } else { x }
    };
    format!("{e}: {c} | prova: {p}")
}

/// Format one memory line: date, duplicate counter, error and action, proof file.
pub fn formatta_riga_lezione(
    errore: &str,
    azione: &str,
    prova: &str,
    data: &str,
    conteggio: i64,
) -> String {
    let n = std::cmp::max(1, conteggio);
    format!(
        "- {data} [x{n}] {}",
        contenuto_lezione(errore, azione, prova)
    )
}

pub fn parse_riga_lezione(riga: &str) -> Option<RigaLezione> {
    let rest = riga.strip_prefix("- ")?;
    let b = rest.as_bytes();
    if b.len() < 17 {
        return None;
    }
    if b[4] != b'-' || b[7] != b'-' || b[10] != b' ' || &rest[11..13] != "[x" {
        return None;
    }
    if !b[..10].iter().enumerate().all(|(i, c)| {
        if i == 4 || i == 7 {
            *c == b'-'
        } else {
            c.is_ascii_digit()
        }
    }) {
        return None;
    }
    let close = rest[13..].find("] ")? + 13;
    let conteggio: i64 = rest[13..close].parse().ok()?;
    let contenuto = rest[close + 2..].to_string();
    if contenuto.is_empty() {
        return None;
    }
    Some(RigaLezione {
        data: rest[..10].to_string(),
        conteggio,
        contenuto,
    })
}

/// Add one lesson line for a real gate error. The same line seen again only
/// increments its counter and refreshes the date; manual lines stay untouched.
pub fn registra_lezione(
    repo: &Path,
    errore: &str,
    azione: &str,
    prova: &str,
    adesso_ms: i64,
) -> Option<Value> {
    if !repo.exists() {
        return None;
    }
    let percorso = percorso_memoria(repo);
    if let Some(parent) = percorso.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut righe: Vec<String> = std::fs::read_to_string(&percorso)
        .unwrap_or_default()
        .replace("\r\n", "\n")
        .split('\n')
        .map(str::to_string)
        .collect();
    while righe.last().map(|r| r.is_empty()).unwrap_or(false) {
        righe.pop();
    }
    let data = data_da_ms(adesso_ms);
    let contenuto = contenuto_lezione(errore, azione, prova);
    let mut trovata = false;
    let mut conteggio = 1i64;
    for r in righe.iter_mut() {
        if let Some(letta) = parse_riga_lezione(r)
            && letta.contenuto == contenuto
        {
            conteggio = letta.conteggio + 1;
            *r = formatta_riga_lezione(errore, azione, prova, &data, conteggio);
            trovata = true;
            break;
        }
    }
    if !trovata {
        righe.push(formatta_riga_lezione(errore, azione, prova, &data, 1));
    }
    std::fs::write(&percorso, format!("{}\n", righe.join("\n"))).ok()?;
    Some(json!({
        "percorso": percorso.to_string_lossy(),
        "riga": formatta_riga_lezione(errore, azione, prova, &data, conteggio),
        "conteggio": conteggio,
        "nuova": !trovata
    }))
}

/// Record the first real error of a failed gate; never breaks the gate itself.
pub fn registra_errore_cancello(
    repo: &Path,
    passo: &str,
    testo: &str,
    buoni: &[String],
    adesso_ms: i64,
) -> Option<Value> {
    let errore = estrai_primo_errore(testo, passo);
    let azione = cosa_fare(passo, &errore);
    let prova = file_di_prova(&errore, buoni);
    registra_lezione(repo, &errore, &azione, &prova, adesso_ms)
}

fn riga_learned_match(riga: &str) -> Option<String> {
    let t = riga.trim_start();
    let senza_heading = if let Some(rest) = t.strip_prefix('#') {
        let rest = rest.trim_start_matches('#');
        if rest.starts_with(' ') {
            rest.trim_start()
        } else {
            t
        }
    } else {
        t
    };
    let low = senza_heading.to_lowercase();
    if !low.starts_with("learned") {
        return None;
    }
    let rest = &senza_heading[7..];
    let rest_trim = rest.trim_start();
    let rest_trim = rest_trim.strip_prefix(':').unwrap_or(rest_trim);
    // validate trailing part: only ':' or spaces before content; regex allows optional colon
    let _ = rest_trim;
    Some(rest_trim.trim().to_string())
}

/// LEARNED lines printed at the bottom of a worker report (one lesson per line, with proof).
pub fn estrai_learned(testo: &str) -> Vec<String> {
    let normalizzato = senza_ansi(testo).replace("\r\n", "\n");
    let righe: Vec<&str> = normalizzato.split('\n').collect();
    let mut indice: Option<usize> = None;
    for i in (0..righe.len()).rev() {
        if riga_learned_match(righe[i]).is_some() {
            indice = Some(i);
            break;
        }
    }
    let Some(indice) = indice else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    let aggiungi = |riga: &str, out: &mut Vec<String>| {
        let mut s = riga.trim().to_string();
        for pref in ["- ", "* ", "• "] {
            if let Some(rest) = s.strip_prefix(pref) {
                s = rest.to_string();
                break;
            }
        }
        // strip numbered list `N. ` / `N) `
        let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let rest = &s[digits.len()..];
            if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
                s = r.to_string();
            }
        }
        let s = s.trim().to_string();
        if s.is_empty() {
            return;
        }
        let low = s.to_lowercase();
        if ["none", "nessuna", "nessun", "niente", "n/a", "-"].contains(&low.as_str()) {
            return;
        }
        let pulito = pulisci(&s);
        if !pulito.is_empty() && !out.contains(&pulito) {
            out.push(pulito);
        }
    };
    let inline = riga_learned_match(righe[indice]).unwrap_or_default();
    if !inline.is_empty() {
        aggiungi(&inline, &mut out);
    }
    let mut iniziato = !inline.is_empty();
    for riga in &righe[indice + 1..] {
        let t = riga.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("```") {
            continue;
        }
        // heading
        {
            let hashes = t.chars().take_while(|c| *c == '#').count();
            if (1..=6).contains(&hashes) && t.chars().nth(hashes) == Some(' ') {
                break;
            }
        }
        let low = t.to_lowercase();
        let ui = [
            "build auto",
            "esc interrupt",
            "ctrl+p",
            "⏵",
            "▌",
            "└",
            "├",
            "│",
            "╭",
            "╰",
        ];
        if ui.iter().any(|p| low.starts_with(p)) {
            break;
        }
        // ^[A-Z][A-Z0-9 _-]{2,}:?\s*$
        let mut chars = t.chars();
        if let Some(primo) = chars.next()
            && primo.is_ascii_uppercase()
        {
            let resto: String = chars.collect();
            let corpo = resto.strip_suffix(':').unwrap_or(&resto).trim_end();
            if corpo.len() >= 2
                && corpo.chars().all(|c| {
                    c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ' || c == '_' || c == '-'
                })
            {
                break;
            }
        }
        let bullet = ["- ", "* ", "• "].iter().any(|p| t.starts_with(p));
        let numbered = {
            let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
            !digits.is_empty()
                && (t[digits.len()..].starts_with(". ") || t[digits.len()..].starts_with(") "))
        };
        if bullet || numbered {
            iniziato = true;
            aggiungi(t, &mut out);
            continue;
        }
        if !iniziato {
            iniziato = true;
            aggiungi(t, &mut out);
            continue;
        }
        break;
    }
    out.truncate(20);
    out
}

fn parole_vuote() -> &'static [&'static str] {
    &[
        "della", "delle", "dello", "degli", "nella", "nelle", "nello", "negli", "sulla", "sulle",
        "sullo", "sono", "come", "anche", "dopo", "prima", "senza", "ogni", "questo", "questa",
        "questi", "queste", "essere", "avere", "fare", "tutto", "tutti", "tutte", "altri", "altre",
        "sempre", "mai", "solo", "this", "that", "these", "those", "with", "from", "have", "must",
        "only", "your", "then", "than", "into", "when", "what", "will", "should", "never",
        "always", "about", "there", "their", "them", "they", "been", "were", "does", "each",
        "more", "most", "some", "such", "very", "just", "also",
    ]
}

fn parole_del_mandato(mandato: &Value) -> Vec<String> {
    let testo = mandato
        .get("corpo")
        .or_else(|| mandato.get("ordine"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_lowercase();
    let vuote = parole_vuote();
    let mut parole: Vec<String> = Vec::new();
    let mut corrente = String::new();
    let consider = |parola: &str, parole: &mut Vec<String>| {
        if parola.chars().count() >= 4
            && !vuote.contains(&parola)
            && !parole.iter().any(|p| p == parola)
        {
            parole.push(parola.to_string());
        }
    };
    for c in testo.chars() {
        if c.is_ascii_alphanumeric() || "àèéìòù_-".contains(c) {
            corrente.push(c);
        } else if !corrente.is_empty() {
            consider(&corrente, &mut parole);
            corrente.clear();
            if parole.len() >= 200 {
                break;
            }
        }
    }
    if !corrente.is_empty() && parole.len() < 200 {
        consider(&corrente, &mut parole);
    }
    parole
}

fn contiene_con_confini(testo: &str, parola: &str, extra_confine: &[char]) -> bool {
    let mut da = 0;
    while let Some(pos) = testo[da..].find(parola) {
        let start = da + pos;
        let end = start + parola.len();
        let conf = |c: char| !c.is_ascii_alphanumeric() && !extra_confine.contains(&c);
        let prima_ok = testo[..start].chars().next_back().map(conf).unwrap_or(true);
        let dopo_ok = testo[end..].chars().next().map(conf).unwrap_or(true);
        if prima_ok && dopo_ok {
            return true;
        }
        da = end;
    }
    false
}

/// Pick at most `massimo` memory lines, prioritizing role, touched files,
/// order words, then recent ones.
pub fn seleziona_memoria(memoria: &str, mandato: &Value, massimo: usize) -> String {
    let righe: Vec<&str> = memoria
        .split('\n')
        .map(str::trim_end)
        .filter(|r| !r.trim().is_empty())
        .collect();
    let limite = massimo;
    if limite == 0 || righe.len() <= limite {
        return righe.join("\n");
    }
    let ruoli: Vec<String> = ["base", "ruolo"]
        .iter()
        .filter_map(|k| mandato.get(*k).and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect();
    let files: Vec<String> = mandato
        .get("file")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|f| {
                    let s = f.strip_prefix("./").unwrap_or(f);
                    s.to_lowercase()
                })
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let basi: Vec<String> = files
        .iter()
        .map(|f| f.rsplit('/').next().unwrap_or(f))
        .filter(|b| b.len() >= 4)
        .map(str::to_string)
        .collect();
    let cartelle: Vec<String> = files
        .iter()
        .map(|f| {
            let parti: Vec<&str> = f.split('/').collect();
            if parti.len() <= 1 {
                String::new()
            } else {
                parti[..parti.len() - 1].join("/")
            }
        })
        .filter(|d| d.len() >= 4)
        .collect();
    let parole = parole_del_mandato(mandato);
    let mut punteggi: Vec<(usize, i64, &str)> = Vec::new();
    for (indice, riga) in righe.iter().enumerate() {
        let basso = riga.to_lowercase();
        let mut punti: i64 = 0;
        for ruolo in &ruoli {
            if contiene_con_confini(&basso, ruolo, &[]) {
                punti += 4;
            }
        }
        for file in &files {
            if basso.contains(file) {
                punti += 6;
            }
        }
        for base in &basi {
            if contiene_con_confini(&basso, base, &['_', '.', '-']) {
                punti += 3;
            }
        }
        for cartella in &cartelle {
            if basso.contains(cartella) {
                punti += 1;
            }
        }
        let mut trovate = 0usize;
        for parola in &parole {
            if basso.contains(parola) {
                punti += 1;
                trovate += 1;
                if trovate >= 4 {
                    break;
                }
            }
        }
        if let Some(letta) = parse_riga_lezione(riga) {
            punti += (letta.conteggio - 1).clamp(0, 3);
        }
        punteggi.push((indice, punti, riga));
    }
    punteggi.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    let mut scelti: Vec<(usize, &str)> = punteggi
        .into_iter()
        .take(limite)
        .map(|(i, _, r)| (i, r))
        .collect();
    scelti.sort_by_key(|(i, _)| *i);
    scelti
        .into_iter()
        .map(|(_, r)| r)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Select order memory from role brain, team brain and project memory with one shared budget.
pub fn seleziona_brain(
    ruolo: &str,
    squadra: &str,
    memoria: &str,
    mandato: &Value,
    massimo: usize,
) -> Value {
    let limite = massimo;
    let mut viste: Vec<String> = Vec::new();
    let prendi = |testo: &str, quanti: usize, viste: &mut Vec<String>| -> String {
        if quanti == 0 || testo.trim().is_empty() {
            return String::new();
        }
        let scelta = seleziona_memoria(testo, mandato, quanti);
        let mut righe = Vec::new();
        for riga in scelta.split('\n') {
            let chiave = riga.trim().to_string();
            if chiave.is_empty() || viste.contains(&chiave) {
                continue;
            }
            viste.push(chiave);
            righe.push(riga.to_string());
            if righe.len() >= quanti {
                break;
            }
        }
        righe.join("\n")
    };
    let conta = |testo: &str| -> usize {
        if testo.trim().is_empty() {
            0
        } else {
            testo.split('\n').filter(|r| !r.trim().is_empty()).count()
        }
    };
    let scelto_ruolo = prendi(ruolo, limite, &mut viste);
    let restanti_ruolo = limite.saturating_sub(conta(&scelto_ruolo));
    let scelta_squadra = prendi(squadra, restanti_ruolo, &mut viste);
    let restanti_squadra = restanti_ruolo.saturating_sub(conta(&scelta_squadra));
    let scelta_memoria = prendi(memoria, restanti_squadra, &mut viste);
    json!({
        "ruolo": scelto_ruolo,
        "squadra": scelta_squadra,
        "memoria": scelta_memoria
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prende_il_primo_errore_vero_e_non_il_rumore_del_runner() {
        let log = "RUN  v3.2.0 /repo\nwarning: node version is old\nFAIL src/a.test.ts > suite > test\nAssertionError: expected 1 to be 2\nTest Files  1 failed";
        assert_eq!(
            estrai_primo_errore(log, "test"),
            "FAIL src/a.test.ts > suite > test"
        );
        assert_eq!(
            estrai_primo_errore("src/a.ts(3,5): error TS2322: tipo sbagliato", "tsc"),
            "src/a.ts(3,5): error TS2322: tipo sbagliato"
        );
    }

    #[test]
    fn riconosce_file_di_prova_e_cosa_da_fare() {
        let errore = "src/a.ts(3,5): error TS2322: Type string is not assignable to number";
        assert_eq!(
            file_di_prova(errore, &["src/a.ts".into(), "src/a.test.ts".into()]),
            "src/a.ts"
        );
        assert_eq!(
            file_di_prova(
                "AssertionError: expected 1 to be 2",
                &["src/a.ts".into(), "src/a.test.ts".into()]
            ),
            "src/a.test.ts"
        );
        assert!(cosa_fare("test", "ciclo infinito").contains("ciclo infinito"));
        assert!(cosa_fare("tsc", errore).contains("tsc"));
    }

    #[test]
    fn scrive_una_riga_con_data_e_prova_e_alla_seconda_aumenta_il_contatore() {
        let repo = tempfile::tempdir().unwrap();
        let errore =
            "src/a.ts(3,5): error TS2322: Type 'string' is not assignable to type 'number'";
        let uno = registra_lezione(
            repo.path(),
            errore,
            "correggi il tipo",
            "src/a.ts",
            1_797_674_400_000,
        )
        .unwrap();
        assert_eq!(uno["nuova"], json!(true));
        assert_eq!(uno["conteggio"], json!(1));
        let due = registra_lezione(
            repo.path(),
            errore,
            "correggi il tipo",
            "src/a.ts",
            1_797_760_800_000,
        )
        .unwrap();
        assert_eq!(due["nuova"], json!(false));
        assert_eq!(due["conteggio"], json!(2));
        let percorso = percorso_memoria(repo.path());
        assert!(percorso.ends_with(".teamswarm/memoria.md"));
        let testo = std::fs::read_to_string(&percorso).unwrap();
        let righe: Vec<&str> = testo.trim().split('\n').collect();
        assert_eq!(righe.len(), 1);
        assert!(righe[0].contains("2026-12-20 [x2]"));
        assert!(righe[0].contains("error TS2322"));
        assert!(righe[0].contains("prova: src/a.ts"));
        assert_eq!(parse_riga_lezione(righe[0]).unwrap().conteggio, 2);
    }

    #[test]
    fn non_tocca_le_lezioni_scritte_a_mano() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(".teamswarm")).unwrap();
        std::fs::write(
            repo.path().join(".teamswarm/memoria.md"),
            "lezione a mano\n",
        )
        .unwrap();
        registra_lezione(
            repo.path(),
            "errore nuovo",
            "correggi",
            "src/a.ts",
            1_797_674_400_000,
        )
        .unwrap();
        let testo = std::fs::read_to_string(repo.path().join(".teamswarm/memoria.md")).unwrap();
        assert!(testo.contains("lezione a mano"));
        assert!(testo.contains("errore nuovo"));
    }

    #[test]
    fn nell_ordine_entrano_al_massimo_40_righe_prima_ruolo_e_file() {
        let mut righe = vec!["lezione vecchia sul ruolo revisione: controlla i test".to_string()];
        for i in 0..50 {
            righe.push(format!("lezione generica {i}"));
        }
        righe.push("lezione su src/importante.ts: non cambiare il contratto".into());
        let scelta = seleziona_memoria(
            &righe.join("\n"),
            &json!({"ruolo": "revisione", "file": ["src/importante.ts"]}),
            RIGHE_MEMORIA_ORDINE,
        );
        let uscite: Vec<&str> = scelta.split('\n').collect();
        assert_eq!(uscite.len(), 40);
        assert!(uscite.contains(&"lezione vecchia sul ruolo revisione: controlla i test"));
        assert!(uscite.contains(&"lezione su src/importante.ts: non cambiare il contratto"));
        assert!(!uscite.contains(&"lezione generica 0"));
        assert_eq!(
            uscite.last().copied(),
            Some("lezione su src/importante.ts: non cambiare il contratto")
        );
    }

    #[test]
    fn estrae_una_riga_per_cosa_imparata_dal_learned() {
        let schermo = "STEP 1: DONE\n\nLEARNED:\n- i test vanno importati dal modulo vero | prova: src/a.test.ts\n- `cargo fmt` va lanciato prima del commit | prova: cargo fmt --check\n- none\nBuild auto · DeepSeek Zen (rotator)";
        assert_eq!(
            estrai_learned(schermo),
            vec![
                "i test vanno importati dal modulo vero | prova: src/a.test.ts",
                "`cargo fmt` va lanciato prima del commit | prova: cargo fmt --check"
            ]
        );
        assert!(estrai_learned("STEP 1: DONE").is_empty());
        assert!(estrai_learned("LEARNED:\n- none").is_empty());
    }

    #[test]
    fn brain_accetta_prova_e_rifiuta_segreti_o_ruoli_storti() {
        let repo = tempfile::tempdir().unwrap();
        let r = registra_lezione_brain(
            repo.path(),
            "- usa il modulo vero",
            "src/a.test.ts",
            Some("revisore"),
            false,
            1_797_674_400_000,
        )
        .unwrap();
        assert_eq!(r["nuova"], json!(true));
        assert!(percorso_brain(repo.path(), Some("revisore")).exists());
        assert!(
            registra_lezione_brain(
                repo.path(),
                "riga",
                "sk-1234567890abcdef",
                None,
                true,
                1_797_674_400_000
            )
            .is_err()
        );
        assert!(
            registra_lezione_brain(
                repo.path(),
                "riga",
                "prova",
                Some("Revisore"),
                false,
                1_797_674_400_000
            )
            .is_err()
        );
    }

    #[test]
    fn learned_brain_sposta_solo_righe_con_prova() {
        let repo = tempfile::tempdir().unwrap();
        let esiti = registra_learned_brain(
            repo.path(),
            "revisore",
            &[
                "usa il modulo vero | prova: src/a.test.ts".into(),
                "riga senza prova".into(),
                "altra | prova: -".into(),
            ],
            1_797_674_400_000,
        );
        assert_eq!(esiti.len(), 1);
        assert!(
            std::fs::read_to_string(percorso_brain(repo.path(), Some("revisore")))
                .unwrap()
                .contains("usa il modulo vero | prova: src/a.test.ts")
        );
    }
}
