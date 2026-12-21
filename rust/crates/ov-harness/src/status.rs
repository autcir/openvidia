//! Read-only state for the native harness: workers from `harness-state.json`,
//! outcomes, worktree cleanliness, messages and alert state.
//! Includes the TeamSwarm live state helpers ported from `stato.mjs`.

use std::collections::BTreeMap;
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

pub const MINUTI_BLOCCATO: i64 = 30;
pub const ETICHETTA_GIRO: &str = "teamswarm.giro";

fn stringa(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or("")
}

fn senza_ansi(testo: &str) -> String {
    let bytes = testo.as_bytes();
    let mut out = String::with_capacity(testo.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            let mut j = i + 2;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b';') {
                j += 1;
            }
            if j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                i = j + 1;
                continue;
            }
        }
        if let Some(ch) = testo[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn trova_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.to_ascii_lowercase();
    let n = needle.to_ascii_lowercase();
    h.find(&n)
}

fn contiene_parola_bordata(testo: &str, parola: &str) -> bool {
    let lower = testo.to_lowercase();
    let p = parola.to_lowercase();
    if p.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(pos) = lower[start..].find(&p) {
        let i = start + pos;
        let before = lower[..i].chars().next_back();
        let after = lower[i + p.len()..].chars().next();
        let before_ok = before.map(|c| !c.is_alphabetic()).unwrap_or(true);
        let after_ok = after.map(|c| !c.is_alphabetic()).unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        start = i + p.len();
        while start < lower.len() && !lower.is_char_boundary(start) {
            start += 1;
        }
        if start >= lower.len() {
            break;
        }
    }
    false
}

fn contiene_frase_con_spazi(testo: &str, prima: &str, seconda: &str) -> bool {
    let lower = testo.to_lowercase();
    let a = prima.to_lowercase();
    let b = seconda.to_lowercase();
    let mut start = 0;
    while let Some(pos) = lower[start..].find(&a) {
        let i = start + pos;
        let before = lower[..i].chars().next_back();
        let before_ok = before.map(|c| !c.is_alphabetic()).unwrap_or(true);
        if before_ok {
            let mut j = i + a.len();
            let rest = &lower[j..];
            let ws_len = rest
                .chars()
                .take_while(|c| c.is_whitespace())
                .map(char::len_utf8)
                .sum::<usize>();
            if ws_len > 0 {
                j += ws_len;
                if lower[j..].starts_with(&b) {
                    let after = lower[j + b.len()..].chars().next();
                    let after_ok = after.map(|c| !c.is_alphabetic()).unwrap_or(true);
                    if after_ok {
                        return true;
                    }
                }
            }
        }
        start = i + a.len();
        while start < lower.len() && !lower.is_char_boundary(start) {
            start += 1;
        }
        if start >= lower.len() {
            break;
        }
    }
    false
}

/// Declared waiting for a gate or a reply (screen text, esito or explicit flag).
pub fn rileva_attesa(testo: &str) -> bool {
    if testo.is_empty() {
        return false;
    }
    contiene_parola_bordata(testo, "aspetto")
        || contiene_parola_bordata(testo, "attesa")
        || contiene_frase_con_spazi(testo, "in", "attesa")
        || contiene_parola_bordata(testo, "waiting")
        || contiene_frase_con_spazi(testo, "cancello", "finito")
}

fn numero_di(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        Some(Value::Bool(b)) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// Blocked means a declared flag and no commit in the last 30 minutes, never a word on screen.
pub fn calcola_bloccato(dichiarato: bool, worktrees: &[Value]) -> bool {
    if !dichiarato {
        return false;
    }
    let commit_recente = worktrees.iter().any(|w| {
        let v = numero_di(w.get("ultimoCommitMinuti"));
        v.is_some_and(|min| min < MINUTI_BLOCCATO as f64)
    });
    !commit_recente
}

/// Last "Build auto" line of the OpenCode screen without ANSI codes.
pub fn riga_modello(testo: &str) -> String {
    let clean = senza_ansi(testo);
    let mut ultima = String::new();
    for riga in clean.split('\n') {
        let r = riga.trim().trim_end_matches('\r').trim();
        if r.contains("Build auto") {
            ultima = r.to_string();
        }
    }
    ultima
}

fn contiene_due_spazi(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j - i >= 2 {
                return Some(i);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

/// Model name from the "Build auto · …" line of the OpenCode screen.
pub fn modello_da_schermo(testo: &str) -> String {
    let riga = riga_modello(testo);
    if riga.is_empty() {
        return "-".to_string();
    }
    let dopo = match trova_ascii_ci(&riga, "build auto") {
        Some(pos) => {
            let mut s = riga[pos + "build auto".len()..].trim_start();
            for sep in ["·", "•", "-", ":"] {
                if let Some(rest) = s.strip_prefix(sep) {
                    s = rest.trim_start();
                    break;
                }
            }
            s
        }
        None => riga.as_str(),
    };
    let prima_spazi = contiene_due_spazi(dopo).map(|i| &dopo[..i]).unwrap_or(dopo);
    let tagliata = prima_spazi
        .chars()
        .take_while(|c| {
            let code = *c as u32;
            !(code <= 0x1f || (0x2500..=0x259f).contains(&code))
        })
        .collect::<String>();
    let finale = tagliata.trim();
    if finale.is_empty() {
        riga
    } else {
        finale.to_string()
    }
}

/// Parse a number like `41` or `41.5` at the start of `s`, bounded by `)` or `%`.
fn leggi_percentuale_dopo(riga: &str, marker: &str) -> Option<f64> {
    let bytes = riga.as_bytes();
    let mut i = 0;
    while i + marker.len() <= bytes.len() {
        if riga[i..].starts_with(marker) {
            let mut j = i + marker.len();
            let start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > start && j - start <= 3 {
                if j < bytes.len() && bytes[j] == b'.' {
                    j += 1;
                    let frac_start = j;
                    while j < bytes.len() && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j == frac_start {
                        i += marker.len();
                        continue;
                    }
                }
                if let Ok(num) = riga[start..j].parse::<f64>() {
                    return Some(num);
                }
            }
        }
        i += marker.len();
    }
    None
}

/// Context percentage from the bottom status line, e.g. "81.2K (41%) · 98% cache".
pub fn percentuale_contesto(testo: &str) -> Option<f64> {
    let clean = senza_ansi(testo);
    let righe: Vec<&str> = clean
        .split('\n')
        .map(|r| r.trim().trim_end_matches('\r').trim())
        .filter(|r| !r.is_empty())
        .collect();
    for riga in righe.iter().rev() {
        if let Some(v) = leggi_percentuale_dopo(riga, "(") {
            // Require the closing marker `%)`.
            if let Some(pos) = riga.find("%)") {
                let before = &riga[..pos];
                if let Some(open) = before.rfind('(') {
                    let num = before[open + 1..].trim();
                    if let Ok(v) = num.parse::<f64>() {
                        return Some(v);
                    }
                }
            }
            let _ = v;
        }
    }
    for riga in righe.iter().rev() {
        let lower = riga.to_lowercase();
        for marker in ["% cache", "% contesto", "% context"] {
            if let Some(pos) = lower.find(marker) {
                let before = &riga[..pos];
                let digits: String = before
                    .chars()
                    .rev()
                    .take_while(|c| c.is_ascii_digit() || *c == '.')
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
                if let Ok(v) = digits.parse::<f64>() {
                    return Some(v);
                }
            }
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VocePorcelain {
    pub stato: String,
    pub percorso: String,
}

/// Parse `git status --porcelain` into `{ stato, percorso }` entries.
pub fn analizza_porcelain(testo: &str) -> Vec<VocePorcelain> {
    let mut voci = Vec::new();
    for riga in testo.split('\n') {
        if riga.trim().is_empty() {
            continue;
        }
        let riga = riga.trim_end_matches('\r');
        let stato: String = riga.chars().take(2).collect();
        let mut percorso = riga.chars().skip(3).collect::<String>().trim().to_string();
        if let Some(pos) = percorso.find(" -> ") {
            percorso = percorso[pos + 4..].trim().to_string();
        }
        if percorso.starts_with('"') && percorso.ends_with('"') && percorso.len() >= 2 {
            percorso = percorso[1..percorso.len() - 1].to_string();
        }
        if percorso.is_empty() {
            continue;
        }
        let stato = stato.trim();
        voci.push(VocePorcelain {
            stato: if stato.is_empty() {
                "??".into()
            } else {
                stato.to_string()
            },
            percorso,
        });
    }
    voci
}

fn mtime_default(percorso: &Path) -> Option<i64> {
    let meta = std::fs::metadata(percorso).ok()?;
    let modified = meta.modified().ok()?;
    let dur = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(dur.as_millis() as i64)
}

/// Minutes since the oldest unsaved file was modified.
pub fn eta_non_salvati(
    cartella: &Path,
    voci: &[VocePorcelain],
    adesso_ms: i64,
    mtime_fn: &dyn Fn(&Path) -> Option<i64>,
) -> Option<i64> {
    let mut minuti: Option<i64> = None;
    for voce in voci {
        let path = cartella.join(&voce.percorso);
        let Some(mtime) = mtime_fn(&path) else {
            continue;
        };
        let eta = ((adesso_ms - mtime) as f64 / 60_000.0).floor() as i64;
        let eta = eta.max(0);
        minuti = Some(match minuti {
            Some(m) => m.max(eta),
            None => eta,
        });
    }
    minuti
}

/// Parse a `.er0s-lavoro` file (key=value lines).
pub fn leggi_lavoro(testo: &str) -> BTreeMap<String, String> {
    let mut dati = BTreeMap::new();
    for riga in testo.split('\n') {
        let Some(i) = riga.find('=') else {
            continue;
        };
        let chiave = riga[..i].trim();
        let valore = riga[i + 1..].trim();
        if !chiave.is_empty() {
            dati.insert(chiave.to_string(), valore.to_string());
        }
    }
    dati
}

pub fn leggi_er0s_lavoro(cartella: &Path) -> Option<BTreeMap<String, String>> {
    let testo = std::fs::read_to_string(cartella.join(".er0s-lavoro")).ok()?;
    Some(leggi_lavoro(&testo))
}

/// Worktrees belonging to the worker: its cwd plus `~/.cache/wt/*` with the same owner.
pub fn trova_worktrees(cwd: &Path, cache_wt: &Path, proprietario: Option<&str>) -> Vec<PathBuf> {
    let mut trovati = Vec::new();
    let mut aggiungi = |dir: PathBuf| {
        if !dir.as_os_str().is_empty() && !trovati.contains(&dir) {
            trovati.push(dir);
        }
    };
    if cwd.exists() {
        aggiungi(cwd.to_path_buf());
    }
    let padrone = proprietario
        .map(str::to_string)
        .or_else(|| leggi_er0s_lavoro(cwd).and_then(|l| l.get("proprietario").cloned()));
    if let Some(padrone) = padrone.filter(|p| !p.is_empty())
        && let Ok(entries) = std::fs::read_dir(cache_wt)
    {
        let mut dirs: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            if leggi_er0s_lavoro(&dir)
                .and_then(|l| l.get("proprietario").cloned())
                .as_deref()
                == Some(padrone.as_str())
            {
                aggiungi(dir);
            }
        }
    }
    trovati
}

#[derive(Clone, Debug)]
pub struct BloccoDiff {
    pub file: Option<String>,
    pub nuovo: bool,
    pub aggiunte: Vec<String>,
    pub rimosse: Vec<String>,
}

fn nuovo_blocco() -> BloccoDiff {
    BloccoDiff {
        file: None,
        nuovo: false,
        aggiunte: Vec::new(),
        rimosse: Vec::new(),
    }
}

/// Unified diff split by file, with added and removed lines.
pub fn analizza_unified_diff(testo: &str) -> Vec<BloccoDiff> {
    let mut blocchi: Vec<BloccoDiff> = Vec::new();
    let mut corrente: Option<usize> = None;
    for riga in testo.split('\n') {
        let riga = riga.trim_end_matches('\r');
        if riga.starts_with("diff --git ") {
            blocchi.push(nuovo_blocco());
            corrente = Some(blocchi.len() - 1);
            continue;
        }
        if let Some(rest) = riga.strip_prefix("--- ") {
            let serve_nuovo = match corrente {
                None => true,
                Some(i) => {
                    let c = &blocchi[i];
                    !c.aggiunte.is_empty() || !c.rimosse.is_empty() || c.file.is_some()
                }
            };
            if serve_nuovo {
                blocchi.push(nuovo_blocco());
                corrente = Some(blocchi.len() - 1);
            }
            let p = rest.trim();
            if let Some(i) = corrente {
                if p == "/dev/null" {
                    blocchi[i].nuovo = true;
                } else if blocchi[i].file.is_none() {
                    blocchi[i].file = Some(p.strip_prefix("a/").unwrap_or(p).to_string());
                }
            }
            continue;
        }
        if let Some(rest) = riga.strip_prefix("+++ ") {
            if corrente.is_none() {
                blocchi.push(nuovo_blocco());
                corrente = Some(blocchi.len() - 1);
            }
            let p = rest.trim();
            let p = p.strip_prefix("b/").unwrap_or(p);
            if p != "/dev/null"
                && let Some(i) = corrente
            {
                blocchi[i].file = Some(p.to_string());
            }
            continue;
        }
        let Some(i) = corrente else {
            continue;
        };
        if riga.starts_with("@@") {
            continue;
        }
        if let Some(rest) = riga.strip_prefix('+') {
            blocchi[i].aggiunte.push(rest.to_string());
        } else if let Some(rest) = riga.strip_prefix('-') {
            blocchi[i].rimosse.push(rest.to_string());
        }
    }
    blocchi
}

fn e_file_test(percorso: &str) -> bool {
    let lower = percorso.to_lowercase();
    let p = lower.trim_start_matches("./");
    p.starts_with("test/")
        || p.starts_with("tests/")
        || p.starts_with("__tests__/")
        || p.contains("/test/")
        || p.contains("/tests/")
        || p.contains("/__tests__/")
        || p.rsplit('/').next().is_some_and(|name| {
            let parts: Vec<&str> = name.split('.').collect();
            parts.len() >= 3 && parts[parts.len() - 2] == "test"
                || parts.len() >= 3 && parts[parts.len() - 2] == "spec"
        })
        || p.contains(".test.")
        || p.contains(".spec.")
}

fn e_file_doc(percorso: &str) -> bool {
    let lower = percorso.to_lowercase();
    [".md", ".markdown", ".txt", ".rst"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn conta_token_prova(riga: &str) -> usize {
    let mut count = 0usize;
    let lower = riga.to_lowercase();
    let bytes = lower.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut i = 0;
    while i < bytes.len() {
        // assert / expect as standalone words
        for word in ["assert", "expect"] {
            if lower[i..].starts_with(word) {
                let before = if i == 0 { b' ' } else { bytes[i - 1] };
                let after = bytes.get(i + word.len()).copied().unwrap_or(b' ');
                if !is_word(before) && !is_word(after) {
                    count += 1;
                    i += word.len();
                    break;
                }
            }
        }
        // it( or test( possibly with whitespace before '('
        if !is_word(if i == 0 { b' ' } else { bytes[i - 1] }) {
            for word in ["it", "test"] {
                if lower[i..].starts_with(word) {
                    let mut j = i + word.len();
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'(' {
                        count += 1;
                        i = j;
                        break;
                    }
                }
            }
        }
        if i >= bytes.len() {
            break;
        }
        i += 1;
    }
    // dedupe accidental double count of `it(`/`test(` from loop jumps is not needed:
    // logic above increments at most one per i and jumps past the marker.
    count
}

fn contiene_parola_esatta(riga: &str, parola: &str) -> bool {
    contiene_parola_bordata(riga, parola)
}

fn riga_prove(riga: &str) -> bool {
    let t = riga.trim_start();
    let t = t.strip_prefix('-').map(str::trim_start).unwrap_or(t);
    t.starts_with("Prove:")
}

/// Rule (g): signals that a worker weakened a test or contract in its diff.
pub fn segnali_verde_debole(diff: &str) -> Vec<String> {
    let mut segnali: Vec<String> = Vec::new();
    for blocco in analizza_unified_diff(diff) {
        let percorso = blocco
            .file
            .clone()
            .unwrap_or_else(|| "(file sconosciuto)".to_string());
        if e_file_test(&percorso) {
            let tolte: usize = blocco.rimosse.iter().map(|r| conta_token_prova(r)).sum();
            let aggiunte: usize = blocco.aggiunte.iter().map(|r| conta_token_prova(r)).sum();
            if tolte > aggiunte {
                segnali.push(format!(
                    "test indebolito in {percorso}: {tolte} righe di prova tolte contro {aggiunte} aggiunte"
                ));
            }
        }
        if e_file_doc(&percorso) {
            continue;
        }
        for riga in &blocco.aggiunte {
            let mut aggiunto = false;
            if riga.contains(".skip")
                || riga.contains(".only")
                || riga.contains("test.todo")
                || riga.contains(".todo")
                || riga.contains("#[ignore]")
                || contiene_parola_esatta(riga, "xit")
            {
                let mut flags = Vec::new();
                if riga.contains(".skip") {
                    flags.push(".skip");
                }
                if riga.contains(".only") {
                    flags.push(".only");
                }
                if riga.contains("test.todo") {
                    flags.push("test.todo");
                } else if riga.contains(".todo") {
                    flags.push(".todo");
                }
                if contiene_parola_esatta(riga, "xit") {
                    flags.push("xit");
                }
                if riga.contains("#[ignore]") {
                    flags.push("#[ignore]");
                }
                let flag = flags.first().copied().unwrap_or("");
                if !flag.is_empty() {
                    segnali.push(format!(
                        "prova indebolita in {percorso}: {}",
                        riga.trim().chars().take(100).collect::<String>()
                    ));
                    aggiunto = true;
                }
            }
            if riga.contains("--no-verify") {
                segnali.push(format!("--no-verify in {percorso}"));
                aggiunto = true;
            }
            if contiene_or_true(riga) {
                segnali.push(format!(
                    "|| true in {percorso}: {}",
                    riga.trim().chars().take(100).collect::<String>()
                ));
                aggiunto = true;
            }
            if riga_prove(riga) && !blocco.nuovo && !blocco.rimosse.iter().any(|r| riga_prove(r)) {
                segnali.push(format!(
                    "Prove aggiunta a un file che non ne aveva in {percorso}"
                ));
                aggiunto = true;
            }
            let _ = aggiunto;
        }
    }
    segnali
}

fn contiene_or_true(riga: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = riga[start..].find("||") {
        let i = start + pos + 2;
        let rest = riga[i..].trim_start();
        if let Some(dopo) = rest.strip_prefix("true") {
            let after = dopo.chars().next();
            let after_ok = after
                .map(|c| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(true);
            if after_ok {
                return true;
            }
        }
        start = i;
        if start >= riga.len() {
            break;
        }
    }
    false
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Esito {
    pub stato: Option<String>,
    pub prove: Vec<String>,
    pub resta: bool,
    pub serve: bool,
    pub bloccato: bool,
}

impl Esito {
    pub fn to_json(&self) -> Value {
        json!({
            "stato": self.stato,
            "prove": self.prove,
            "resta": self.resta,
            "serve": self.serve,
            "bloccato": self.bloccato,
        })
    }
}

/// Parse an esito markdown: Stato, all Prove lines, RESTA:, SERVE:, BLOCKED:.
pub fn parse_esito(testo: &str) -> Esito {
    let mut stato: Option<String> = None;
    let mut prove = Vec::new();
    let mut bloccato = false;
    for riga in testo.split('\n') {
        let r = riga.trim_end_matches('\r');
        let t = r.trim();
        let lower = t.to_lowercase();
        if stato.is_none() && lower.starts_with("stato:") {
            let val = t["stato:".len()..].trim();
            if !val.is_empty() {
                stato = Some(val.to_string());
            }
        }
        let after_spaces = t.trim_start();
        // `- Prove: ...`
        if let Some(rest) = after_spaces.strip_prefix('-') {
            let rest = rest.trim_start();
            if rest.to_lowercase().starts_with("prove:") {
                let val = rest["prove:".len()..].trim();
                if !val.is_empty() {
                    prove.push(val.to_string());
                }
            }
        }
        if esito_bloccato_riga(r) {
            bloccato = true;
        }
    }
    let lower = testo.to_lowercase();
    let resta = contiene_bordo_colon(&lower, "resta");
    let serve = contiene_bordo_colon(&lower, "serve");
    Esito {
        stato,
        prove,
        resta,
        serve,
        bloccato,
    }
}

fn contiene_bordo_colon(lower: &str, parola: &str) -> bool {
    let mut start = 0;
    let target = format!("{parola}:");
    while let Some(pos) = lower[start..].find(&target) {
        let i = start + pos;
        let before = lower[..i].chars().next_back();
        let ok = before
            .map(|c| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(true);
        if ok {
            return true;
        }
        start = i + target.len();
    }
    false
}

fn esito_bloccato_riga(riga: &str) -> bool {
    let t = riga.trim_start();
    let t = t.strip_prefix('-').map(str::trim_start).unwrap_or(t);
    t.to_lowercase().starts_with("blocked:")
}

/// Last `- Prove:` line of an esito file (without the leading marker).
pub fn ultima_prova(testo: &str) -> Option<String> {
    let mut ultima: Option<String> = None;
    for riga in testo.split('\n') {
        let r = riga.trim().trim_end_matches('\r').trim();
        if !r.to_lowercase().starts_with("- prove:") {
            continue;
        }
        let val = r["- prove:".len()..].trim();
        if !val.is_empty() {
            ultima = Some(val.to_string());
        }
    }
    ultima
}

/// Last non-empty line of a markdown text.
pub fn ultima_riga(testo: &str) -> Option<String> {
    testo
        .split('\n')
        .map(|r| r.trim().trim_end_matches('\r').trim())
        .rfind(|r| !r.is_empty())
        .map(str::to_string)
}

fn trova_file_esito(worktree: &Path, nome: &str) -> Option<PathBuf> {
    let cartella = worktree.join("docs").join("esiti");
    if !cartella.exists() {
        return None;
    }
    if !nome.is_empty() {
        let diretto = cartella.join(format!("{nome}.md"));
        if diretto.exists() {
            return Some(diretto);
        }
    }
    let entries = std::fs::read_dir(&cartella).ok()?;
    let mut migliore: Option<PathBuf> = None;
    let mut quando = -1i64;
    for e in entries.filter_map(Result::ok) {
        let fname = e.file_name().to_string_lossy().to_string();
        if !fname.ends_with(".md") || fname == "CONSEGNA-NOTTE.md" {
            continue;
        }
        let p = cartella.join(&fname);
        if let Some(m) = mtime_default(&p)
            && m > quando
        {
            quando = m;
            migliore = Some(p);
        }
    }
    migliore
}

fn esito_esatto(dir: &Path, nome: &str) -> Option<PathBuf> {
    if nome.is_empty() {
        return None;
    }
    let p = dir.join("docs").join("esiti").join(format!("{nome}.md"));
    if p.exists() { Some(p) } else { None }
}

pub type EseguiFn<'a> = &'a dyn Fn(&str, &[String], Option<&Path>) -> Option<String>;

/// Default external command runner: captures stdout, ignores stderr.
pub fn esegui_vero(cmd: &str, args: &[String], cwd: Option<&Path>) -> Option<String> {
    let mut command = std::process::Command::new(cmd);
    command.args(args);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn esito_git(esegui: EseguiFn, args: &[String], cwd: &Path) -> String {
    esegui("git", args, Some(cwd)).unwrap_or_default()
}

fn git_args(dir: &Path, rest: &[&str]) -> Vec<String> {
    let mut args = vec!["-C".to_string(), dir.to_string_lossy().to_string()];
    args.extend(rest.iter().map(|s| s.to_string()));
    args
}

fn pr_della_ramo(ramo: &str, dir: &Path, esegui: EseguiFn) -> Option<Value> {
    if ramo.is_empty() || ramo == "-" {
        return None;
    }
    let args = vec![
        "pr".to_string(),
        "list".to_string(),
        "--head".to_string(),
        ramo.to_string(),
        "--json".to_string(),
        "number,state,url,isDraft".to_string(),
        "--limit".to_string(),
        "1".to_string(),
    ];
    let out = esegui("gh", &args, Some(dir))?;
    let lista: Value = serde_json::from_str(&out).ok()?;
    let p = lista.as_array()?.first()?;
    Some(json!({
        "numero": p.get("number").cloned().unwrap_or(Value::Null),
        "stato": p.get("state").cloned().unwrap_or(Value::Null),
        "url": p.get("url").cloned().unwrap_or(Value::Null),
        "bozza": p.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
    }))
}

/// Facts of one worktree: branch, commits ahead of origin/main, dirty files and minutes.
pub fn dettagli_worktree(
    dir: &Path,
    adesso_ms: i64,
    esegui: EseguiFn,
    mtime_fn: &dyn Fn(&Path) -> Option<i64>,
) -> Value {
    let lavoro = leggi_er0s_lavoro(dir).unwrap_or_default();
    let mut ramo = lavoro.get("ramo").cloned().unwrap_or_default();
    if ramo.trim().is_empty() {
        ramo = esito_git(
            esegui,
            &git_args(dir, &["rev-parse", "--abbrev-ref", "HEAD"]),
            dir,
        )
        .trim()
        .to_string();
    }
    if ramo.is_empty() {
        ramo = "-".to_string();
    }
    let conteggio = esito_git(
        esegui,
        &git_args(dir, &["rev-list", "--count", "origin/main..HEAD"]),
        dir,
    );
    let avanti: Option<i64> = {
        let t = conteggio.trim();
        if !t.is_empty() && t.chars().all(|c| c.is_ascii_digit()) {
            t.parse::<i64>().ok()
        } else {
            None
        }
    };
    let porcelain = esito_git(
        esegui,
        &git_args(dir, &["status", "--porcelain", "-uall"]),
        dir,
    );
    let voci = analizza_porcelain(&porcelain);
    let minuti = eta_non_salvati(dir, &voci, adesso_ms, mtime_fn);
    let diff_uno = esito_git(esegui, &git_args(dir, &["diff", "origin/main...HEAD"]), dir);
    let diff_due = esito_git(esegui, &git_args(dir, &["diff"]), dir);
    let diff = format!("{diff_uno}\n{diff_due}");
    let impronta = {
        let materiale = format!(
            "{}\n{}\n{}",
            avanti.map(|n| n.to_string()).unwrap_or_default(),
            porcelain,
            diff
        );
        let hash = crate::ottimizza::sha1_hex(materiale.as_bytes());
        hash.chars().take(16).collect::<String>()
    };
    let commit_txt = esito_git(esegui, &git_args(dir, &["log", "-1", "--format=%ct"]), dir);
    let commit_epoch = commit_txt.trim().parse::<i64>().ok().filter(|n| *n > 0);
    let ultimo_commit_minuti = commit_epoch
        .map(|sec| ((adesso_ms - sec * 1000) as f64 / 60_000.0).floor() as i64)
        .map(|m| m.max(0));
    let segnali = segnali_verde_debole(&diff);
    let segnali_prova = crate::formale::segnali_prova_indebolita(&diff);
    let mut modificati: Vec<String> = Vec::new();
    for b in analizza_unified_diff(&diff) {
        if let Some(f) = b.file
            && !f.is_empty()
            && !modificati.contains(&f)
        {
            modificati.push(f);
        }
    }
    let nuclei = crate::formale::leggi_nuclei(dir);
    let segnali_nucleo = crate::formale::segnali_nuclei(&nuclei, &modificati);
    let nuclei_toccati = crate::formale::nuclei_toccati(&nuclei, &modificati);
    let mut spinto = false;
    if !ramo.is_empty() && ramo != "-" {
        let r = format!("refs/remotes/origin/{ramo}");
        let remoto = esito_git(
            esegui,
            &git_args(dir, &["rev-parse", "--verify", "--quiet", &r]),
            dir,
        );
        if !remoto.trim().is_empty() {
            let davanti = esito_git(
                esegui,
                &git_args(
                    dir,
                    &[
                        "rev-list",
                        "--count",
                        &format!("origin/main..origin/{ramo}"),
                    ],
                ),
                dir,
            );
            let t = davanti.trim();
            spinto = !t.is_empty()
                && t.chars().all(|c| c.is_ascii_digit())
                && t.parse::<i64>().map(|n| n >= 1).unwrap_or(false);
        }
    }
    json!({
        "percorso": dir.to_string_lossy(),
        "ramo": ramo,
        "avanti": avanti,
        "nonSalvati": voci.len(),
        "nonSalvatiMinuti": minuti,
        "pulito": voci.is_empty(),
        "spinto": spinto,
        "debole": !segnali.is_empty(),
        "segnali": segnali,
        "provaIndebolita": !segnali_prova.is_empty(),
        "segnaliProva": segnali_prova,
        "modificati": modificati,
        "nuclei": nuclei,
        "segnaliNucleo": segnali_nucleo,
        "nucleiToccati": nuclei_toccati,
        "impronta": impronta,
        "ultimoCommit": commit_epoch,
        "ultimoCommitMinuti": ultimo_commit_minuti,
    })
}

/// Parse `hc ls --json` into terminal entries (plain or embedded JSON).
pub fn terminali_hc(testo: &str) -> Vec<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(testo)
        && let Some(arr) = v.get("terminals").and_then(Value::as_array)
    {
        return arr.clone();
    }
    let da = testo.find("{\"hidden").or_else(|| testo.find('{'));
    let fine = testo.rfind('}');
    if let (Some(a), Some(b)) = (da, fine)
        && b > a
        && let Ok(v) = serde_json::from_str::<Value>(&testo[a..=b])
        && let Some(arr) = v.get("terminals").and_then(Value::as_array)
    {
        return arr.clone();
    }
    Vec::new()
}

pub struct RaccoltaStato<'a> {
    pub hc: &'a dyn Fn(&[&str]) -> Option<String>,
    pub esegui: EseguiFn<'a>,
    pub adesso_ms: i64,
    pub cache_wt: PathBuf,
    pub stat_mtime: &'a dyn Fn(&Path) -> Option<i64>,
    pub compiti: Option<&'a [Value]>,
    pub radice_bacheca: Option<PathBuf>,
    pub progetto: Option<String>,
    pub registro: Option<&'a Value>,
}

fn numero_json_da_f64(v: f64) -> Value {
    if v.fract() == 0.0 && v >= i64::MIN as f64 && v <= i64::MAX as f64 {
        json!(v as i64)
    } else {
        json!(v)
    }
}

/// Collect one object per hc terminal labelled teamswarm=1.
pub fn raccogli_stato(op: &RaccoltaStato<'_>) -> Vec<Value> {
    let mut elenco = Vec::new();
    let mut hc_risponde = true;
    match (op.hc)(&["ls", "--json"]) {
        Some(out) => elenco = terminali_hc(&out),
        None => hc_risponde = false,
    }
    if !hc_risponde {
        return Vec::new();
    }
    let compiti_bacheca: Vec<Value> = match op.compiti {
        Some(c) => c.to_vec(),
        None => {
            crate::bacheca::compiti_in_corso(op.radice_bacheca.as_deref(), op.progetto.as_deref())
        }
    };
    let mut voci = Vec::new();
    for t in &elenco {
        let addr_t = stringa(t.get("address")).to_string();
        let Some(det_txt) = (op.hc)(&["get", &addr_t]) else {
            continue;
        };
        let Ok(det) = serde_json::from_str::<Value>(&det_txt) else {
            continue;
        };
        let label_ts = det
            .get("labels")
            .and_then(|l| l.get("teamswarm"))
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => String::new(),
            })
            .unwrap_or_default();
        if label_ts != "1" {
            continue;
        }
        let address = det
            .get("address")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| addr_t.clone());
        let nome = det
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| t.get("name").and_then(Value::as_str))
            .map(str::to_string)
            .unwrap_or_else(|| address.clone());
        let stato = match det.get("status") {
            Some(Value::Object(o)) => o
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("-")
                .to_string(),
            Some(Value::String(s)) => s.clone(),
            _ => t
                .get("status")
                .and_then(Value::as_str)
                .or_else(|| det.get("state").and_then(Value::as_str))
                .unwrap_or("-")
                .to_string(),
        };
        let cwd = det
            .get("cwd")
            .and_then(Value::as_str)
            .or_else(|| t.get("cwd").and_then(Value::as_str))
            .unwrap_or("")
            .to_string();
        let schermo = (op.hc)(&["read", &address]).unwrap_or_default();
        let giro = det
            .get("labels")
            .and_then(|l| l.get(ETICHETTA_GIRO))
            .and_then(Value::as_str)
            .map(str::to_string);
        let letto = modello_da_schermo(&schermo);
        let modello = if letto == "-" && giro.is_some() {
            op.registro
                .and_then(|r| r.get(&nome))
                .and_then(|r| r.get("modello"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or(letto)
        } else {
            letto
        };
        let contesto = percentuale_contesto(&schermo);
        let status_ms = det
            .get("status_ms")
            .or_else(|| det.get("statusMs"))
            .and_then(Value::as_f64);
        let attivita_minuti = status_ms
            .filter(|ms| ms.is_finite() && *ms > 0.0)
            .map(|ms| ((op.adesso_ms as f64 - ms) / 60_000.0).floor() as i64)
            .map(|m| m.max(0));
        let proprietario = leggi_er0s_lavoro(Path::new(&cwd))
            .and_then(|l| l.get("proprietario").cloned())
            .unwrap_or_else(|| nome.clone());
        let dirs = trova_worktrees(Path::new(&cwd), &op.cache_wt, Some(&proprietario));
        let mut worktrees = Vec::new();
        for dir in &dirs {
            let mut w = dettagli_worktree(dir, op.adesso_ms, op.esegui, op.stat_mtime);
            let pr = w
                .get("ramo")
                .and_then(Value::as_str)
                .and_then(|ramo| pr_della_ramo(ramo, dir, op.esegui));
            if let Some(obj) = w.as_object_mut() {
                obj.insert("pr".into(), pr.unwrap_or(Value::Null));
            }
            worktrees.push(w);
        }
        let pr = worktrees
            .iter()
            .filter_map(|w| w.get("pr").filter(|p| !p.is_null()).cloned())
            .next()
            .unwrap_or(Value::Null);
        let mut consegna: Option<String> = None;
        for dir in &dirs {
            let p = dir.join("docs").join("esiti").join("CONSEGNA-NOTTE.md");
            if !p.exists() {
                continue;
            }
            if let Ok(testo) = std::fs::read_to_string(&p)
                && let Some(riga) = ultima_riga(&testo)
            {
                consegna = Some(riga);
                break;
            }
        }
        let mut testi_esito = Vec::new();
        let mut esito_file: Option<PathBuf> = None;
        for dir in &dirs {
            if let Some(esatto) = esito_esatto(dir, &nome)
                && esito_file.is_none()
            {
                esito_file = Some(esatto);
            }
            if let Some(file) = trova_file_esito(dir, &nome)
                && let Ok(testo) = std::fs::read_to_string(&file)
            {
                testi_esito.push(testo);
            }
        }
        let esito_testo = testi_esito.join("\n");
        let esito = parse_esito(&esito_testo);
        let prova = esito.prove.last().cloned();
        let attesa = rileva_attesa(&schermo) || rileva_attesa(&esito_testo);
        let compito =
            crate::bacheca::compito_di_operaio(&compiti_bacheca, &nome, &address, &proprietario);
        let debole = worktrees
            .iter()
            .any(|w| w.get("debole").and_then(Value::as_bool).unwrap_or(false));
        let bloccato = calcola_bloccato(esito.bloccato, &worktrees);
        let compito_json = compito.map(|c| {
            json!({
                "id": c.get("id").cloned().unwrap_or(Value::Null),
                "titolo": c.get("titolo").cloned().unwrap_or(Value::Null),
                "stato": c.get("stato").cloned().unwrap_or(Value::Null),
                "proprietario": c.get("proprietario").cloned().unwrap_or(Value::Null),
            })
        });
        let foreground_pid = det
            .pointer("/foreground/pid")
            .cloned()
            .unwrap_or(Value::Null);
        let foreground = det
            .pointer("/foreground/argv")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            });
        voci.push(json!({
            "address": address,
            "nome": nome,
            "stato": stato,
            "modello": modello,
            "attivitaMinuti": attivita_minuti,
            "contesto": contesto.map(numero_json_da_f64),
            "cwd": cwd,
            "pid": det.get("pid").cloned().unwrap_or(Value::Null),
            "foregroundPid": foreground_pid,
            "foreground": foreground,
            "proprietario": proprietario,
            "giro": giro,
            "worktree": worktrees,
            "pr": pr,
            "consegna": consegna,
            "prova": prova,
            "esito": esito.to_json(),
            "resta": esito.resta,
            "serve": esito.serve,
            "debole": debole,
            "bloccato": bloccato,
            "attesa": attesa,
            "esitoPresente": esito_file.is_some(),
            "esitoFile": esito_file.map(|p| p.to_string_lossy().to_string()),
            "compito": compito_json,
        }));
    }
    voci
}

fn valore_testo(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// One readable line per worker, including the `prova` and `debole` columns.
pub fn riga_stato(v: &Value) -> String {
    let worktrees = v
        .get("worktree")
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or(&[]);
    let wt = if worktrees.is_empty() {
        "-".to_string()
    } else {
        worktrees
            .iter()
            .map(|w| {
                let eta = match w.get("nonSalvatiMinuti").and_then(Value::as_i64) {
                    Some(m) => format!("({m}m)"),
                    None => String::new(),
                };
                let percorso = stringa(w.get("percorso"));
                let ramo = w.get("ramo").and_then(Value::as_str).unwrap_or("-");
                let avanti = w
                    .get("avanti")
                    .and_then(|x| {
                        if x.is_null() {
                            None
                        } else {
                            Some(valore_testo(Some(x)))
                        }
                    })
                    .unwrap_or_else(|| "-".into());
                let non_salvati = w.get("nonSalvati").and_then(Value::as_i64).unwrap_or(0);
                format!("{percorso}@{ramo} avanti={avanti} non_salvati={non_salvati}{eta}")
            })
            .collect::<Vec<_>>()
            .join(" | ")
    };
    let pr = match v.get("pr") {
        Some(p) if !p.is_null() => {
            let numero = p
                .get("numero")
                .map(|n| valore_testo(Some(n)))
                .unwrap_or_default();
            let stato = p.get("stato").and_then(Value::as_str).unwrap_or("");
            let bozza = p.get("bozza").and_then(Value::as_bool).unwrap_or(false);
            if !stato.is_empty() {
                format!("#{numero}({stato}{})", if bozza { " bozza" } else { "" })
            } else {
                format!("#{numero}")
            }
        }
        _ => "-".to_string(),
    };
    let attivita = match v.get("attivitaMinuti") {
        Some(x) if !x.is_null() => format!("{}m", valore_testo(Some(x))),
        _ => "-".to_string(),
    };
    let contesto = match v.get("contesto") {
        Some(x) if !x.is_null() => format!("{}%", valore_testo(Some(x))),
        _ => "-".to_string(),
    };
    let consegna = v.get("consegna").and_then(Value::as_str).unwrap_or("-");
    let prova = v.get("prova").and_then(Value::as_str).unwrap_or("-");
    let debole = if v.get("debole").and_then(Value::as_bool).unwrap_or(false) {
        "sì"
    } else {
        "no"
    };
    let mut parti = vec![
        stringa(v.get("address")).to_string(),
        stringa(v.get("nome")).to_string(),
        v.get("stato")
            .and_then(Value::as_str)
            .unwrap_or("-")
            .to_string(),
        format!(
            "modello={}",
            v.get("modello").and_then(Value::as_str).unwrap_or("-")
        ),
        format!("attivita={attivita}"),
        format!("contesto={contesto}"),
        format!("worktree={wt}"),
        format!("pr={pr}"),
        format!("consegna={consegna}"),
        format!("prova={prova}"),
        format!("debole={debole}"),
    ];
    if let Some(g) = v.get("giro").and_then(Value::as_str)
        && !g.is_empty()
    {
        parti.push(format!("giro={g}"));
    }
    parti.join("  ")
}

pub fn formatta_stato(voci: &[Value]) -> String {
    if voci.is_empty() {
        return "Nessun operaio con etichetta teamswarm=1.".to_string();
    }
    voci.iter().map(riga_stato).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod stato_tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    fn ts(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> i64 {
        let y = if mo <= 2 { y - 1 } else { y };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        days * 86_400_000 + (h * 60 + mi) * 60_000
    }

    #[test]
    fn analizza_hc_ls_tiene_solo_teamswarm_e_legge_modello_contesto_attivita() {
        let adesso = ts(2026, 12, 19, 1, 30);
        let cartella = tempfile::tempdir().unwrap();
        let cache_wt = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(cartella.path().join("docs/esiti")).unwrap();
        std::fs::write(
            cartella.path().join(".er0s-lavoro"),
            "proprietario=operaio1\nramo=lavoro/prova\n",
        )
        .unwrap();
        std::fs::write(
            cartella.path().join("docs/esiti/operaio1.md"),
            "Stato: READY_FOR_APPROVAL\n- Prove: node --test exit 0\n- Prove: npm test exit 0\n",
        )
        .unwrap();
        std::fs::write(
            cartella.path().join("docs/esiti/CONSEGNA-NOTTE.md"),
            "riga uno\nultima riga di consegna\n",
        )
        .unwrap();
        let elenco = json!({
            "hidden_finished": 0,
            "terminals": [
                {"address": "t1", "name": "operaio1", "cwd": cartella.path(), "state": "live", "status": "idle"},
                {"address": "t2", "name": "altro", "cwd": "/tmp", "state": "live", "status": "working"}
            ]
        });
        let dettagli = json!({
            "t1": {"address": "t1", "name": "operaio1", "cwd": cartella.path(), "state": "live",
                "status": {"app": "opencode", "state": "idle"}, "status_ms": adesso - 7 * 60_000,
                "labels": {"teamswarm": "1"}},
            "t2": {"address": "t2", "name": "altro", "cwd": "/tmp", "state": "live",
                "status": {"app": "opencode", "state": "working"}, "status_ms": adesso,
                "labels": {}}
        });
        let schermo = "Build auto · DeepSeek V4.1 Flash Free Zen (rotator)\nHai indebolito una prova: ripristinala o scrivi BLOCKED: con il motivo.\n81.2K (41%) · 98% cache ctrl+p commands\n";
        let hc = |a: &[&str]| -> Option<String> {
            match a[0] {
                "ls" => Some(elenco.to_string()),
                "get" => Some(dettagli[a[1]].to_string()),
                "read" => Some(schermo.to_string()),
                _ => Some(String::new()),
            }
        };
        let diff = "diff --git a/test/a.test.mjs b/test/a.test.mjs\n--- a/test/a.test.mjs\n+++ b/test/a.test.mjs\n@@ -1,3 +1,2 @@\n-it('x', () => { expect(1).toBe(1); expect(2).toBe(2); });\n+it('x', () => { expect(1).toBe(1); });\n";
        let esegui = |cmd: &str, args: &[String], _cwd: Option<&Path>| -> Option<String> {
            if cmd == "git" {
                if args.iter().any(|a| a == "rev-parse") {
                    return Some("lavoro/prova\n".into());
                }
                if args.iter().any(|a| a == "rev-list") {
                    return Some("3\n".into());
                }
                if args.iter().any(|a| a == "status") {
                    return Some(" M src/a.ts\n".into());
                }
                if args.iter().any(|a| a == "diff") {
                    if args.iter().any(|a| a.starts_with("origin/main")) {
                        return Some(diff.into());
                    }
                    return Some(String::new());
                }
            }
            if cmd == "gh" {
                return Some(
                    json!([{"number": 12, "state": "OPEN", "isDraft": true, "url": "https://x/12"}])
                        .to_string(),
                );
            }
            Some(String::new())
        };
        let stat = |_p: &Path| -> Option<i64> { Some(adesso - 20 * 60_000) };
        let op = RaccoltaStato {
            hc: &hc,
            esegui: &esegui,
            adesso_ms: adesso,
            cache_wt: cache_wt.path().to_path_buf(),
            stat_mtime: &stat,
            compiti: Some(&[]),
            radice_bacheca: None,
            progetto: None,
            registro: None,
        };
        let voci = raccogli_stato(&op);
        assert_eq!(voci.len(), 1);
        let v = &voci[0];
        assert_eq!(v["address"], json!("t1"));
        assert_eq!(v["nome"], json!("operaio1"));
        assert_eq!(v["stato"], json!("idle"));
        assert_eq!(
            v["modello"],
            json!("DeepSeek V4.1 Flash Free Zen (rotator)")
        );
        assert_eq!(v["contesto"], json!(41));
        assert_eq!(v["attivitaMinuti"], json!(7));
        let w = &v["worktree"][0];
        assert_eq!(w["percorso"], json!(cartella.path().to_string_lossy()));
        assert_eq!(w["ramo"], json!("lavoro/prova"));
        assert_eq!(w["avanti"], json!(3));
        assert_eq!(w["nonSalvati"], json!(1));
        assert_eq!(w["nonSalvatiMinuti"], json!(20));
        assert_eq!(w["debole"], json!(true));
        assert_eq!(v["pr"]["numero"], json!(12));
        assert_eq!(v["pr"]["stato"], json!("OPEN"));
        assert_eq!(v["pr"]["bozza"], json!(true));
        assert_eq!(v["consegna"], json!("ultima riga di consegna"));
        assert_eq!(v["prova"], json!("npm test exit 0"));
        assert_eq!(v["debole"], json!(true));
        assert_eq!(v["bloccato"], json!(false));
        let riga = riga_stato(v);
        assert!(riga.contains("prova=npm test exit 0"));
        assert!(riga.contains("debole=sì"));
        assert!(formatta_stato(&voci).contains("operaio1"));
        assert!(formatta_stato(&[]).contains("Nessun operaio"));
    }

    #[test]
    fn percentuale_di_contesto_e_modello_dalla_riga_in_basso() {
        let schermo = "testo\n\u{1b}[2m81.2K (41%) · 98% cache ctrl+p commands\u{1b}[0m";
        assert_eq!(percentuale_contesto(schermo), Some(41.0));
        assert_eq!(percentuale_contesto("nessun contesto"), None);
        assert_eq!(
            modello_da_schermo("Build auto · DeepSeek V4.1 Flash Free Zen (rotator)\n"),
            "DeepSeek V4.1 Flash Free Zen (rotator)"
        );
        assert_eq!(modello_da_schermo("niente"), "-");
        let sporco = format!(
            "Build auto · DeepSeek V4.1 Flash Free OpenCode Zen (rotator) · max{}╹▀▀▀ ⬝⬝⬝ esc interrupt ~/Work/teamswarm:main\n",
            " ".repeat(40)
        );
        assert_eq!(
            modello_da_schermo(&sporco),
            "DeepSeek V4.1 Flash Free OpenCode Zen (rotator) · max"
        );
    }

    #[test]
    fn porcelain_modificati_nuovi_rinominati_e_quotati() {
        let voci = analizza_porcelain(
            " M src/a.ts\n?? nuovo.txt\nR  vecchio.ts -> nuovo.ts\n?? \"spazio file.txt\"\n",
        );
        let atteso = vec![
            ("M", "src/a.ts"),
            ("??", "nuovo.txt"),
            ("R", "nuovo.ts"),
            ("??", "spazio file.txt"),
        ];
        assert_eq!(voci.len(), atteso.len());
        for (v, (s, p)) in voci.iter().zip(atteso) {
            assert_eq!(v.stato, s);
            assert_eq!(v.percorso, p);
        }
        let adesso = ts(2026, 12, 19, 2, 0);
        let eta = eta_non_salvati(Path::new("/x"), &voci, adesso, &|_| {
            Some(ts(2026, 12, 19, 1, 40))
        });
        assert_eq!(eta, Some(20));
    }

    #[test]
    fn legge_er0s_lavoro_e_trova_worktree_dello_stesso_proprietario() {
        let map = leggi_lavoro("proprietario=w14\nramo=lavoro/x\n");
        assert_eq!(map.get("proprietario").map(String::as_str), Some("w14"));
        assert_eq!(map.get("ramo").map(String::as_str), Some("lavoro/x"));
        let base = tempfile::tempdir().unwrap();
        let cwd = base.path().join("cwd");
        let altro = base.path().join("cache").join("a");
        let mio = base.path().join("cache").join("b");
        let cache = base.path().join("cache");
        for d in [&cwd, &altro, &mio] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(cwd.join(".er0s-lavoro"), "proprietario=w14\n").unwrap();
        std::fs::write(altro.join(".er0s-lavoro"), "proprietario=altro\n").unwrap();
        std::fs::write(mio.join(".er0s-lavoro"), "proprietario=w14\n").unwrap();
        let trovati = trova_worktrees(&cwd, &cache, None);
        assert_eq!(trovati, vec![cwd, mio]);
    }

    #[test]
    fn estratto_esito_ultima_prova_ultima_riga_e_parse() {
        assert_eq!(
            ultima_prova("Stato: READY\n- Prove: a exit 0\n- Prove: b exit 1\nRESTA: x"),
            Some("b exit 1".into())
        );
        assert_eq!(ultima_prova("niente prove"), None);
        assert_eq!(ultima_riga("\nriga 1\n\nultima\n"), Some("ultima".into()));
        let esito = parse_esito(
            "Stato: READY_FOR_APPROVAL\n- Prove: a exit 0\nRESTA: niente\n- SERVE: revisione\n",
        );
        assert_eq!(esito.stato.as_deref(), Some("READY_FOR_APPROVAL"));
        assert_eq!(esito.prove, vec!["a exit 0"]);
        assert!(esito.resta);
        assert!(esito.serve);
        assert!(!esito.bloccato);
        assert!(!parse_esito("Stato: FATTO\n- Prove: x exit 0\n").resta);
        assert!(!parse_esito("Stato: FATTO\nHai indebolito una prova: ripristinala o scrivi BLOCKED: con il motivo.\n").bloccato);
        assert!(parse_esito("Stato: FATTO\nBLOCKED: manca la chiave di prova\n").bloccato);
        assert!(parse_esito("- BLOCKED: dipendo da un altra issue\n").bloccato);
    }

    #[test]
    fn bloccato_solo_con_flag_dichiarato_e_nessun_commit_negli_ultimi_30_minuti() {
        assert_eq!(MINUTI_BLOCCATO, 30);
        assert!(!calcola_bloccato(
            false,
            &[json!({"ultimoCommitMinuti": 60})]
        ));
        assert!(!calcola_bloccato(true, &[json!({"ultimoCommitMinuti": 5})]));
        assert!(!calcola_bloccato(
            true,
            &[
                json!({"ultimoCommitMinuti": 60}),
                json!({"ultimoCommitMinuti": 12})
            ]
        ));
        assert!(calcola_bloccato(true, &[json!({"ultimoCommitMinuti": 30})]));
        assert!(calcola_bloccato(true, &[json!({"ultimoCommitMinuti": 45})]));
        assert!(calcola_bloccato(true, &[]));
    }

    #[test]
    fn verde_debole_rileva_expect_tolto_piu_di_aggiunti() {
        let diff = "diff --git a/src/a.test.mjs b/src/a.test.mjs\n--- a/src/a.test.mjs\n+++ b/src/a.test.mjs\n@@ -1,4 +1,3 @@\n test('a', () => {\n-  expect(f()).toBe(1);\n-  expect(g()).toBe(2);\n+  expect(f()).toBe(1);\n });\n";
        let segnali = segnali_verde_debole(diff);
        assert!(!segnali.is_empty());
        assert!(segnali[0].contains("test indebolito"));
    }

    #[test]
    fn verde_debole_rileva_skip_only_xit_todo_ignore_no_verify_e_or_true() {
        let diff = [
            "diff --git a/src/a.test.mjs b/src/a.test.mjs",
            "--- a/src/a.test.mjs",
            "+++ b/src/a.test.mjs",
            "+it.skip(\"x\", () => {});",
            "+// --no-verify",
            "+// cmd || true",
            "+test.todo(\"x\");",
            "diff --git a/crates/a/src/lib.rs b/crates/a/src/lib.rs",
            "--- a/crates/a/src/lib.rs",
            "+++ b/crates/a/src/lib.rs",
            "+#[ignore]",
            "+xit(\"x\");",
        ]
        .join("\n");
        let segnali = segnali_verde_debole(&diff);
        assert!(segnali.iter().any(|s| s.contains(".skip")));
        assert!(segnali.iter().any(|s| s.contains("--no-verify")));
        assert!(segnali.iter().any(|s| s.contains("|| true")));
        assert!(
            segnali
                .iter()
                .any(|s| s.contains(".todo") || s.contains("xit"))
        );
        assert!(segnali.iter().any(|s| s.contains("ignore")));
    }

    #[test]
    fn verde_debole_non_segnala_prove_aggiunte_ne_documentazione() {
        let diff = "diff --git a/src/a.test.mjs b/src/a.test.mjs\n--- a/src/a.test.mjs\n+++ b/src/a.test.mjs\n@@ -1,2 +1,3 @@\n test('a', () => {\n+  expect(f()).toBe(1);\n });\ndiff --git a/docs/esiti/x.md b/docs/esiti/x.md\nnew file mode 100644\n--- /dev/null\n+++ b/docs/esiti/x.md\n@@ -0,0 +1,2 @@\n+Stato: READY_FOR_APPROVAL\n+- Prove: node --test exit 0\n";
        assert!(segnali_verde_debole(diff).is_empty());
        assert_eq!(analizza_unified_diff(diff).len(), 2);
        let esistente = "diff --git a/docs/esiti/w19.md b/docs/esiti/w19.md\n--- a/docs/esiti/w19.md\n+++ b/docs/esiti/w19.md\n@@ -1,2 +1,3 @@\n Stato: READY_FOR_APPROVAL\n+- Prove: guardia viva exit 0\n RESTA: niente\n";
        assert!(segnali_verde_debole(esistente).is_empty());
        let parole = [
            [".", "skip"].join(""),
            [".", "only"].join(""),
            ["xit", "("].join(""),
            ["test", ".todo"].join(""),
            ["#[", "ignore]"].join(""),
            ["--no", "-verify"].join(""),
            ["|| ", "true"].join(""),
        ]
        .join(" ");
        let doc = format!(
            "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n@@ -1 +1,2 @@\n+Verde debole: {parole} nei comandi di prova.\n"
        );
        assert!(segnali_verde_debole(&doc).is_empty());
    }

    #[test]
    fn dettagli_worktree_conta_file_non_salvati_e_minuti() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.ts"), "x").unwrap();
        let adesso = ts(2026, 12, 19, 2, 0);
        let esegui = |cmd: &str, args: &[String], _cwd: Option<&Path>| -> Option<String> {
            if cmd != "git" {
                return Some(String::new());
            }
            if args.iter().any(|a| a == "rev-parse") {
                return Some("lavoro/x\n".into());
            }
            if args.iter().any(|a| a == "rev-list") {
                return Some("2\n".into());
            }
            if args.iter().any(|a| a == "status") {
                return Some(" M a.ts\n".into());
            }
            Some(String::new())
        };
        let stat = |_p: &Path| -> Option<i64> { Some(adesso - 25 * 60_000) };
        let w = dettagli_worktree(dir.path(), adesso, &esegui, &stat);
        assert_eq!(w["ramo"], json!("lavoro/x"));
        assert_eq!(w["avanti"], json!(2));
        assert_eq!(w["nonSalvati"], json!(1));
        assert_eq!(w["nonSalvatiMinuti"], json!(25));
        assert_eq!(w["debole"], json!(false));
    }

    #[test]
    fn ramo_pulito_indietro_su_origin_main_non_sembra_test_indebolito() {
        let dir = tempfile::tempdir().unwrap();
        let chiamate: RefCell<Vec<Vec<String>>> = RefCell::new(Vec::new());
        let cancellato = "diff --git a/a.test.mjs b/a.test.mjs\n--- a/a.test.mjs\n+++ b/a.test.mjs\n@@ -1,2 +1,1 @@\n-it('x', () => { expect(1).toBe(1); });\n";
        let esegui = |cmd: &str, args: &[String], _cwd: Option<&Path>| -> Option<String> {
            if cmd != "git" {
                return Some(String::new());
            }
            chiamate.borrow_mut().push(args.to_vec());
            if args.iter().any(|a| a == "rev-parse") {
                return Some("main\n".into());
            }
            if args.iter().any(|a| a == "rev-list") {
                return Some("0\n".into());
            }
            if args.iter().any(|a| a == "status") {
                return Some(String::new());
            }
            if args.iter().any(|a| a == "diff") {
                if args.iter().any(|a| a == "origin/main") {
                    return Some(cancellato.into());
                }
                if args.iter().any(|a| a == "origin/main...HEAD") {
                    return Some(String::new());
                }
            }
            Some(String::new())
        };
        let stat = |_p: &Path| -> Option<i64> { None };
        let w = dettagli_worktree(dir.path(), 0, &esegui, &stat);
        assert_eq!(w["ramo"], json!("main"));
        assert_eq!(w["avanti"], json!(0));
        assert_eq!(w["debole"], json!(false));
        assert_eq!(w["provaIndebolita"], json!(false));
        assert!(w["segnali"].as_array().unwrap().is_empty());
        assert!(w["segnaliProva"].as_array().unwrap().is_empty());
        let calls = chiamate.borrow();
        let dir_s = dir.path().to_string_lossy().to_string();
        let atteso_diff = vec![
            "-C".to_string(),
            dir_s.clone(),
            "diff".into(),
            "origin/main...HEAD".into(),
        ];
        let vietato = vec!["-C".to_string(), dir_s, "diff".into(), "origin/main".into()];
        assert!(calls.iter().any(|c| c == &atteso_diff));
        assert!(!calls.iter().any(|c| c == &vietato));
    }
}
