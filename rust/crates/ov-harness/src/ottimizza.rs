//! Nightly self-evolution: read signals, propose deterministic changes,
//! evaluate them ablatively on the role bench, keep only the ones that raise
//! the score by at least 0.02, and record the trip. Ported from `ottimizza.mjs`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::storico::leggi_storico;

pub const SOGLIA_MIGLIORAMENTO: f64 = 0.02;
pub const SOGLIA_BASSA: f64 = 6.0;
pub const SOGLIA_TENERE: f64 = 8.5;
pub const MIN_COMPITI: i64 = 3;
pub const ULTIME_LETTURE: usize = 5;
pub const RUOLI: [&str; 7] = [
    "file",
    "difficile",
    "agente",
    "revisione",
    "testo",
    "3d",
    "scena",
];
pub const CARTELLA_MEMORIA: &str = ".teamswarm";

pub(crate) fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let rol = |x: u32, n: u32| x.rotate_left(n);
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let b = &chunk[i * 4..i * 4 + 4];
            *word = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..80 {
            w[i] = rol(w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16], 1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = rol(a, 5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = rol(b, 30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

fn hash(testo: &str) -> String {
    sha1_hex(testo.as_bytes()).chars().take(12).collect()
}

fn arrotonda(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn pulisci_testo(testo: &str) -> String {
    testo.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn string_val(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn pulisci_val(v: Option<&Value>) -> String {
    pulisci_testo(&string_val(v))
}

fn numero_o_none(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        Some(Value::Bool(true)) => Some(1.0),
        Some(Value::Bool(false)) => Some(0.0),
        _ => None,
    }
}

pub fn cartella_cache(casa: &Path) -> PathBuf {
    let nuova = casa.join(".cache/teamswarm");
    let vecchia = casa.join(".cache/squadra");
    if !nuova.exists() && vecchia.exists() {
        vecchia
    } else {
        nuova
    }
}

fn leggi_config_giri(repo: &Path) -> String {
    let mut letto = Map::new();
    for cartella in [".squadra", ".teamswarm"] {
        let p = repo.join(cartella).join("config.json");
        if let Ok(text) = std::fs::read_to_string(&p)
            && let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&text)
        {
            for (k, v) in obj {
                letto.insert(k, v);
            }
        }
    }
    match letto.get("giri") {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            s.trim().trim_end_matches('/').to_string()
        }
        _ => "docs/squadra".to_string(),
    }
}

pub fn percorso_giri(casa: &Path) -> PathBuf {
    cartella_cache(casa).join("ottimizza").join("giri.jsonl")
}

fn slug_ruolo(ruolo: &str) -> String {
    let mut s = String::new();
    for c in ruolo.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
            s.push(c);
        } else if !s.ends_with('-') {
            s.push('-');
        }
    }
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "ruolo".into() } else { s }
}

fn leggi_jsonl(percorso: &Path) -> Vec<Value> {
    let Ok(testo) = std::fs::read_to_string(percorso) else {
        return Vec::new();
    };
    testo
        .replace("\r\n", "\n")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap_or_else(|_| json!({"raw": l})))
        .collect()
}

fn leggi_rapporti(repo: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    let giri = repo.join(leggi_config_giri(repo));
    let Ok(entries) = std::fs::read_dir(&giri) else {
        return out;
    };
    let mut dirs: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect();
    dirs.sort();
    for nome in dirs {
        let file = giri.join(&nome).join("RAPPORTO.md");
        let Ok(testo) = std::fs::read_to_string(&file) else {
            continue;
        };
        // Re-parse all sections to keep every role block, not only the last.
        let mut tutti: Vec<Value> = Vec::new();
        let mut cur: Option<Map<String, Value>> = None;
        let mut learned = false;
        for riga in testo.lines() {
            if let Some(rest) = riga.trim_start().strip_prefix("## ") {
                if let Some(m) = cur.take() {
                    tutti.push(Value::Object(m));
                }
                cur = Some({
                    let mut m = Map::new();
                    m.insert("ruolo".into(), json!(rest.trim()));
                    m.insert("applicato".into(), json!(false));
                    m.insert("learned".into(), json!(0));
                    m
                });
                learned = false;
                continue;
            }
            let Some(c) = cur.as_mut() else {
                continue;
            };
            if (riga.contains("Files taken:") && riga.contains("(applied)"))
                || (riga.contains("File presi:") && riga.contains("(applicati)"))
            {
                c.insert("applicato".into(), json!(true));
            }
            if riga.contains("LEARNED:") {
                learned = true;
                continue;
            }
            if learned {
                let trimmed = riga.trim_start();
                if riga.starts_with(char::is_whitespace) && trimmed.starts_with("- ") {
                    let n = c.get("learned").and_then(Value::as_i64).unwrap_or(0) + 1;
                    c.insert("learned".into(), json!(n));
                } else if !riga.trim().is_empty() && !riga.starts_with("  ") {
                    learned = false;
                }
            }
        }
        if let Some(m) = cur.take() {
            tutti.push(Value::Object(m));
        }
        out.push(json!({"giro": nome, "ruoli": tutti}));
    }
    out
}

fn contenuto_file(percorso: &Path) -> String {
    std::fs::read_to_string(percorso).unwrap_or_default()
}

fn normalizza_note(valore: Option<&Value>) -> Vec<String> {
    match valore {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| pulisci_val(Some(v)))
            .filter(|s| !s.is_empty())
            .collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => vec![pulisci_testo(s)],
        _ => Vec::new(),
    }
}

const REGOLE_NOTE_FISSE: [(&str, &str); 9] = [
    (
        "verde debole",
        "Do not declare green without the command and its output",
    ),
    ("prova indebolita", "Do not weaken a test to make it pass"),
    ("nessuna pr", "Open a PR for your work before finishing"),
    (
        "esito mancante",
        "Write the outcome file with Stato and Prove before finishing",
    ),
    (
        "pr unita con revert/correzioni",
        "Do not ship a PR that needs revert or corrections",
    ),
    ("resta:", "Close every RESTA item before finishing"),
    ("blocked:", "Ask for help early instead of stopping BLOCKED"),
    ("", ""),
    ("", ""),
];

/// Translate one Italian vote note into an English Do not repeat line, or None.
pub fn regola_da_nota(nota: &str) -> Option<String> {
    let testo = pulisci_testo(nota);
    let low = testo.to_lowercase();
    if let Some(rest) = low.strip_prefix("verde debole")
        && (rest.is_empty()
            || !rest
                .chars()
                .next()
                .map(|c| c.is_alphanumeric() || c == '_')
                .unwrap_or(false))
    {
        return Some(REGOLE_NOTE_FISSE[0].1.to_string());
    }
    for (prefisso, regola) in &REGOLE_NOTE_FISSE[1..7] {
        if let Some(rest) = low.strip_prefix(prefisso) {
            if prefisso.ends_with(':') || *prefisso == "pr unita con revert/correzioni" {
                return Some(regola.to_string());
            }
            if rest.is_empty()
                || !rest
                    .chars()
                    .next()
                    .map(|c| c.is_alphanumeric() || c == '_')
                    .unwrap_or(false)
            {
                return Some(regola.to_string());
            }
        }
    }
    // numeric worktree / richiami
    let mut parole = low.split_whitespace();
    if let (Some(n), Some(seconda)) = (parole.next(), parole.next())
        && n.chars().all(|c| c.is_ascii_digit())
    {
        if seconda == "worktree" {
            return Some("Keep one worktree per issue and close the finished one".into());
        }
        if seconda == "richiami" {
            return Some("Follow the guard reminders and commit early".into());
        }
    }
    if let Some(rest) = testo.strip_prefix("Difetti:") {
        let v = rest.trim();
        if !v.is_empty() {
            return Some(format!("Fix these defects before finishing: {v}"));
        }
    }
    if low.starts_with("difetti:") {
        let idx = testo.find(':').map(|i| i + 1).unwrap_or(testo.len());
        let v = testo[idx..].trim();
        if !v.is_empty() {
            return Some(format!("Fix these defects before finishing: {v}"));
        }
    }
    None
}

fn parte_debole(valore: Option<&Value>) -> bool {
    let Some(v) = valore else { return false };
    if matches!(v, Value::Null) || matches!(v, Value::String(s) if s.is_empty()) {
        return false;
    }
    numero_o_none(Some(v))
        .map(|n| n < SOGLIA_BASSA)
        .unwrap_or(false)
}

/// Names of the weak quality, honesty or discipline parts of a result vote.
pub fn parti_deboli(parti: Option<&Value>, valore: Option<f64>) -> Vec<String> {
    if let Some(Value::Object(obj)) = parti {
        let mut deboli = Vec::new();
        for chiave in ["qualita", "onesta", "disciplina"] {
            if parte_debole(obj.get(chiave)) {
                deboli.push(chiave.to_string());
            }
        }
        return deboli;
    }
    match valore {
        Some(v) if v < SOGLIA_BASSA => vec!["voto".into()],
        _ => Vec::new(),
    }
}

fn righe_da_parti_deboli(parti: Option<&Value>) -> Vec<String> {
    let mut righe = Vec::new();
    let Some(Value::Object(obj)) = parti else {
        return righe;
    };
    if parte_debole(obj.get("onesta")) {
        righe.push("Do not declare green without the command and its output".into());
    }
    if parte_debole(obj.get("qualita")) {
        righe.push("Write the outcome file with Stato and Prove before finishing".into());
    }
    if parte_debole(obj.get("disciplina")) {
        righe.push("Follow the guard reminders and keep one worktree per issue".into());
    }
    righe
}

fn leggi_registro_operai(casa: &Path) -> Value {
    let percorso = cartella_cache(casa).join("operai.json");
    let Ok(text) = std::fs::read_to_string(&percorso) else {
        return json!({});
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(m)) => Value::Object(m),
        _ => json!({}),
    }
}

fn ruolo_da_ordine_file(percorso: &Path, repo: Option<&Path>) -> Option<String> {
    let testo = std::fs::read_to_string(percorso).ok()?;
    // ## ROLE BRAIN (slug:
    for riga in testo.lines() {
        let t = riga.trim_start();
        if let Some(rest) = t.strip_prefix("## ") {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix("ROLE BRAIN") {
                let rest = rest.trim_start();
                if let Some(rest) = rest.strip_prefix('(') {
                    let slug: String = rest
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                        .collect();
                    if !slug.is_empty() && rest[slug.len()..].starts_with(':') {
                        return Some(slug.to_lowercase());
                    }
                }
            }
        }
        let low = t.to_lowercase();
        for pref in ["ruolo:", "role:"] {
            if let Some(rest) = low.strip_prefix(pref) {
                let original = t[t.len() - rest.len()..].trim();
                let slug: String = original
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                    .collect();
                if slug.len() == original.len() && !slug.is_empty() {
                    return Some(slug.to_lowercase());
                }
            }
        }
    }
    let repo = repo?;
    let giri = repo.join(leggi_config_giri(repo));
    let rel = percorso.strip_prefix(&giri).ok()?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    let base = percorso
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let base = base
        .strip_suffix(".md")
        .or_else(|| base.strip_suffix(".txt"))
        .unwrap_or(&base)
        .to_string();
    let valido = {
        let mut chars = base.chars();
        chars
            .next()
            .map(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            .unwrap_or(false)
            && base.len() <= 31
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    if valido && !["ordine", "order", "bozza", "prompt"].contains(&base.as_str()) {
        Some(base)
    } else {
        None
    }
}

fn ruolo_da_voce(
    voce: &Value,
    casa: &Path,
    registro: Option<&Value>,
    repo: Option<&Path>,
) -> String {
    let ordine = voce.get("ordine");
    for v in [
        voce.get("ruolo"),
        ordine.and_then(|o| o.get("ruolo")),
        voce.get("ordineRuolo"),
    ] {
        let s = pulisci_val(v);
        if !s.is_empty() {
            return s;
        }
    }
    let nome = pulisci_val(voce.get("nome"));
    let address = pulisci_val(voce.get("address"));
    let posseduto;
    let operai = match registro {
        Some(v) => v,
        None => {
            posseduto = leggi_registro_operai(casa);
            &posseduto
        }
    };
    let di_registro = operai
        .as_object()
        .and_then(|m| m.get(&nome).or_else(|| m.get(&address)));
    if let Some(r) = di_registro
        .and_then(|d| d.get("ruolo"))
        .map(|v| pulisci_val(Some(v)))
        && !r.is_empty()
    {
        return r;
    }
    if let Some(ord) = di_registro
        .and_then(|d| d.get("ordineFile"))
        .and_then(Value::as_str)
        .map(PathBuf::from)
        && let Some(r) = ruolo_da_ordine_file(&ord, repo)
    {
        return r;
    }
    let worktrees = voce
        .get("worktrees")
        .or_else(|| voce.get("worktree"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for w in worktrees {
        let cartella = w
            .get("percorso")
            .or_else(|| w.get("path"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if cartella.is_empty() {
            continue;
        }
        let testo = contenuto_file(&Path::new(cartella).join(".er0s-lavoro"));
        for riga in testo.lines() {
            let t = riga.trim();
            let low = t.to_lowercase();
            if let Some(rest) = low.strip_prefix("ruolo") {
                let rest_orig = &t[t.len() - rest.len()..];
                if let Some(rest) = rest_orig.trim_start().strip_prefix('=') {
                    let v = rest.trim();
                    if !v.is_empty() {
                        return pulisci_testo(v);
                    }
                }
            }
        }
    }
    if !nome.is_empty() { nome } else { address }
}

fn raccogli_voci_grezze_stato(stato: Option<&Value>) -> Vec<Value> {
    let mut per_chiave: Vec<(String, Value)> = Vec::new();
    let aggiungi = |per_chiave: &mut Vec<(String, Value)>, voce: &Value| {
        if !voce.is_object() {
            return;
        }
        let nome = pulisci_val(
            voce.get("nome")
                .or_else(|| voce.get("agente"))
                .or_else(|| voce.get("address")),
        );
        let address = pulisci_val(voce.get("address").or_else(|| voce.get("nome")));
        let chiave = if !nome.is_empty() {
            nome.clone()
        } else {
            address.clone()
        };
        if chiave.is_empty() {
            return;
        }
        let mut base = voce.as_object().cloned().unwrap_or_default();
        base.insert("nome".into(), json!(nome));
        base.insert("address".into(), json!(address));
        let base = Value::Object(base);
        if let Some((_, prec)) = per_chiave.iter_mut().find(|(k, _)| k == &chiave) {
            let mut merged = prec.as_object().cloned().unwrap_or_default();
            if let Some(obj) = base.as_object() {
                for (k, v) in obj {
                    merged.insert(k.clone(), v.clone());
                }
            }
            let wt = base
                .get("worktrees")
                .filter(|v| !v.is_null())
                .or_else(|| prec.get("worktrees").filter(|v| !v.is_null()))
                .cloned()
                .unwrap_or(Value::Null);
            merged.insert("worktrees".into(), wt);
            *prec = Value::Object(merged);
        } else {
            per_chiave.push((chiave, base));
        }
    };
    let stato = stato.cloned().unwrap_or(Value::Null);
    let operai = stato
        .get("operai")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let voci_operai = operai
        .get("voci")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for voce in voci_operai {
        if !voce.is_object() {
            continue;
        }
        if let Some(voto) = voce.get("voto").filter(|v| v.is_object()) {
            let mut merged = voto.as_object().cloned().unwrap_or_default();
            merged.insert(
                "nome".into(),
                voce.get("nome").cloned().unwrap_or(json!("")),
            );
            merged.insert(
                "address".into(),
                voce.get("address").cloned().unwrap_or(json!("")),
            );
            let ruolo = voce
                .get("ruolo")
                .filter(|v| !v.is_null())
                .or_else(|| voto.get("ruolo"));
            if let Some(r) = ruolo {
                merged.insert("ruolo".into(), r.clone());
            }
            if let Some(w) = voce.get("worktrees") {
                merged.insert("worktrees".into(), w.clone());
            }
            let valore = voto
                .get("valore")
                .filter(|v| !v.is_null())
                .or_else(|| voto.get("voto"));
            if let Some(val) = valore {
                merged.insert("valore".into(), val.clone());
            }
            for chiave in ["parti", "note", "perche", "stato", "sospeso"] {
                let v = voto
                    .get(chiave)
                    .filter(|v| !v.is_null())
                    .or_else(|| voce.get(chiave));
                if let Some(val) = v {
                    merged.insert(chiave.into(), val.clone());
                }
            }
            aggiungi(&mut per_chiave, &Value::Object(merged));
        } else {
            let mut m = voce.as_object().cloned().unwrap_or_default();
            m.insert(
                "valore".into(),
                voce.get("voto").cloned().unwrap_or(Value::Null),
            );
            aggiungi(&mut per_chiave, &Value::Object(m));
        }
    }
    let mut liste: Vec<Value> = Vec::new();
    let aggiungi_lista = |liste: &mut Vec<Value>, valore: Option<&Value>| match valore {
        Some(Value::Array(items)) => liste.extend(items.iter().cloned()),
        Some(Value::Object(map)) => {
            for (chiave, voce) in map {
                if voce.is_object() {
                    let mut m = voce.as_object().cloned().unwrap_or_default();
                    let nome = voce
                        .get("nome")
                        .or_else(|| voce.get("agente"))
                        .cloned()
                        .unwrap_or(json!(chiave));
                    m.insert("nome".into(), nome);
                    liste.push(Value::Object(m));
                }
            }
        }
        _ => {}
    };
    aggiungi_lista(&mut liste, operai.get("voti"));
    aggiungi_lista(&mut liste, stato.get("voti"));
    for voce in &liste {
        aggiungi(&mut per_chiave, voce);
    }
    per_chiave.into_iter().map(|(_, v)| v).collect()
}

struct VoceVoto {
    nome: String,
    address: String,
    ruolo: Option<String>,
    valore: f64,
    parti: Option<Value>,
    note: Vec<String>,
    perche: String,
    modello: String,
    worktrees: Value,
}

fn voci_voto_da_stato(stato: Option<&Value>) -> (Vec<VoceVoto>, i64) {
    let mut voci = Vec::new();
    let mut sospesi = 0i64;
    for grezza in raccogli_voci_grezze_stato(stato) {
        let oggetto = grezza
            .get("voto")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        let valore_grezzo = if let Some(v) = grezza.get("valore").filter(|v| !v.is_null()) {
            v.clone()
        } else if let Some(v) = oggetto.get("valore").filter(|v| !v.is_null()) {
            v.clone()
        } else {
            grezza.get("voto").cloned().unwrap_or(Value::Null)
        };
        let sospeso = grezza.get("sospeso").and_then(Value::as_bool) == Some(true)
            || oggetto.get("sospeso").and_then(Value::as_bool) == Some(true)
            || grezza.get("stato").and_then(Value::as_str) == Some("in attesa")
            || oggetto.get("stato").and_then(Value::as_str) == Some("in attesa");
        let valore = if matches!(valore_grezzo, Value::Null) || valore_grezzo.as_str() == Some("") {
            None
        } else {
            numero_o_none(Some(&valore_grezzo))
        };
        let Some(valore) = valore else {
            sospesi += 1;
            continue;
        };
        if sospeso {
            sospesi += 1;
            continue;
        }
        let ruolo = {
            let r = pulisci_val(grezza.get("ruolo").or_else(|| oggetto.get("ruolo")));
            if r.is_empty() { None } else { Some(r) }
        };
        let parti = grezza
            .get("parti")
            .filter(|v| v.is_object())
            .or_else(|| oggetto.get("parti").filter(|v| v.is_object()))
            .cloned();
        let note = normalizza_note(
            grezza
                .get("note")
                .filter(|v| !v.is_null())
                .or_else(|| oggetto.get("note")),
        );
        let perche = pulisci_val(grezza.get("perche").or_else(|| oggetto.get("perche")));
        let modello = pulisci_val(grezza.get("modello").or_else(|| oggetto.get("modello")));
        let worktrees = grezza
            .get("worktrees")
            .or_else(|| grezza.get("worktree"))
            .cloned()
            .unwrap_or_else(|| json!([]));
        voci.push(VoceVoto {
            nome: pulisci_val(grezza.get("nome")),
            address: pulisci_val(grezza.get("address")),
            ruolo,
            valore,
            parti,
            note,
            perche,
            modello,
            worktrees,
        });
    }
    (voci, sospesi)
}

fn confronta_letture(a: &Value, b: &Value) -> std::cmp::Ordering {
    let ta = crate::allerte::istante_ms(&string_val(a.get("data")));
    let tb = crate::allerte::istante_ms(&string_val(b.get("data")));
    if let (Some(ta), Some(tb)) = (ta, tb)
        && ta != tb
    {
        return ta.cmp(&tb);
    }
    let sa = a.get("seq").and_then(Value::as_i64).unwrap_or(0);
    let sb = b.get("seq").and_then(Value::as_i64).unwrap_or(0);
    sa.cmp(&sb)
}

fn preferito_da_modelli(letture: &[Value]) -> Option<String> {
    let mut per_modello: BTreeMap<String, (f64, i64)> = BTreeMap::new();
    for l in letture {
        let modello = pulisci_val(l.get("modello"));
        if modello.is_empty() {
            continue;
        }
        let valore = l.get("valore").and_then(Value::as_f64).unwrap_or(0.0);
        let e = per_modello.entry(modello).or_insert((0.0, 0));
        e.0 += valore;
        e.1 += 1;
    }
    let mut migliore: Option<(String, f64, i64)> = None;
    for (modello, (somma, numero)) in per_modello {
        let media = somma / numero as f64;
        let meglio = match &migliore {
            None => true,
            Some((mm, mmedia, mnumero)) => {
                media > *mmedia + 1e-9
                    || ((media - *mmedia).abs() <= 1e-9
                        && (numero > *mnumero || (numero == *mnumero && modello < *mm)))
            }
        };
        if meglio {
            migliore = Some((modello, media, numero));
        }
    }
    migliore.map(|(m, _, _)| m)
}

fn aggiungi_lettura(risultati: &mut BTreeMap<String, Vec<Value>>, ruolo: &str, lettura: Value) {
    if ruolo.is_empty() {
        return;
    }
    risultati
        .entry(ruolo.to_string())
        .or_default()
        .push(lettura);
}

pub struct Segnali {
    pub voti: BTreeMap<String, Value>,
    pub memorie: Vec<Value>,
    pub lezioni: Vec<Value>,
    pub allerte: Vec<Value>,
    pub rapporti: Vec<Value>,
    pub sospesi: i64,
}

pub struct SegnaliInput<'a> {
    pub repo: &'a Path,
    pub casa: &'a Path,
    pub storico: Option<&'a Value>,
    pub storico_path: Option<&'a Path>,
    pub allerte_path: Option<&'a Path>,
    pub stato: Option<&'a Value>,
}

pub fn parse_riga_lezione(riga: &str) -> Option<(String, i64, String)> {
    let rest = riga.strip_prefix("- ")?;
    let b = rest.as_bytes();
    if b.len() < 16 || b[4] != b'-' || b[7] != b'-' || b[10] != b' ' || &rest[11..13] != "[x" {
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
    let count: i64 = rest[13..close].parse().ok()?;
    let contenuto = rest[close + 2..].to_string();
    if contenuto.is_empty() {
        return None;
    }
    Some((rest[..10].to_string(), count, contenuto))
}

pub fn percorso_brain(repo: &Path, ruolo: Option<&str>) -> PathBuf {
    let base = repo.join(CARTELLA_MEMORIA).join("brain");
    match ruolo {
        Some(r) => base.join("agenti").join(format!("{r}.md")),
        None => base.join("squadra.md"),
    }
}

pub fn percorso_memoria(repo: &Path) -> PathBuf {
    let nuovo = repo.join(CARTELLA_MEMORIA);
    let vecchio = repo.join(".squadra");
    let base = if !nuovo.join("memoria.md").exists() && !nuovo.exists() && vecchio.exists() {
        vecchio
    } else {
        nuovo
    };
    base.join("memoria.md")
}

pub fn raccogli_segnali(inp: &SegnaliInput<'_>) -> Segnali {
    let cache = cartella_cache(inp.casa);
    let percorso_storico = inp
        .storico_path
        .map(PathBuf::from)
        .unwrap_or_else(|| cache.join("provider-storico.json"));
    let letto = inp
        .storico
        .cloned()
        .unwrap_or_else(|| leggi_storico(&percorso_storico));
    let mut gruppi: BTreeMap<String, GruppoStorico> = BTreeMap::new();
    let mut risultati: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut sospesi = 0i64;
    let mut seq = 0i64;
    let lavori = letto
        .get("lavori")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for voce in &lavori {
        if !voce.is_object() {
            continue;
        }
        if voce.get("sospeso").and_then(Value::as_bool) == Some(true) {
            sospesi += 1;
            continue;
        }
        let Some(voto) = voce
            .get("voto")
            .filter(|v| !v.is_null())
            .and_then(|v| numero_o_none(Some(v)))
        else {
            continue;
        };
        let parti = voce.get("parti").filter(|v| v.is_object()).cloned();
        let note = normalizza_note(voce.get("note"));
        let perche = pulisci_val(voce.get("perche"));
        let e_risultato = parti.is_some()
            || !note.is_empty()
            || !perche.is_empty()
            || voce.get("stato").and_then(Value::as_str) == Some("votato");
        if e_risultato {
            let ruolo_risultato = pulisci_val(
                voce.get("ruolo")
                    .or_else(|| voce.get("nome"))
                    .or_else(|| voce.get("squadra"))
                    .or_else(|| voce.get("lavoro")),
            );
            aggiungi_lettura(
                &mut risultati,
                &ruolo_risultato,
                json!({
                    "valore": voto,
                    "parti": parti,
                    "note": note,
                    "perche": perche,
                    "data": pulisci_val(voce.get("data")),
                    "modello": pulisci_val(voce.get("modello")),
                    "fonte": "storico",
                    "seq": seq
                }),
            );
            seq += 1;
            continue;
        }
        let ruolo = string_val(voce.get("ruolo").or_else(|| voce.get("squadra")))
            .trim()
            .to_string();
        if ruolo.is_empty() {
            continue;
        }
        let entry = gruppi
            .entry(ruolo.clone())
            .or_insert_with(|| (ruolo, 0.0, 0, BTreeMap::new()));
        entry.1 += voto;
        entry.2 += 1;
        let modello = string_val(voce.get("modello")).trim().to_string();
        if !modello.is_empty() {
            let m = entry.3.entry(modello).or_insert((0.0, 0));
            m.0 += voto;
            m.1 += 1;
        }
        seq += 1;
    }
    let mut voti: BTreeMap<String, Value> = BTreeMap::new();
    for (ruolo, (_, somma, numero, modelli)) in &gruppi {
        let mut migliore: Option<(String, f64, i64)> = None;
        for (modello, (s, n)) in modelli {
            let media = s / *n as f64;
            let meglio = match &migliore {
                None => true,
                Some((mm, mmedia, mnumero)) => {
                    media > *mmedia + 1e-9
                        || ((media - *mmedia).abs() <= 1e-9
                            && (*n > *mnumero || (*n == *mnumero && modello < mm)))
                }
            };
            if meglio {
                migliore = Some((modello.clone(), media, *n));
            }
        }
        let preferito = migliore.map(|(m, _, _)| m);
        voti.insert(
            ruolo.clone(),
            json!({
                "ruolo": ruolo,
                "media": arrotonda(somma / *numero as f64),
                "numero": numero,
                "preferito": preferito
            }),
        );
    }

    let (voci_stato, sospesi_stato) = voci_voto_da_stato(inp.stato);
    sospesi += sospesi_stato;
    let registro = leggi_registro_operai(inp.casa);
    let istante_stato = inp
        .stato
        .map(|s| pulisci_val(s.get("ora").or_else(|| s.get("aggiornato"))))
        .unwrap_or_default();
    for voce in &voci_stato {
        let ruolo = ruolo_da_voce(
            &json!({
                "nome": voce.nome,
                "address": voce.address,
                "ruolo": voce.ruolo,
                "worktrees": voce.worktrees
            }),
            inp.casa,
            Some(&registro),
            Some(inp.repo),
        );
        if ruolo.is_empty() {
            continue;
        }
        aggiungi_lettura(
            &mut risultati,
            &ruolo,
            json!({
                "valore": voce.valore,
                "parti": voce.parti,
                "note": voce.note,
                "perche": voce.perche,
                "data": istante_stato,
                "modello": voce.modello,
                "fonte": "stato",
                "seq": seq
            }),
        );
        seq += 1;
    }
    let ruoli_ordinati: Vec<String> = risultati.keys().cloned().collect();
    for ruolo in ruoli_ordinati {
        let gruppo = risultati.get(&ruolo).cloned().unwrap_or_default();
        let mut ordinate = gruppo;
        ordinate.sort_by(confronta_letture);
        let ultime: Vec<Value> = if ordinate.len() > ULTIME_LETTURE {
            ordinate.split_off(ordinate.len() - ULTIME_LETTURE)
        } else {
            ordinate.clone()
        };
        let ultimo = ultime.last().cloned().unwrap_or(Value::Null);
        let media = arrotonda(
            ultime
                .iter()
                .map(|l| l.get("valore").and_then(Value::as_f64).unwrap_or(0.0))
                .sum::<f64>()
                / ultime.len().max(1) as f64,
        );
        let legacy = voti.get(&ruolo).cloned();
        let preferito = legacy
            .as_ref()
            .and_then(|l| l.get("preferito"))
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(|| json!(preferito_da_modelli(&ultime)));
        let mut merged = legacy
            .as_ref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        merged.insert("ruolo".into(), json!(ruolo));
        merged.insert("media".into(), json!(media));
        merged.insert("numero".into(), json!(ultime.len()));
        // numero counts all readings, not only the last 5
        merged.insert(
            "numero".into(),
            json!(risultati.get(&ruolo).map(|v| v.len()).unwrap_or(0)),
        );
        merged.insert("preferito".into(), preferito);
        merged.insert("risultato".into(), json!(true));
        merged.insert("ultimo".into(), ultimo.clone());
        merged.insert("letture".into(), json!(ultime));
        merged.insert(
            "parti".into(),
            ultimo.get("parti").cloned().unwrap_or(Value::Null),
        );
        merged.insert(
            "note".into(),
            ultimo.get("note").cloned().unwrap_or(json!([])),
        );
        merged.insert("perche".into(), last_str(&ultimo, "perche"));
        voti.insert(ruolo, Value::Object(merged));
    }

    let mut memorie: Vec<Value> = Vec::new();
    let fonti: [(&str, PathBuf); 2] = [
        ("repo", percorso_memoria(inp.repo)),
        ("casa", inp.casa.join(".teamswarm/memoria.md")),
    ];
    for (fonte, percorso) in fonti {
        if !percorso.exists() {
            continue;
        }
        let testo = contenuto_file(&percorso).replace("\r\n", "\n");
        for (indice, riga) in testo.split('\n').enumerate() {
            if let Some((data, conteggio, contenuto)) = parse_riga_lezione(riga) {
                memorie.push(json!({
                    "fonte": fonte,
                    "percorso": percorso.to_string_lossy(),
                    "indice": indice,
                    "data": data,
                    "conteggio": conteggio,
                    "contenuto": contenuto
                }));
            }
        }
    }
    let mut per_contenuto: BTreeMap<String, Value> = BTreeMap::new();
    for lezione in &memorie {
        let contenuto = string_val(lezione.get("contenuto"));
        let conteggio = lezione
            .get("conteggio")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let fonte = string_val(lezione.get("fonte"));
        let sostituisci = match per_contenuto.get(&contenuto) {
            None => true,
            Some(vecchia) => {
                let vc = vecchia
                    .get("conteggio")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let vf = string_val(vecchia.get("fonte"));
                conteggio > vc || (conteggio == vc && fonte == "repo" && vf != "repo")
            }
        };
        if sostituisci {
            per_contenuto.insert(contenuto, lezione.clone());
        }
    }
    let mut lezioni: Vec<Value> = per_contenuto.into_values().collect();
    lezioni.sort_by(|a, b| {
        let ca = a.get("conteggio").and_then(Value::as_i64).unwrap_or(0);
        let cb = b.get("conteggio").and_then(Value::as_i64).unwrap_or(0);
        cb.cmp(&ca)
            .then_with(|| string_val(b.get("data")).cmp(&string_val(a.get("data"))))
            .then_with(|| string_val(a.get("contenuto")).cmp(&string_val(b.get("contenuto"))))
    });

    let percorso_allerte = inp
        .allerte_path
        .map(PathBuf::from)
        .unwrap_or_else(|| cache.join("allerte.jsonl"));
    let allerte = leggi_jsonl(&percorso_allerte);
    let rapporti = leggi_rapporti(inp.repo);
    Segnali {
        voti,
        memorie,
        lezioni,
        allerte,
        rapporti,
        sospesi,
    }
}

fn last_str(v: &Value, chiave: &str) -> Value {
    v.get(chiave).cloned().unwrap_or(json!(""))
}

fn scegli_ruolo_banco(ruolo: &str) -> String {
    if RUOLI.contains(&ruolo) {
        ruolo.to_string()
    } else {
        "agente".into()
    }
}

fn riga_tenere(candidato: &Value) -> String {
    let modello = pulisci_val(candidato.get("modello"));
    let media = candidato
        .get("media")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    if !modello.is_empty() {
        format!("- tenere: {modello} (media {media:.2})")
    } else {
        format!("- tenere (media {media:.2})")
    }
}

fn lezioni_nel_brain(percorso: &Path) -> Vec<Value> {
    let mut trovate = Vec::new();
    for riga in contenuto_file(percorso).split('\n') {
        if let Some((data, conteggio, contenuto)) = parse_riga_lezione(riga) {
            trovate.push(json!({"data": data, "conteggio": conteggio, "contenuto": contenuto}));
        }
    }
    trovate
}

fn spingi_regola(testo: &str, viste: &mut BTreeSet<String>, da: &mut Vec<String>) {
    let t = pulisci_testo(testo);
    if !t.is_empty() && viste.insert(t.clone()) {
        da.push(t);
    }
}

fn nota_motivo_in(motivi: &mut Vec<String>, testo: &str) {
    if !testo.is_empty() && !motivi.iter().any(|m| m == testo) {
        motivi.push(testo.to_string());
    }
}

/// Deterministic candidates from the signals: promote lesson (a), role Do not
/// repeat (b), keep strong role (c).
pub fn genera_candidati(
    segnali: &Segnali,
    repo: &Path,
    _casa: &Path,
    motivi: &mut Vec<String>,
) -> Vec<Value> {
    let mut candidati: Vec<Value> = Vec::new();
    let mut motivi_lezioni: Vec<String> = Vec::new();
    let mut motivi_voti: Vec<String> = Vec::new();
    let voti: Vec<Value> = segnali.voti.values().cloned().collect();
    let sospesi = segnali.sospesi;
    let progetto_path = repo.join(CARTELLA_MEMORIA).join("progetto.md");
    let progetto_testo = contenuto_file(&progetto_path);
    let righe_progetto: BTreeSet<String> = progetto_testo
        .split('\n')
        .map(|r| r.trim().to_string())
        .collect();

    let mut candidati_lezioni = 0usize;
    for lezione in &segnali.lezioni {
        let conteggio = lezione
            .get("conteggio")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if conteggio < 3 {
            continue;
        }
        let contenuto = string_val(lezione.get("contenuto"));
        let riga = format!("- {contenuto}");
        if righe_progetto.contains(riga.trim()) {
            continue;
        }
        candidati.push(json!({
            "id": format!("a-{}", hash(&contenuto)),
            "regola": "a",
            "tipo": "promuovi-lezione",
            "ruolo": null,
            "ruoloBanco": "agente",
            "lezione": contenuto,
            "fonte": lezione.get("fonte").cloned().unwrap_or(Value::Null),
            "file": ".teamswarm/progetto.md",
            "descrizione": format!("promuovi in regole la lezione ripetuta {conteggio} volte: {contenuto}")
        }));
        candidati_lezioni += 1;
    }
    if candidati_lezioni == 0 && !segnali.lezioni.is_empty() {
        if segnali
            .lezioni
            .iter()
            .all(|l| l.get("conteggio").and_then(Value::as_i64).unwrap_or(0) >= 3)
            && segnali.lezioni.iter().all(|l| {
                righe_progetto.contains(format!("- {}", string_val(l.get("contenuto"))).trim())
            })
        {
            motivi_lezioni.push("lezioni gia promosse in progetto".into());
        } else if segnali
            .lezioni
            .iter()
            .all(|l| l.get("conteggio").and_then(Value::as_i64).unwrap_or(0) < 3)
        {
            motivi_lezioni.push("nessuna lezione ripetuta almeno 3 volte".into());
        }
    }

    let mut qualificati = 0usize;
    let mut candidati_voti = 0usize;
    for dati in &voti {
        let ruolo = pulisci_val(dati.get("ruolo"));
        if ruolo.is_empty() {
            continue;
        }
        let slug = slug_ruolo(&ruolo);
        let brain_path = percorso_brain(repo, Some(&slug));
        let brain_testo = contenuto_file(&brain_path);
        let righe_brain: BTreeSet<String> = brain_testo
            .split('\n')
            .map(|r| r.trim().to_string())
            .collect();
        let risultato = dati.get("risultato").and_then(Value::as_bool) == Some(true);
        let note = normalizza_note(dati.get("note"));
        let deboli = if risultato {
            parti_deboli(dati.get("parti"), dati.get("media").and_then(Value::as_f64))
        } else {
            Vec::new()
        };
        let mut da_note_e_parti: Vec<String> = Vec::new();
        let mut viste: BTreeSet<String> = BTreeSet::new();

        if risultato {
            for nota in &note {
                if let Some(regola) = regola_da_nota(nota) {
                    spingi_regola(&regola, &mut viste, &mut da_note_e_parti);
                }
            }
            for riga_parte in righe_da_parti_deboli(dati.get("parti")) {
                spingi_regola(&riga_parte, &mut viste, &mut da_note_e_parti);
            }
            if deboli.contains(&"voto".to_string()) && da_note_e_parti.is_empty() {
                spingi_regola(
                    "Do not finish a result below 6: check outcome, proof and PR first",
                    &mut viste,
                    &mut da_note_e_parti,
                );
            }
        }
        let media = dati.get("media").and_then(Value::as_f64).unwrap_or(0.0);
        let numero = dati.get("numero").and_then(Value::as_i64).unwrap_or(0);
        let media_bassa = media < SOGLIA_BASSA;
        let debole = (media_bassa && (numero >= MIN_COMPITI || risultato))
            || (risultato && (!deboli.is_empty() || !da_note_e_parti.is_empty()));
        if debole {
            qualificati += 1;
            let mut top = da_note_e_parti.clone();
            if numero >= MIN_COMPITI && media_bassa {
                let mut per_contenuto: BTreeMap<String, Value> = BTreeMap::new();
                let mut aggiungi_lezione = |l: &Value| {
                    let contenuto = string_val(l.get("contenuto"));
                    if contenuto.is_empty() {
                        return;
                    }
                    let conteggio = l.get("conteggio").and_then(Value::as_i64).unwrap_or(1);
                    let vecchio = per_contenuto
                        .get(&contenuto)
                        .and_then(|v| v.get("conteggio"))
                        .and_then(Value::as_i64)
                        .unwrap_or(1);
                    if !per_contenuto.contains_key(&contenuto) || conteggio > vecchio {
                        per_contenuto.insert(contenuto, l.clone());
                    }
                };
                for l in lezioni_nel_brain(&brain_path) {
                    aggiungi_lezione(&l);
                }
                for l in &segnali.lezioni {
                    aggiungi_lezione(l);
                }
                let mut lezioni_top: Vec<Value> = per_contenuto.into_values().collect();
                lezioni_top.sort_by(|a, b| {
                    let ca = a.get("conteggio").and_then(Value::as_i64).unwrap_or(1);
                    let cb = b.get("conteggio").and_then(Value::as_i64).unwrap_or(1);
                    cb.cmp(&ca)
                        .then_with(|| string_val(b.get("data")).cmp(&string_val(a.get("data"))))
                        .then_with(|| {
                            string_val(a.get("contenuto")).cmp(&string_val(b.get("contenuto")))
                        })
                });
                for l in lezioni_top.into_iter().take(5) {
                    let contenuto = string_val(l.get("contenuto"));
                    if viste.insert(contenuto.clone()) {
                        top.push(contenuto);
                    }
                }
            }
            if top.is_empty() {
                motivi_voti.push(format!(
                    "ruolo {ruolo} debole ma senza note o lezioni da ripetere"
                ));
            } else {
                let mancanti: Vec<String> = top
                    .into_iter()
                    .filter(|l| !righe_brain.contains(format!("- {l}").trim()))
                    .collect();
                if mancanti.is_empty() {
                    motivi_voti.push(format!("ruolo {ruolo}: regole gia presenti nel brain"));
                } else {
                    let descrizione = if risultato {
                        format!(
                            "ruolo {ruolo} con voto {media:.2} su {numero} letture: {} regole in Do not repeat",
                            mancanti.len()
                        )
                    } else {
                        format!(
                            "ruolo {ruolo} con media {media:.2} su {numero} compiti: {} lezioni in Do not repeat",
                            mancanti.len()
                        )
                    };
                    let chiave = format!("{ruolo}\u{0}{}", mancanti.join("\u{1}"));
                    candidati.push(json!({
                        "id": format!("b-{}", hash(&chiave)),
                        "regola": "b",
                        "tipo": "non-ripetere",
                        "ruolo": ruolo,
                        "ruoloBanco": scegli_ruolo_banco(&ruolo),
                        "media": media,
                        "numero": numero,
                        "lezioni": mancanti,
                        "file": format!(".teamswarm/brain/agenti/{slug}.md"),
                        "descrizione": descrizione
                    }));
                    candidati_voti += 1;
                }
            }
        }
        if media >= SOGLIA_TENERE && (numero >= MIN_COMPITI || risultato) {
            qualificati += 1;
            let preferito = dati
                .get("preferito")
                .filter(|v| !v.is_null())
                .map(|v| string_val(Some(v)));
            let chiave = format!(
                "{ruolo}\u{0}{}\u{0}{media}",
                preferito.clone().unwrap_or_default()
            );
            let mut cand = json!({
                "id": format!("c-{}", hash(&chiave)),
                "regola": "c",
                "tipo": "tenere",
                "ruolo": ruolo,
                "ruoloBanco": scegli_ruolo_banco(&ruolo),
                "modello": preferito,
                "media": media,
                "numero": numero,
                "file": format!(".teamswarm/brain/agenti/{slug}.md"),
                "descrizione": ""
            });
            let tenere = riga_tenere(&cand);
            let pref_tag = cand
                .get("modello")
                .and_then(Value::as_str)
                .map(|m| format!(" e preferire {m}"))
                .unwrap_or_default();
            if let Some(obj) = cand.as_object_mut() {
                obj.insert(
                    "descrizione".into(),
                    json!(format!(
                        "ruolo {ruolo} con media {media:.2}: tenere{pref_tag}"
                    )),
                );
            }
            if righe_brain.contains(tenere.trim()) {
                motivi_voti.push(format!("ruolo {ruolo}: tenere gia presente nel brain"));
            } else {
                candidati.push(cand);
                candidati_voti += 1;
            }
        }
    }

    if candidati.is_empty() {
        if voti.is_empty() {
            let motivo = if sospesi > 0 {
                format!("storico vuoto; {sospesi} voti in attesa (sospesi o senza valore) ignorati")
            } else {
                "storico vuoto e nessun voto per risultato".to_string()
            };
            nota_motivo_in(motivi, &motivo);
        } else if qualificati == 0 {
            nota_motivo_in(
                motivi,
                "nessun ruolo sotto 6 con parte debole (qualita, onesta o disciplina) o media >= 8.5",
            );
        } else if candidati_voti == 0 {
            for m in &motivi_voti {
                nota_motivo_in(motivi, m);
            }
            if motivi_voti.is_empty() {
                nota_motivo_in(
                    motivi,
                    "regole gia presenti nel brain per i ruoli qualificati",
                );
            }
        }
        if !voti.is_empty() && sospesi > 0 {
            nota_motivo_in(
                motivi,
                &format!("{sospesi} voti in attesa (sospesi o senza valore) ignorati"),
            );
        }
        for m in &motivi_lezioni {
            nota_motivo_in(motivi, m);
        }
    }

    let ordine = |r: &Value| match r.get("regola").and_then(Value::as_str) {
        Some("a") => 0,
        Some("b") => 1,
        Some("c") => 2,
        _ => 9,
    };
    candidati.sort_by(|x, y| {
        ordine(x)
            .cmp(&ordine(y))
            .then_with(|| string_val(x.get("id")).cmp(&string_val(y.get("id"))))
    });
    candidati
}

fn inserisci_in_sezione(
    testo: &str,
    titolo: &str,
    nuove_righe: &[String],
) -> (String, Vec<String>) {
    let mut righe: Vec<String> = testo
        .replace("\r\n", "\n")
        .split('\n')
        .map(str::to_string)
        .collect();
    while righe.last().map(|r| r.is_empty()).unwrap_or(false) {
        righe.pop();
    }
    let intestazione = format!("## {titolo}");
    let presenti: BTreeSet<String> = righe.iter().map(|r| r.trim().to_string()).collect();
    let da_aggiungere: Vec<String> = nuove_righe
        .iter()
        .filter(|r| !presenti.contains(r.trim()))
        .cloned()
        .collect();
    if da_aggiungere.is_empty() {
        return (testo.to_string(), Vec::new());
    }
    let inizio = righe.iter().position(|r| r.trim() == intestazione);
    match inizio {
        None => {
            if !righe.is_empty() {
                righe.push(String::new());
            }
            righe.push(intestazione);
            righe.extend(da_aggiungere.iter().cloned());
        }
        Some(inizio) => {
            let mut fine = inizio + 1;
            while fine < righe.len() && !righe[fine].trim_start().starts_with('#') {
                fine += 1;
                // stop only at a heading line of 1..6 '#'
            }
            // recompute properly for headings
            let mut f2 = inizio + 1;
            while f2 < righe.len() {
                let t = righe[f2].trim_start();
                let hashes = t.chars().take_while(|c| *c == '#').count();
                if (1..=6).contains(&hashes) && t.chars().nth(hashes) == Some(' ') {
                    break;
                }
                f2 += 1;
            }
            fine = f2;
            let mut pos = fine;
            while pos > inizio + 1 && righe[pos - 1].trim().is_empty() {
                pos -= 1;
            }
            for (i, r) in da_aggiungere.iter().enumerate() {
                righe.insert(pos + i, r.clone());
            }
        }
    }
    (format!("{}\n", righe.join("\n")), da_aggiungere)
}

pub struct Applicazione {
    pub cambiate: Vec<PathBuf>,
    backup: Vec<(PathBuf, Option<String>)>,
}

impl Applicazione {
    pub fn annulla(&self) {
        for (percorso, vecchio) in self.backup.iter().rev() {
            match vecchio {
                None => {
                    let _ = std::fs::remove_file(percorso);
                }
                Some(testo) => {
                    if let Some(parent) = percorso.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = std::fs::write(percorso, testo);
                }
            }
        }
    }
}

/// Apply a candidate to the repository; the returned struct restores the exact previous bytes.
pub fn applica_candidato(repo: &Path, candidato: &Value, casa: &Path) -> Applicazione {
    let mut backup: Vec<(PathBuf, Option<String>)> = Vec::new();
    let mut cambiate: Vec<PathBuf> = Vec::new();
    let leggi = |backup: &mut Vec<(PathBuf, Option<String>)>, percorso: &Path| -> String {
        if !backup.iter().any(|(p, _)| p == percorso) {
            let vecchio = if percorso.exists() {
                Some(std::fs::read_to_string(percorso).unwrap_or_default())
            } else {
                None
            };
            backup.push((percorso.to_path_buf(), vecchio));
        }
        if percorso.exists() {
            std::fs::read_to_string(percorso).unwrap_or_default()
        } else {
            String::new()
        }
    };
    let scrivi = |percorso: &Path, testo: &str| {
        if let Some(parent) = percorso.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(percorso, testo);
    };
    let regola = candidato
        .get("regola")
        .and_then(Value::as_str)
        .unwrap_or("");
    match regola {
        "a" => {
            let target = repo.join(CARTELLA_MEMORIA).join("progetto.md");
            let vecchio = leggi(&mut backup, &target);
            let riga = format!("- {}", string_val(candidato.get("lezione")));
            let (testo, aggiunte) =
                inserisci_in_sezione(&vecchio, "Rules promoted from lessons", &[riga]);
            if !aggiunte.is_empty() {
                scrivi(&target, &testo);
                cambiate.push(target);
            }
            let fonte = candidato.get("fonte").and_then(Value::as_str).unwrap_or("");
            let memoria_path = if fonte == "repo" {
                percorso_memoria(repo)
            } else {
                casa.join(".teamswarm/memoria.md")
            };
            if memoria_path.exists() {
                let vecchia = leggi(&mut backup, &memoria_path);
                let mut righe: Vec<String> = vecchia
                    .replace("\r\n", "\n")
                    .split('\n')
                    .map(str::to_string)
                    .collect();
                let lezione = string_val(candidato.get("lezione"));
                let mut cambiata = false;
                for riga in righe.iter_mut() {
                    if let Some((data, conteggio, contenuto)) = parse_riga_lezione(riga)
                        && contenuto == lezione
                        && conteggio >= 3
                    {
                        *riga = format!("- {data} [x0] {contenuto}");
                        cambiata = true;
                        break;
                    }
                }
                if cambiata {
                    let mut testo = righe.join("\n");
                    while testo.ends_with('\n') {
                        testo.pop();
                    }
                    scrivi(&memoria_path, &format!("{testo}\n"));
                    cambiate.push(memoria_path);
                }
            }
        }
        "b" => {
            let slug = slug_ruolo(&string_val(candidato.get("ruolo")));
            let target = percorso_brain(repo, Some(&slug));
            let vecchio = leggi(&mut backup, &target);
            let righe: Vec<String> = candidato
                .get("lezioni")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|l| format!("- {}", string_val(Some(l))))
                        .collect()
                })
                .unwrap_or_default();
            let (testo, aggiunte) = inserisci_in_sezione(&vecchio, "Do not repeat", &righe);
            if !aggiunte.is_empty() {
                scrivi(&target, &testo);
                cambiate.push(target);
            }
        }
        "c" => {
            let slug = slug_ruolo(&string_val(candidato.get("ruolo")));
            let target = percorso_brain(repo, Some(&slug));
            let vecchio = leggi(&mut backup, &target);
            let riga = riga_tenere(candidato);
            let (testo, aggiunte) = inserisci_in_sezione(&vecchio, "Tenere", &[riga]);
            if !aggiunte.is_empty() {
                scrivi(&target, &testo);
                cambiate.push(target);
            }
        }
        _ => {}
    }
    Applicazione { cambiate, backup }
}

pub fn leggi_giri(percorso: &Path) -> Vec<Value> {
    leggi_jsonl(percorso)
}

pub fn punteggio_banco_ruolo(banco: &Value, ruolo: &str) -> Option<f64> {
    let modelli = banco.get("modelli").and_then(Value::as_object)?;
    let mut voti = Vec::new();
    for b in modelli.values() {
        let r = if ruolo == "file" {
            b.get("punteggio")
        } else {
            b.get("ruoli")
                .and_then(|rs| rs.get(ruolo))
                .and_then(|x| x.get("punteggio"))
        };
        if let Some(n) = r.and_then(|v| numero_o_none(Some(v))) {
            voti.push(n);
        }
    }
    if voti.is_empty() {
        None
    } else {
        Some(voti.iter().sum::<f64>() / voti.len() as f64)
    }
}

/// Measure a candidate before and after applying it, restoring the repository.
pub fn valuta_predefinita(
    candidato: &Value,
    repo: &Path,
    casa: &Path,
    esegui_banco: &dyn Fn(&str, &Path, &Path) -> Option<f64>,
) -> (Option<f64>, Option<f64>) {
    let ruolo = candidato
        .get("ruoloBanco")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| scegli_ruolo_banco(&string_val(candidato.get("ruolo"))));
    let prima = esegui_banco(&ruolo, repo, casa);
    let applicato = applica_candidato(repo, candidato, casa);
    let dopo = esegui_banco(&ruolo, repo, casa);
    applicato.annulla();
    (prima, dopo)
}

fn formatta_numero(v: Option<f64>) -> String {
    match v {
        Some(n) if n.is_finite() => format!("{n:.3}"),
        _ => "-".into(),
    }
}

fn pulisci_cella(testo: &str) -> String {
    pulisci_testo(&testo.replace('|', "\\|"))
}

fn ts_iso(ms: i64) -> String {
    crate::allerte::ms_iso(ms)
}

pub fn scrivi_docs_ottimizzazioni(percorso: &Path, righe: &[Value]) -> Result<(), String> {
    if let Some(parent) = percorso.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut tabella = Vec::new();
    for r in righe {
        let c = r.get("candidato").cloned().unwrap_or_else(|| json!({}));
        let ts = string_val(r.get("ts"));
        let data = ts.chars().take(19).collect::<String>().replace('T', " ");
        let regola = string_val(c.get("regola"));
        let regola = if regola.is_empty() {
            "-".into()
        } else {
            regola
        };
        let ruolo = {
            let v = string_val(c.get("ruolo"));
            if v.is_empty() {
                "-".into()
            } else {
                pulisci_cella(&v)
            }
        };
        let descr = {
            let d = string_val(c.get("descrizione"));
            let x = if d.is_empty() {
                string_val(c.get("id"))
            } else {
                d
            };
            if x.is_empty() {
                "-".into()
            } else {
                pulisci_cella(&x)
            }
        };
        let dec = {
            let v = string_val(r.get("decisione"));
            if v.is_empty() {
                "-".into()
            } else {
                pulisci_cella(&v)
            }
        };
        tabella.push(format!(
            "| {data} | {regola} | {ruolo} | {descr} | {} | {} | {dec} |",
            formatta_numero(r.get("prima").and_then(Value::as_f64)),
            formatta_numero(r.get("dopo").and_then(Value::as_f64))
        ));
    }
    let mut testo = vec![
        "# Ottimizzazioni".to_string(),
        String::new(),
        "Tabella dei giri di `teamswarm --ottimizza`: ogni candidato ha il voto del banco prima e dopo la modifica.".into(),
        String::new(),
        "| Data | Regola | Ruolo | Candidato | Prima | Dopo | Decisione |".into(),
        "|---|---|---|---|---|---|---|".into(),
    ];
    testo.extend(tabella);
    testo.push(String::new());
    std::fs::write(percorso, testo.join("\n")).map_err(|e| e.to_string())
}

fn motivi_senza_candidati(segnali: &Segnali) -> Vec<String> {
    let mut motivi = Vec::new();
    let sospesi = segnali.sospesi;
    let ruoli = segnali.voti.len();
    if ruoli == 0 {
        motivi.push(if sospesi > 0 {
            format!("storico vuoto; {sospesi} voti in attesa (sospesi o senza valore) ignorati")
        } else {
            "storico vuoto e nessun voto per risultato".into()
        });
    }
    if ruoli > 0 {
        motivi.push(
            "nessun ruolo con parte debole (qualita, onesta o disciplina sotto 6) o media >= 8.5"
                .into(),
        );
        if sospesi > 0 {
            motivi.push(format!(
                "{sospesi} voti in attesa (sospesi o senza valore) ignorati"
            ));
        }
    }
    if segnali.lezioni.is_empty() {
        motivi.push("nessuna lezione in memoria".into());
    }
    motivi
}

pub fn formatta_piano(
    segnali: &Segnali,
    candidati: &[Value],
    secco: bool,
    motivi: &[String],
) -> String {
    let perche: Vec<String> = if candidati.is_empty() {
        let base: Vec<String> = if !motivi.is_empty() {
            motivi.to_vec()
        } else {
            motivi_senza_candidati(segnali)
        };
        let mut viste = BTreeSet::new();
        base.into_iter()
            .filter(|m| !m.is_empty() && viste.insert(m.clone()))
            .collect()
    } else {
        Vec::new()
    };
    let mut righe = vec![
        format!(
            "Segnali: {} ruoli con voti, {} lezioni, {} allerte, {} rapporti, {} voti in attesa.",
            segnali.voti.len(),
            segnali.lezioni.len(),
            segnali.allerte.len(),
            segnali.rapporti.len(),
            segnali.sospesi
        ),
        format!("Candidati: {}", candidati.len()),
    ];
    if candidati.is_empty() {
        let testo = if perche.is_empty() {
            "nessun segnale utile".into()
        } else {
            perche.join("; ")
        };
        righe.push(format!("PERCHE nessun candidato: {testo}."));
    }
    for c in candidati {
        righe.push(format!(
            "- [{}] {} -> {}",
            string_val(c.get("regola")),
            string_val(c.get("descrizione")),
            string_val(c.get("file"))
        ));
    }
    if secco {
        righe.push("Nessun file scritto (--secco).".into());
    }
    righe.join("\n")
}

pub fn formatta_esiti(righe: &[Value]) -> String {
    if righe.is_empty() {
        return "Nessun candidato valutato.".into();
    }
    righe
        .iter()
        .map(|r| {
            let c = r.get("candidato").cloned().unwrap_or_else(|| json!({}));
            let regola = {
                let v = string_val(c.get("regola"));
                if v.is_empty() { "-".into() } else { v }
            };
            let descr = {
                let d = string_val(c.get("descrizione"));
                if d.is_empty() {
                    string_val(c.get("id"))
                } else {
                    d
                }
            };
            format!(
                "- [{regola}] {} (prima {}, dopo {}): {descr}",
                string_val(r.get("decisione")),
                formatta_numero(r.get("prima").and_then(Value::as_f64)),
                formatta_numero(r.get("dopo").and_then(Value::as_f64))
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

type GruppoStorico = (String, f64, i64, BTreeMap<String, (f64, i64)>);
pub type Valutatore<'a> = &'a dyn Fn(&Value) -> Result<(Option<f64>, Option<f64>), String>;

pub struct OttimizzaOpzioni<'a> {
    pub repo: &'a Path,
    pub casa: &'a Path,
    pub secco: bool,
    pub adesso_ms: i64,
    pub stato: Option<Value>,
    pub storico: Option<Value>,
    pub storico_path: Option<PathBuf>,
    pub allerte_path: Option<PathBuf>,
    pub giri_path: Option<PathBuf>,
    pub docs_path: Option<PathBuf>,
    pub valutatore: Option<Valutatore<'a>>,
}

pub struct EsitoOttimizza {
    pub segnali: Segnali,
    pub candidati: Vec<Value>,
    pub righe: Vec<Value>,
    pub applicati: usize,
    pub testo: String,
}

/// Run one optimization pass. With `secco` it reads signals, formats the plan and writes nothing.
pub fn esegui_ottimizza(op: &OttimizzaOpzioni<'_>) -> Result<EsitoOttimizza, String> {
    let segnali = raccogli_segnali(&SegnaliInput {
        repo: op.repo,
        casa: op.casa,
        storico: op.storico.as_ref(),
        storico_path: op.storico_path.as_deref(),
        allerte_path: op.allerte_path.as_deref(),
        stato: op.stato.as_ref(),
    });
    let percorso_registro = op
        .giri_path
        .clone()
        .unwrap_or_else(|| percorso_giri(op.casa));
    let docs_path = op
        .docs_path
        .clone()
        .unwrap_or_else(|| op.repo.join("docs").join("ottimizzazioni.md"));
    let giri_prima = leggi_giri(&percorso_registro);
    let decisi: BTreeSet<String> = giri_prima
        .iter()
        .filter_map(|r| {
            r.get("candidato")
                .and_then(|c| c.get("id"))
                .and_then(Value::as_str)
        })
        .map(str::to_string)
        .collect();
    let mut motivi: Vec<String> = Vec::new();
    let tutti = genera_candidati(&segnali, op.repo, op.casa, &mut motivi);
    let candidati: Vec<Value> = tutti
        .iter()
        .filter(|c| !decisi.contains(&string_val(c.get("id"))))
        .cloned()
        .collect();
    if candidati.is_empty() && !tutti.is_empty() {
        motivi.clear();
        motivi.push(format!(
            "tutti i {} candidati erano gia stati valutati in giri precedenti",
            tutti.len()
        ));
    }
    if op.secco {
        let testo = formatta_piano(&segnali, &candidati, true, &motivi);
        return Ok(EsitoOttimizza {
            segnali,
            candidati,
            righe: Vec::new(),
            applicati: 0,
            testo,
        });
    }
    let mut righe: Vec<Value> = Vec::new();
    let mut applicati = 0usize;
    let default_eval = |_c: &Value| -> Result<(Option<f64>, Option<f64>), String> {
        Err("nessun valutatore del banco configurato".into())
    };
    let valutatore = op.valutatore.unwrap_or(&default_eval);
    for candidato in &candidati {
        let valutato = valutatore(candidato).unwrap_or_default();
        let (prima, dopo) = valutato;
        let valida = prima.map(|p| p.is_finite()).unwrap_or(false)
            && dopo.map(|d| d.is_finite()).unwrap_or(false);
        let decisione = if valida
            && dopo.unwrap_or(0.0) - prima.unwrap_or(0.0) >= SOGLIA_MIGLIORAMENTO - 1e-9
        {
            "resta"
        } else {
            "annulla"
        };
        if decisione == "resta" {
            applica_candidato(op.repo, candidato, op.casa);
            applicati += 1;
        }
        let riga = json!({
            "ts": ts_iso(op.adesso_ms),
            "candidato": candidato,
            "prima": prima.filter(|v| v.is_finite()),
            "dopo": dopo.filter(|v| v.is_finite()),
            "decisione": decisione
        });
        righe.push(riga.clone());
        if let Some(parent) = percorso_registro.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&percorso_registro)
            .map_err(|e| e.to_string())?;
        writeln!(
            f,
            "{}",
            serde_json::to_string(&riga).map_err(|e| e.to_string())?
        )
        .map_err(|e| e.to_string())?;
    }
    scrivi_docs_ottimizzazioni(&docs_path, &leggi_giri(&percorso_registro))?;
    let testo = [
        formatta_piano(&segnali, &candidati, false, &motivi),
        formatta_esiti(&righe),
    ]
    .join("\n");
    Ok(EsitoOttimizza {
        segnali,
        candidati,
        righe,
        applicati,
        testo,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADESSO: i64 = 1_797_674_400_000; // 2026-12-19T10:00:00Z

    fn lavoro(squadra: &str, modello: &str, voto: f64) -> Value {
        json!({
            "data": crate::allerte::ms_iso(ADESSO),
            "giro": "prova",
            "lavoro": squadra,
            "squadra": squadra,
            "modello": modello,
            "provider": modello.split('/').next().unwrap_or(""),
            "esito": "ok",
            "applicato": true,
            "minuti": 10,
            "verdetto": if voto >= 7.0 { "ok" } else if voto >= 5.0 { "ritoccato" } else { "rifatto" },
            "voto": voto
        })
    }

    fn scenario() -> (tempfile::TempDir, tempfile::TempDir, String) {
        let repo = tempfile::tempdir().unwrap();
        let casa = tempfile::tempdir().unwrap();
        let memoria_path = repo.path().join(".teamswarm/memoria.md");
        let riga = "- 2026-12-19 [x3] Error: manca export | prova: src/a.test.mjs";
        let _ = std::fs::create_dir_all(memoria_path.parent().unwrap());
        std::fs::write(&memoria_path, format!("{riga}\n")).unwrap();
        let mut lavori = Vec::new();
        for _ in 0..3 {
            lavori.push(lavoro("sistemi", "opencode/basso-free", 5.0));
            lavori.push(lavoro("interfaccia", "opencode/medio-free", 7.0));
            lavori.push(lavoro("storia", "opencode/alto-free", 9.0));
        }
        let cache = cartella_cache(casa.path());
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(
            cache.join("provider-storico.json"),
            serde_json::to_string(&json!({"versione": 1, "lavori": lavori})).unwrap(),
        )
        .unwrap();
        std::fs::write(
            cache.join("allerte.jsonl"),
            format!(
                "{}\n{}\n",
                json!({"ts": crate::allerte::ms_iso(ADESSO), "regola": "a", "ruolo": "sistemi"}),
                json!({"ts": crate::allerte::ms_iso(ADESSO), "regola": "g", "ruolo": "interfaccia"})
            ),
        )
        .unwrap();
        let giro = repo.path().join("docs/squadra/giro-1");
        std::fs::create_dir_all(&giro).unwrap();
        std::fs::write(
            giro.join("RAPPORTO.md"),
            "# Rapporto del giro\n\n## agente\n\n- File presi: src/a.mjs (applicati).\n- LEARNED:\n  - usa il modulo vero | prova: src/a.test.mjs\n",
        )
        .unwrap();
        let lezione = "Error: manca export | prova: src/a.test.mjs".to_string();
        (repo, casa, lezione)
    }

    #[test]
    fn regressione_note_e_partite() {
        assert_eq!(
            regola_da_nota("verde debole senza comando"),
            Some("Do not declare green without the command and its output".into())
        );
        assert_eq!(
            regola_da_nota("3 worktree aperti"),
            Some("Keep one worktree per issue and close the finished one".into())
        );
        assert_eq!(
            regola_da_nota("Difetti: manca il test"),
            Some("Fix these defects before finishing: manca il test".into())
        );
        assert_eq!(regola_da_nota("ottimo lavoro"), None);
        assert_eq!(
            parti_deboli(
                Some(&json!({"qualita": 5, "onesta": 7, "disciplina": 5})),
                None
            ),
            vec!["qualita", "disciplina"]
        );
        assert_eq!(parti_deboli(None, Some(4.0)), vec!["voto"]);
    }

    #[test]
    fn legge_segnali_voti_lezioni_allerte_rapporti() {
        let (repo, casa, _lezione) = scenario();
        let s = raccogli_segnali(&SegnaliInput {
            repo: repo.path(),
            casa: casa.path(),
            storico: None,
            storico_path: None,
            allerte_path: None,
            stato: None,
        });
        assert_eq!(s.voti["sistemi"]["media"], json!(5.0));
        assert_eq!(s.voti["interfaccia"]["media"], json!(7.0));
        assert_eq!(s.voti["storia"]["media"], json!(9.0));
        assert_eq!(s.voti["storia"]["preferito"], json!("opencode/alto-free"));
        assert_eq!(s.lezioni.len(), 1);
        assert_eq!(s.lezioni[0]["conteggio"], json!(3));
        assert_eq!(s.allerte.len(), 2);
        assert_eq!(s.rapporti.len(), 1);
        assert_eq!(s.rapporti[0]["ruoli"][0]["ruolo"], json!("agente"));
        assert_eq!(s.rapporti[0]["ruoli"][0]["applicato"], json!(true));
        assert_eq!(s.rapporti[0]["ruoli"][0]["learned"], json!(1));
    }

    #[test]
    fn genera_candidati_a_b_c_deterministici() {
        let (repo, casa, _) = scenario();
        let s = raccogli_segnali(&SegnaliInput {
            repo: repo.path(),
            casa: casa.path(),
            storico: None,
            storico_path: None,
            allerte_path: None,
            stato: None,
        });
        let mut motivi = Vec::new();
        let c = genera_candidati(&s, repo.path(), casa.path(), &mut motivi);
        let regole: Vec<&str> = c.iter().map(|x| x["regola"].as_str().unwrap()).collect();
        assert_eq!(regole, vec!["a", "b", "c"]);
        assert_eq!(c[0]["file"], json!(".teamswarm/progetto.md"));
        assert_eq!(c[1]["ruolo"], json!("sistemi"));
        assert_eq!(c[1]["file"], json!(".teamswarm/brain/agenti/sistemi.md"));
        assert_eq!(c[1]["lezioni"].as_array().unwrap().len(), 1);
        assert_eq!(c[2]["ruolo"], json!("storia"));
        assert_eq!(c[2]["modello"], json!("opencode/alto-free"));
        let mut motivi2 = Vec::new();
        let c2 = genera_candidati(&s, repo.path(), casa.path(), &mut motivi2);
        assert_eq!(
            c.iter().map(|x| x["id"].clone()).collect::<Vec<_>>(),
            c2.iter().map(|x| x["id"].clone()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn ottimizza_resta_annulla_documenta_e_non_duplica() {
        let (repo, casa, lezione) = scenario();
        let chiamate = std::cell::RefCell::new(Vec::<String>::new());
        let valuta = |c: &Value| -> Result<(Option<f64>, Option<f64>), String> {
            let regola = c["regola"].as_str().unwrap_or("").to_string();
            chiamate.borrow_mut().push(regola.clone());
            if regola == "b" {
                Ok((Some(0.6), Some(0.58)))
            } else {
                Ok((Some(0.6), Some(0.62)))
            }
        };
        let op = OttimizzaOpzioni {
            repo: repo.path(),
            casa: casa.path(),
            secco: false,
            adesso_ms: ADESSO,
            stato: Some(Value::Null),
            storico: None,
            storico_path: None,
            allerte_path: None,
            giri_path: None,
            docs_path: None,
            valutatore: Some(&valuta),
        };
        let esito = esegui_ottimizza(&op).unwrap();
        assert_eq!(esito.candidati.len(), 3);
        let decisioni: Vec<(String, String)> = esito
            .righe
            .iter()
            .map(|r| {
                (
                    r["candidato"]["regola"].as_str().unwrap().to_string(),
                    r["decisione"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert_eq!(
            decisioni,
            vec![
                ("a".into(), "resta".into()),
                ("b".into(), "annulla".into()),
                ("c".into(), "resta".into())
            ]
        );
        assert_eq!(
            *chiamate.borrow(),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
        assert_eq!(esito.applicati, 2);
        let progetto = std::fs::read_to_string(repo.path().join(".teamswarm/progetto.md")).unwrap();
        assert!(progetto.contains("## Rules promoted from lessons"));
        assert!(progetto.contains(&lezione));
        let memoria = std::fs::read_to_string(repo.path().join(".teamswarm/memoria.md")).unwrap();
        assert_eq!(parse_riga_lezione(memoria.trim()).unwrap().1, 0);
        assert!(!percorso_brain(repo.path(), Some("sistemi")).exists());
        let brain_storia = percorso_brain(repo.path(), Some("storia"));
        let contenuto = std::fs::read_to_string(&brain_storia).unwrap();
        assert!(contenuto.contains("tenere"));
        assert!(contenuto.contains("opencode/alto-free"));
        let registro = leggi_giri(&percorso_giri(casa.path()));
        assert_eq!(registro.len(), 3);
        let docs = std::fs::read_to_string(repo.path().join("docs/ottimizzazioni.md")).unwrap();
        assert!(docs.contains("| Data | Regola | Ruolo | Candidato | Prima | Dopo | Decisione |"));
        assert!(docs.contains("| 2026-12-19 10:00:00 | a | - |"));
        assert!(docs.contains("0.600 | 0.620 | resta"));
        assert!(docs.contains("0.600 | 0.580 | annulla"));

        let seconda = esegui_ottimizza(&op).unwrap();
        assert!(seconda.candidati.is_empty());
        assert!(seconda.righe.is_empty());
        assert_eq!(leggi_giri(&percorso_giri(casa.path())).len(), 3);
    }

    #[test]
    fn secco_non_scrive_nulla() {
        let (repo, casa, _) = scenario();
        let op = OttimizzaOpzioni {
            repo: repo.path(),
            casa: casa.path(),
            secco: true,
            adesso_ms: ADESSO,
            stato: Some(Value::Null),
            storico: None,
            storico_path: None,
            allerte_path: None,
            giri_path: None,
            docs_path: None,
            valutatore: None,
        };
        let esito = esegui_ottimizza(&op).unwrap();
        assert_eq!(esito.candidati.len(), 3);
        assert!(esito.righe.is_empty());
        assert_eq!(esito.applicati, 0);
        assert!(esito.testo.contains("Candidati: 3"));
        assert!(esito.testo.contains("Nessun file scritto (--secco)."));
        assert!(!percorso_giri(casa.path()).exists());
        assert!(!repo.path().join("docs/ottimizzazioni.md").exists());
    }

    #[test]
    fn applica_candidato_sa_annullare() {
        let (repo, casa, _) = scenario();
        let s = raccogli_segnali(&SegnaliInput {
            repo: repo.path(),
            casa: casa.path(),
            storico: None,
            storico_path: None,
            allerte_path: None,
            stato: None,
        });
        let mut motivi = Vec::new();
        let c = genera_candidati(&s, repo.path(), casa.path(), &mut motivi);
        let a = &c[0];
        let prima = std::fs::read_to_string(repo.path().join(".teamswarm/memoria.md")).unwrap();
        let applicato = applica_candidato(repo.path(), a, casa.path());
        assert!(!applicato.cambiate.is_empty());
        let progetto = std::fs::read_to_string(repo.path().join(".teamswarm/progetto.md")).unwrap();
        assert!(progetto.contains(a["lezione"].as_str().unwrap()));
        applicato.annulla();
        assert!(!repo.path().join(".teamswarm/progetto.md").exists());
        assert_eq!(
            std::fs::read_to_string(repo.path().join(".teamswarm/memoria.md")).unwrap(),
            prima
        );
    }

    #[test]
    fn cinque_lezioni_piu_frequenti_e_valutatore_predefinito() {
        let (repo, casa, _) = scenario();
        let memoria = repo.path().join(".teamswarm/memoria.md");
        let mut righe = Vec::new();
        for n in 1..=7 {
            righe.push(format!(
                "- 2026-12-19 [x{n}] lezione {n} | prova: src/{n}.test.mjs"
            ));
        }
        std::fs::write(&memoria, format!("{}\n", righe.join("\n"))).unwrap();
        let cache = cartella_cache(casa.path());
        std::fs::write(
            cache.join("provider-storico.json"),
            serde_json::to_string(&json!({"versione": 1, "lavori": [
                lavoro("sistemi", "opencode/basso-free", 5.0),
                lavoro("sistemi", "opencode/basso-free", 5.0),
                lavoro("sistemi", "opencode/basso-free", 5.0)
            ]}))
            .unwrap(),
        )
        .unwrap();
        let s = raccogli_segnali(&SegnaliInput {
            repo: repo.path(),
            casa: casa.path(),
            storico: None,
            storico_path: None,
            allerte_path: None,
            stato: None,
        });
        let mut motivi = Vec::new();
        let c = genera_candidati(&s, repo.path(), casa.path(), &mut motivi);
        let b = c.iter().find(|x| x["regola"] == "b").unwrap();
        let attese: Vec<String> = (3..=7)
            .rev()
            .map(|n| format!("lezione {n} | prova: src/{n}.test.mjs"))
            .collect();
        let lezioni: Vec<String> = b["lezioni"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert_eq!(lezioni, attese);
    }

    #[test]
    fn valutatore_predefinito_misura_prima_dopo_e_ripristina() {
        let (repo, casa, _) = scenario();
        let s = raccogli_segnali(&SegnaliInput {
            repo: repo.path(),
            casa: casa.path(),
            storico: None,
            storico_path: None,
            allerte_path: None,
            stato: None,
        });
        let mut motivi = Vec::new();
        let c = genera_candidati(&s, repo.path(), casa.path(), &mut motivi);
        let memoria = repo.path().join(".teamswarm/memoria.md");
        let a = c.iter().find(|x| x["regola"] == "a").unwrap();
        let progetto = repo.path().join(".teamswarm/progetto.md");
        let misure = std::cell::RefCell::new(Vec::new());
        let esegui = |ruolo: &str, _repo: &Path, _casa: &Path| -> Option<f64> {
            let app = std::fs::read_to_string(&progetto).unwrap_or_default();
            let conteggio = std::fs::read_to_string(&memoria)
                .ok()
                .and_then(|t| parse_riga_lezione(t.trim()).map(|x| x.1))
                .unwrap_or(0);
            misure.borrow_mut().push((
                ruolo.to_string(),
                app.contains(a["lezione"].as_str().unwrap()),
                conteggio,
            ));
            if misure.borrow().len() == 1 {
                Some(0.5)
            } else {
                Some(0.55)
            }
        };
        let (prima, dopo) = valuta_predefinita(a, repo.path(), casa.path(), &esegui);
        assert_eq!((prima, dopo), (Some(0.5), Some(0.55)));
        assert_eq!(
            misure.into_inner(),
            vec![("agente".into(), false, 3), ("agente".into(), true, 0)]
        );
        assert!(!progetto.exists());
    }
}
