//! Automatic alerts for Ciro and the coordinator: one JSON line in
//! allerte.jsonl, deduplicated while open, at most one notification per agent
//! every 10 minutes, plus unanswered shared-message reminders.
//! Ported from `allerte.mjs` and the parts of `messaggi.mjs` it needs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::model::{format_iso, parse_iso};

pub const NOME_FILE_ALLERTE: &str = "allerte.jsonl";
pub const NOME_FILE_NOTIFICHE_PC: &str = "notifiche-pc.jsonl";
pub const NOME_FILE_STATO_ALLERTE: &str = "allerte-stato.json";
pub const MINUTI_NOTIFICA_PER_AGENTE: i64 = 10;
pub const MINUTI_VOTO_BASSO_LETTURE: i64 = 2;
pub const SOGLIA_VOTO_BASSO: f64 = 6.0;
pub const MINUTI_FERMO_COMPITO: f64 = 10.0;
pub const MINUTI_SENZA_PROGRESSO: f64 = 90.0;

fn testo(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn numero(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        Some(Value::Bool(true)) => 1.0,
        _ => 0.0,
    }
}

fn numero_o_none(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

fn booleano(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
        Some(Value::String(s)) => !s.is_empty(),
        _ => false,
    }
}

fn fmt_num(x: f64) -> String {
    if x.fract() == 0.0 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

pub fn ms_iso(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let base = format_iso(secs);
    if let Some(stem) = base.strip_suffix('Z') {
        format!("{stem}.{millis:03}Z")
    } else {
        base
    }
}

pub fn ora_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// Parse `+0100` (bacheca-scrivi), `+01:00` and ISO timestamps into epoch ms.
pub fn istante_ms(ts: &str) -> Option<i64> {
    let s = ts.trim();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let base = model_base_secs(s)?;
    let tail = if let Some(rest) = s.strip_suffix('Z') {
        let _ = rest;
        Some(0i64)
    } else if bytes.len() >= 5 {
        let t = &s[s.len() - 5..];
        let sign = match t.as_bytes()[0] {
            b'+' => Some(1i64),
            b'-' => Some(-1i64),
            _ => None,
        };
        sign.and_then(|sign| {
            let hh: i64 = t.get(1..3)?.parse().ok()?;
            let mm: i64 = t.get(3..5)?.parse().ok()?;
            Some(sign * (hh * 3600 + mm * 60))
        })
    } else {
        None
    };
    if bytes.len() >= 6 {
        let t = &s[s.len() - 6..];
        if (t.starts_with('+') || t.starts_with('-')) && t.as_bytes()[3] == b':' {
            let sign = if t.starts_with('+') { 1i64 } else { -1i64 };
            let hh: i64 = t.get(1..3)?.parse().ok()?;
            let mm: i64 = t.get(4..6)?.parse().ok()?;
            return Some((base - sign * (hh * 3600 + mm * 60)) * 1000);
        }
    }
    let offset = tail.unwrap_or(0);
    let ms = f64::from(0) as i64 + (base - offset) * 1000;
    Some(ms)
}

fn model_base_secs(s: &str) -> Option<i64> {
    if s.len() < 19 {
        return None;
    }
    parse_iso(s)
}

pub fn stato_allerte_vuoto() -> Value {
    json!({
        "votiBassi": {},
        "aperte": {},
        "inAttesa": {},
        "ultimaNotifica": {},
        "messaggi": { "ripetuti": {} }
    })
}

fn mappa_copia(v: Option<&Value>) -> Map<String, Value> {
    match v {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    }
}

pub fn normalizza_stato_allerte(valore: &Value) -> Value {
    let Some(obj) = valore.as_object() else {
        return stato_allerte_vuoto();
    };
    let ripetuti = obj
        .get("messaggi")
        .and_then(Value::as_object)
        .map(|m| mappa_copia(m.get("ripetuti")))
        .unwrap_or_default();
    let mut out = Map::new();
    out.insert(
        "votiBassi".into(),
        Value::Object(mappa_copia(obj.get("votiBassi"))),
    );
    out.insert(
        "aperte".into(),
        Value::Object(mappa_copia(obj.get("aperte"))),
    );
    out.insert(
        "inAttesa".into(),
        Value::Object(mappa_copia(obj.get("inAttesa"))),
    );
    out.insert(
        "ultimaNotifica".into(),
        Value::Object(mappa_copia(obj.get("ultimaNotifica"))),
    );
    out.insert(
        "messaggi".into(),
        json!({ "ripetuti": Value::Object(ripetuti) }),
    );
    Value::Object(out)
}

pub fn percorso_allerte(cartella: &Path) -> PathBuf {
    cartella.join(NOME_FILE_ALLERTE)
}

pub fn leggi_stato_allerte(percorso: &Path) -> Value {
    match std::fs::read_to_string(percorso)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    {
        Some(v) => normalizza_stato_allerte(&v),
        None => stato_allerte_vuoto(),
    }
}

fn scrivi_atomico(percorso: &Path, testo: &str) -> Result<(), String> {
    if let Some(parent) = percorso.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let nome = percorso
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let mut tmp = percorso.to_path_buf();
    let rand = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    tmp.set_file_name(format!("{nome}.{}.{rand}.tmp", std::process::id()));
    std::fs::write(&tmp, testo).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, percorso).map_err(|e| e.to_string())
}

pub fn scrivi_stato_allerte(percorso: &Path, stato: &Value) -> Result<(), String> {
    let normalizzato = normalizza_stato_allerte(stato);
    let text = serde_json::to_string_pretty(&normalizzato).map_err(|e| e.to_string())?;
    scrivi_atomico(percorso, &format!("{text}\n"))
}

fn voto_da_valore(v: Option<&Value>) -> Value {
    match v {
        Some(Value::Null) | None => Value::Null,
        Some(other) => numero_o_none(Some(other))
            .map(|n| json!(n))
            .unwrap_or(Value::Null),
    }
}

pub fn leggi_allerte(percorso: &Path, limite: Option<usize>) -> Vec<Value> {
    let Ok(contenuto) = std::fs::read_to_string(percorso) else {
        return Vec::new();
    };
    let mut righe = Vec::new();
    for riga in contenuto.lines() {
        if riga.trim().is_empty() {
            continue;
        }
        let Ok(letto) = serde_json::from_str::<Value>(riga) else {
            continue;
        };
        if !letto.is_object() {
            continue;
        }
        righe.push(json!({
            "ts": testo(letto.get("ts")),
            "livello": testo(letto.get("livello")),
            "agente": testo(letto.get("agente")),
            "motivo": testo(letto.get("motivo")),
            "voto": voto_da_valore(letto.get("voto"))
        }));
    }
    if let Some(n) = limite.filter(|n| *n > 0)
        && righe.len() > n
    {
        righe = righe.split_off(righe.len() - n);
    }
    righe
}

pub fn aggiungi_allerta(percorso: &Path, row: &Value) -> Result<Value, String> {
    if let Some(parent) = percorso.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let riga = json!({
        "ts": row.get("ts").cloned().unwrap_or(Value::String(String::new())),
        "livello": row.get("livello").cloned().unwrap_or(Value::String(String::new())),
        "agente": row.get("agente").cloned().unwrap_or(Value::String(String::new())),
        "motivo": row.get("motivo").cloned().unwrap_or(Value::String(String::new())),
        "voto": voto_da_valore(row.get("voto"))
    });
    let linea = serde_json::to_string(&riga).map_err(|e| e.to_string())?;
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(percorso)
        .map_err(|e| e.to_string())?;
    writeln!(f, "{linea}").map_err(|e| e.to_string())?;
    Ok(riga)
}

pub fn formatta_riga_allerta(row: &Value) -> String {
    format!(
        "ALLERTA [{}] {}: {}",
        testo(row.get("livello")),
        testo(row.get("agente")),
        testo(row.get("motivo"))
    )
}

/// Put the alert line at the top of a noticeboard file, keeping previous
/// ALLERTA lines first (newest on top).
pub fn prependi_allerta_bacheca(percorso: &Path, row: &Value) -> Result<String, String> {
    let nuova = formatta_riga_allerta(row);
    let mut precedenti: Vec<String> = Vec::new();
    let mut resto: Vec<String> = Vec::new();
    if let Ok(testo) = std::fs::read_to_string(percorso) {
        for l in testo.split('\n') {
            if l.starts_with("ALLERTA") {
                precedenti.push(l.to_string());
            } else {
                resto.push(l.to_string());
            }
        }
        while resto.first().map(|l| l.trim().is_empty()).unwrap_or(false) {
            resto.remove(0);
        }
        while resto.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
            resto.pop();
        }
    }
    let mut viste = BTreeSet::new();
    let altre: Vec<String> = precedenti
        .into_iter()
        .filter(|l| l != &nuova && viste.insert(l.clone()))
        .collect();
    let mut parti: Vec<String> = vec![nuova.clone()];
    parti.extend(altre);
    if !resto.is_empty() {
        parti.push(resto.join("\n"));
    }
    scrivi_atomico(percorso, &format!("{}\n", parti.join("\n")))?;
    Ok(nuova)
}

pub fn aggiungi_notifica_pc(percorso: &Path, row: &Value) -> Result<Value, String> {
    if let Some(parent) = percorso.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut ultimo: i64 = 0;
    if let Ok(testo) = std::fs::read_to_string(percorso) {
        for riga in testo.lines() {
            if riga.trim().is_empty() {
                continue;
            }
            if let Ok(letto) = serde_json::from_str::<Value>(riga)
                && let Some(id) = numero_o_none(letto.get("id"))
            {
                let id = id as i64;
                if id > ultimo {
                    ultimo = id;
                }
            }
        }
    }
    let evento = json!({
        "id": ultimo + 1,
        "ts": row.get("ts").cloned().unwrap_or(Value::Null),
        "livello": row.get("livello").cloned().unwrap_or(Value::Null),
        "agente": row.get("agente").cloned().unwrap_or(Value::Null),
        "motivo": row.get("motivo").cloned().unwrap_or(Value::Null)
    });
    let linea = serde_json::to_string(&evento).map_err(|e| e.to_string())?;
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(percorso)
        .map_err(|e| e.to_string())?;
    writeln!(f, "{linea}").map_err(|e| e.to_string())?;
    Ok(evento)
}

fn senza_ansi(testo: &str) -> String {
    let chars: Vec<char> = testo.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\u{1b}' && i + 1 < chars.len() && chars[i + 1] == '[' {
            let mut j = i + 2;
            while j < chars.len() && (chars[j].is_ascii_digit() || chars[j] == ';') {
                j += 1;
            }
            if j < chars.len() && chars[j] == 'm' {
                i = j + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn contiene_ignore_case(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(&needle.to_lowercase())
}

/// Latest gate log (legacy gate-*-run.log or gate-remoto/<id>/gate.log) with its state.
pub fn leggi_ultimo_cancello_allerta(cartella_gate: &Path) -> Value {
    let mut candidati: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    let mut considera = |percorso: PathBuf, nome: String| {
        if let Ok(meta) = std::fs::metadata(&percorso)
            && meta.is_file()
        {
            let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
            candidati.push((mtime, nome, percorso));
        }
    };
    if let Ok(entries) = std::fs::read_dir(cartella_gate) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("gate-") && name.ends_with("-run.log") {
                considera(e.path(), name);
            }
        }
    }
    let base = cartella_gate.join("gate-remoto");
    if let Ok(entries) = std::fs::read_dir(&base) {
        for e in entries.flatten() {
            if e.path().is_dir() {
                let name = e.file_name().to_string_lossy().to_string();
                considera(e.path().join("gate.log"), format!("{name}/gate.log"));
            }
        }
    }
    if candidati.is_empty() {
        return json!({"stato": "assente", "nome": "", "ultimaRiga": "", "quando": null});
    }
    candidati.sort_by_key(|a| std::cmp::Reverse(a.0));
    let (mtime, nome, percorso) = candidati.remove(0);
    let mut testo = std::fs::read_to_string(&percorso).unwrap_or_default();
    if testo.len() > 32768 {
        let mut start = testo.len() - 32768;
        while start < testo.len() && !testo.is_char_boundary(start) {
            start += 1;
        }
        testo = testo[start..].to_string();
    }
    let pulito = senza_ansi(&testo);
    let righe: Vec<&str> = pulito
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let ultima: String = righe
        .last()
        .copied()
        .unwrap_or("")
        .chars()
        .take(200)
        .collect();
    let stato = if contiene_ignore_case(&testo, "gate ok") {
        "ok"
    } else if contiene_ignore_case(&testo, "gate rosso") {
        "rosso"
    } else if contiene_ignore_case(&testo, "in corso") {
        "in-corso"
    } else {
        "sconosciuto"
    };
    let ms = mtime
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default();
    json!({
        "stato": stato,
        "nome": nome,
        "ultimaRiga": ultima,
        "quando": ms_iso(ms)
    })
}

fn voto_numerico(candidato: &Value, voti: Option<&Value>) -> Option<f64> {
    if let Some(v) = numero_o_none(candidato.get("voto")) {
        return Some(v);
    }
    let voti = voti?;
    let nome = testo(candidato.get("nome"));
    let address = testo(candidato.get("address"));
    let da_lista = if let Some(lista) = voti.as_array() {
        lista.iter().find(|v| {
            let vn = testo(v.get("nome"));
            let va = testo(v.get("address"));
            (!nome.is_empty() && vn == nome) || (!address.is_empty() && va == address)
        })
    } else {
        let obj = voti.as_object()?;
        obj.get(&nome).or_else(|| obj.get(&address))
    }?;
    let valore = if da_lista.is_object() {
        numero_o_none(da_lista.get("voto")).or_else(|| numero_o_none(da_lista.get("valore")))
    } else {
        numero_o_none(Some(da_lista))
    };
    valore.filter(|v| v.is_finite())
}

pub fn richiede_risposta(testo_msg: &str) -> bool {
    let s = testo_msg.trim();
    if s.is_empty() {
        return false;
    }
    s.ends_with('?') || s.to_lowercase().contains("rispondi") || s.to_lowercase().contains("dimmi")
}

fn messaggi_senza_risposta(messaggi: &[Value], adesso_ms: i64) -> Vec<(Value, i64)> {
    let mut out = Vec::new();
    for m in messaggi {
        let reply = m.get("inRispostaA").or_else(|| m.get("in_risposta_a"));
        if reply.is_some_and(|v| !v.is_null()) {
            continue;
        }
        let a = testo(m.get("a"));
        if a.is_empty() || a == "tutti" {
            continue;
        }
        let body = testo(m.get("testo"));
        if !richiede_risposta(&body) {
            continue;
        }
        let id = numero(m.get("id")) as i64;
        let da = testo(m.get("da"));
        let ha_risposta = messaggi.iter().any(|other| {
            let parent = other
                .get("inRispostaA")
                .or_else(|| other.get("in_risposta_a"))
                .map(|v| numero(Some(v)) as i64);
            parent == Some(id)
                && numero(other.get("id")) as i64 != id
                && testo(other.get("da")) != da
        });
        if ha_risposta {
            continue;
        }
        let Some(ts_ms) = istante_ms(&testo(m.get("ts"))) else {
            continue;
        };
        let minuti = (adesso_ms - ts_ms).div_euclid(60_000);
        if minuti < 0 {
            continue;
        }
        out.push((m.clone(), minuti));
    }
    out
}

pub struct ValutaInput<'a> {
    pub candidati: &'a [Value],
    pub voti: Option<&'a Value>,
    pub stato: &'a Value,
    pub adesso_ms: i64,
    pub cancello: Option<&'a Value>,
    pub messaggi: &'a [Value],
    pub agenti_finiti: &'a [String],
    pub agenti_chiusi: &'a [String],
    pub notifica_ogni_minuti: i64,
}

pub struct ValutaOutput {
    pub allerte: Vec<Value>,
    pub ripetizioni: Vec<Value>,
    pub stato: Value,
}

pub fn valuta_allerte(inp: &ValutaInput<'_>) -> ValutaOutput {
    let adesso_ms = inp.adesso_ms;
    let iso = ms_iso(adesso_ms);
    let mut nuovo = normalizza_stato_allerte(inp.stato);
    let mut condizioni: BTreeMap<String, Value> = BTreeMap::new();
    let mut ripetizioni: Vec<Value> = Vec::new();
    let mut non_attivi: BTreeSet<String> = BTreeSet::new();
    for v in inp.agenti_finiti.iter().chain(inp.agenti_chiusi.iter()) {
        let l = v.trim().to_lowercase();
        if !l.is_empty() {
            non_attivi.insert(l);
        }
    }
    fn candidato_non_attivo(c: &Value, non: &BTreeSet<String>) -> bool {
        if booleano(c.get("finito")) || booleano(c.get("chiuso")) {
            return true;
        }
        let stato = testo(c.get("stato")).trim().to_lowercase();
        if ["finito", "finished", "chiuso", "closed"].contains(&stato.as_str()) {
            return true;
        }
        let nome = testo(c.get("nome")).trim().to_lowercase();
        let address = testo(c.get("address")).trim().to_lowercase();
        non.contains(&nome) || non.contains(&address)
    }
    for c in inp.candidati {
        if !candidato_non_attivo(c, &non_attivi) {
            continue;
        }
        for v in [testo(c.get("nome")), testo(c.get("address"))] {
            if !v.trim().is_empty() {
                non_attivi.insert(v.trim().to_lowercase());
            }
        }
    }

    // Low-vote streak.
    let mut nomi_visti: BTreeSet<String> = BTreeSet::new();
    let voti_bassi_snapshot = nuovo
        .get("votiBassi")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for c in inp.candidati {
        let nome = testo(c.get("nome")).trim().to_string();
        if nome.is_empty() || candidato_non_attivo(c, &non_attivi) {
            continue;
        }
        nomi_visti.insert(nome.clone());
        let voto = voto_numerico(c, inp.voti);
        if let Some(voto) = voto.filter(|v| *v < SOGLIA_VOTO_BASSO) {
            let prec = voti_bassi_snapshot.get(&nome);
            let letture = numero(prec.and_then(|p| p.get("letture"))) as i64 + 1;
            if let Some(map) = nuovo.get_mut("votiBassi").and_then(Value::as_object_mut) {
                map.insert(
                    nome.clone(),
                    json!({"letture": letture, "ultimo": adesso_ms, "voto": voto}),
                );
            }
            if letture >= MINUTI_VOTO_BASSO_LETTURE {
                condizioni.insert(
                    format!("voto-basso|{nome}"),
                    json!({
                        "tipo": "voto-basso",
                        "chiave": format!("voto-basso|{nome}"),
                        "livello": "rosso",
                        "agente": nome,
                        "motivo": format!("voto {:.1}/10 per {letture} letture", voto),
                        "voto": voto
                    }),
                );
            }
        } else if let Some(map) = nuovo.get_mut("votiBassi").and_then(Value::as_object_mut) {
            map.remove(&nome);
        }
    }
    if let Some(map) = nuovo.get_mut("votiBassi").and_then(Value::as_object_mut) {
        let da_togliere: Vec<String> = map
            .keys()
            .filter(|k| !nomi_visti.contains(*k))
            .cloned()
            .collect();
        for k in da_togliere {
            map.remove(&k);
        }
    }

    for c in inp.candidati {
        let nome = testo(c.get("nome")).trim().to_string();
        if nome.is_empty() || candidato_non_attivo(c, &non_attivi) {
            continue;
        }
        let voto = voto_numerico(c, inp.voti);
        let minuti_fermo = numero(c.get("minutiFermo"));
        if !booleano(c.get("attesa"))
            && booleano(c.get("haCompito"))
            && minuti_fermo > MINUTI_FERMO_COMPITO
        {
            condizioni.insert(
                format!("fermo-compito|{nome}"),
                json!({
                    "tipo": "fermo-compito",
                    "chiave": format!("fermo-compito|{nome}"),
                    "livello": "rosso",
                    "agente": nome,
                    "motivo": format!("fermo da {} min con compito aperto", fmt_num(minuti_fermo)),
                    "voto": voto
                }),
            );
        }
        let minuti_senza = numero(c.get("minutiSenzaProgresso"));
        if booleano(c.get("working"))
            && !booleano(c.get("attesa"))
            && !booleano(c.get("haPr"))
            && minuti_senza > MINUTI_SENZA_PROGRESSO
        {
            condizioni.insert(
                format!("senza-progresso|{nome}"),
                json!({
                    "tipo": "senza-progresso",
                    "chiave": format!("senza-progresso|{nome}"),
                    "livello": "giallo",
                    "agente": nome,
                    "motivo": format!("nessuna PR o commit da {} min", fmt_num(minuti_senza)),
                    "voto": voto
                }),
            );
        }
    }

    if let Some(cancello) = inp.cancello
        && testo(cancello.get("stato")) == "rosso"
    {
        let nome = testo(cancello.get("nome"));
        let quando = testo(cancello.get("quando"));
        let ultima = testo(cancello.get("ultimaRiga"));
        let reference = format!(
            "{nome}|{}",
            if !quando.is_empty() {
                quando
            } else {
                ultima.clone()
            }
        );
        let mut motivo = String::from("GATE ROSSO");
        if !nome.is_empty() {
            motivo.push_str(&format!(" {nome}"));
        }
        if !ultima.is_empty() {
            motivo.push_str(&format!(": {ultima}"));
        }
        condizioni.insert(
            "gate-rosso".into(),
            json!({
                "tipo": "gate-rosso",
                "chiave": "gate-rosso",
                "ref": reference,
                "livello": "rosso",
                "agente": "gate",
                "motivo": motivo,
                "voto": null
            }),
        );
    }

    let senza_risposta: Vec<(Value, i64)> = messaggi_senza_risposta(inp.messaggi, adesso_ms)
        .into_iter()
        .filter(|(m, _)| !non_attivi.contains(&testo(m.get("a")).trim().to_lowercase()))
        .collect();
    let mut vivi: BTreeSet<String> = BTreeSet::new();
    let ripetuti_snapshot = nuovo
        .get("messaggi")
        .and_then(|m| m.get("ripetuti"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (m, minuti) in senza_risposta {
        let id = testo(m.get("id"));
        vivi.insert(id.clone());
        if minuti < 10 {
            continue;
        }
        let gia = numero(ripetuti_snapshot.get(&id)) as i64;
        if gia == 0 {
            if let Some(map) = nuovo
                .get_mut("messaggi")
                .and_then(|v| v.get_mut("ripetuti"))
                .and_then(Value::as_object_mut)
            {
                map.insert(id.clone(), json!(adesso_ms));
            }
            let da = testo(m.get("da"));
            let a = testo(m.get("a"));
            let body = testo(m.get("testo"));
            ripetizioni.push(json!({
                "id": m.get("id").cloned().unwrap_or(Value::Null),
                "da": da,
                "a": a,
                "address": a,
                "testo": format!("[bacheca da {da} #{id}] (nessuna risposta dopo 10 min) {body}"),
                "row": m
            }));
        } else if adesso_ms - gia >= 10 * 60_000 {
            let da = testo(m.get("da"));
            condizioni.insert(
                format!("messaggio-{id}"),
                json!({
                    "tipo": "messaggio",
                    "chiave": format!("messaggio-{id}"),
                    "livello": "giallo",
                    "agente": testo(m.get("a")),
                    "motivo": format!("messaggio #{id} di {da} senza risposta da {minuti} min"),
                    "voto": null
                }),
            );
        }
    }
    if let Some(map) = nuovo
        .get_mut("messaggi")
        .and_then(|v| v.get_mut("ripetuti"))
        .and_then(Value::as_object_mut)
    {
        let da_togliere: Vec<String> = map.keys().filter(|k| !vivi.contains(*k)).cloned().collect();
        for k in da_togliere {
            map.remove(&k);
        }
    }

    // Reconcile active conditions with open alerts.
    let aperte_snapshot = nuovo
        .get("aperte")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut da_rimuovere = Vec::new();
    for (chiave, aperta) in &aperte_snapshot {
        match condizioni.get(chiave) {
            None => da_rimuovere.push(chiave.clone()),
            Some(corrente) => {
                let ref_a = testo(aperta.get("ref"));
                let ref_c = testo(corrente.get("ref"));
                if !ref_a.is_empty() && !ref_c.is_empty() && ref_a != ref_c {
                    da_rimuovere.push(chiave.clone());
                } else {
                    let mut aggiornata = aperta.clone();
                    if let Some(obj) = aggiornata.as_object_mut() {
                        obj.insert(
                            "livello".into(),
                            corrente.get("livello").cloned().unwrap_or(Value::Null),
                        );
                        obj.insert(
                            "motivo".into(),
                            corrente.get("motivo").cloned().unwrap_or(Value::Null),
                        );
                        obj.insert(
                            "voto".into(),
                            corrente.get("voto").cloned().unwrap_or(Value::Null),
                        );
                    }
                    if let Some(map) = nuovo.get_mut("aperte").and_then(Value::as_object_mut) {
                        map.insert(chiave.clone(), aggiornata);
                    }
                }
            }
        }
    }
    if let Some(map) = nuovo.get_mut("aperte").and_then(Value::as_object_mut) {
        for k in da_rimuovere {
            map.remove(&k);
        }
    }

    let mut da_notificare: Vec<(String, Value)> = Vec::new();
    let aperte_ora: BTreeSet<String> = nuovo
        .get("aperte")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    for (chiave, cond) in &condizioni {
        if !aperte_ora.contains(chiave) && !da_notificare.iter().any(|(k, _)| k == chiave) {
            da_notificare.push((chiave.clone(), cond.clone()));
        }
    }
    let in_attesa_snapshot: Vec<String> = nuovo
        .get("inAttesa")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    for chiave in in_attesa_snapshot {
        if !condizioni.contains_key(&chiave) {
            if let Some(map) = nuovo.get_mut("inAttesa").and_then(Value::as_object_mut) {
                map.remove(&chiave);
            }
            continue;
        }
        if !aperte_ora.contains(&chiave)
            && !da_notificare.iter().any(|(k, _)| k == &chiave)
            && let Some(cond) = condizioni.get(&chiave)
        {
            da_notificare.push((chiave.clone(), cond.clone()));
        }
    }
    da_notificare.sort_by(|a, b| a.0.cmp(&b.0));

    let mut allerte = Vec::new();
    for (chiave, cond) in da_notificare {
        let agente = testo(cond.get("agente"));
        let ultima = nuovo
            .get("ultimaNotifica")
            .and_then(|m| m.get(&agente))
            .map(|v| numero(Some(v)) as i64)
            .unwrap_or(0);
        if ultima != 0 && adesso_ms - ultima < inp.notifica_ogni_minuti * 60_000 {
            let mut in_attesa = cond.clone();
            if let Some(obj) = in_attesa.as_object_mut() {
                obj.insert("visto".into(), json!(adesso_ms));
            }
            if let Some(map) = nuovo.get_mut("inAttesa").and_then(Value::as_object_mut) {
                map.insert(chiave.clone(), in_attesa);
            }
            continue;
        }
        let row = json!({
            "ts": iso,
            "livello": cond.get("livello").cloned().unwrap_or(Value::Null),
            "agente": cond.get("agente").cloned().unwrap_or(Value::Null),
            "motivo": cond.get("motivo").cloned().unwrap_or(Value::Null),
            "voto": voto_da_valore(cond.get("voto"))
        });
        let mut aperta = cond.clone();
        if let Some(obj) = aperta.as_object_mut() {
            obj.insert("ts".into(), json!(iso));
            obj.insert("motivo".into(), row["motivo"].clone());
            obj.insert("livello".into(), row["livello"].clone());
            obj.insert("voto".into(), row["voto"].clone());
            obj.insert("notificata".into(), json!(iso));
        }
        if let Some(map) = nuovo.get_mut("aperte").and_then(Value::as_object_mut) {
            map.insert(chiave.clone(), aperta);
        }
        if let Some(map) = nuovo
            .get_mut("ultimaNotifica")
            .and_then(Value::as_object_mut)
        {
            map.insert(agente, json!(adesso_ms));
        }
        if let Some(map) = nuovo.get_mut("inAttesa").and_then(Value::as_object_mut) {
            map.remove(&chiave);
        }
        let mut allerta = row;
        if let Some(obj) = allerta.as_object_mut() {
            obj.insert("chiave".into(), json!(chiave));
            obj.insert(
                "tipo".into(),
                cond.get("tipo").cloned().unwrap_or(Value::Null),
            );
        }
        allerte.push(allerta);
    }

    ValutaOutput {
        allerte,
        ripetizioni,
        stato: nuovo,
    }
}

/// Open alerts as a plain list for --stato-json and the bar.
pub fn allerte_aperte(stato_allerte: &Value) -> Vec<Value> {
    let stato = normalizza_stato_allerte(stato_allerte);
    let mut out: Vec<Value> = stato
        .get("aperte")
        .and_then(Value::as_object)
        .map(|m| {
            m.values()
                .map(|a| {
                    json!({
                        "ts": testo(a.get("ts")),
                        "livello": testo(a.get("livello")),
                        "agente": testo(a.get("agente")),
                        "motivo": testo(a.get("motivo")),
                        "voto": voto_da_valore(a.get("voto"))
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|x| std::cmp::Reverse(testo(x.get("ts"))));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BASE: i64 = 1_797_674_400_000; // 2026-12-19T10:00:00Z

    fn piu(minuti: i64) -> i64 {
        BASE + minuti * 60_000
    }

    fn input(adesso: i64) -> ValutaInput<'static> {
        ValutaInput {
            candidati: &[],
            voti: None,
            stato: &Value::Null,
            adesso_ms: adesso,
            cancello: None,
            messaggi: &[],
            agenti_finiti: &[],
            agenti_chiusi: &[],
            notifica_ogni_minuti: MINUTI_NOTIFICA_PER_AGENTE,
        }
    }

    #[test]
    fn voto_basso_due_letture_dedup_e_reset() {
        let c = vec![json!({"nome": "w1", "voto": 4.2})];
        let mut inp = input(BASE);
        inp.candidati = &c;
        let r1 = valuta_allerte(&inp);
        assert!(r1.allerte.is_empty());
        assert_eq!(r1.stato["votiBassi"]["w1"]["letture"], json!(1));
        let mut inp2 = input(piu(1));
        inp2.candidati = &c;
        inp2.stato = &r1.stato;
        let r2 = valuta_allerte(&inp2);
        assert_eq!(r2.allerte.len(), 1);
        assert_eq!(r2.allerte[0]["livello"], json!("rosso"));
        assert_eq!(r2.allerte[0]["voto"], json!(4.2));
        assert!(
            r2.allerte[0]["motivo"]
                .as_str()
                .unwrap()
                .contains("voto 4.2/10 per 2 letture")
        );
        let mut inp3 = input(piu(2));
        inp3.candidati = &c;
        inp3.stato = &r2.stato;
        let r3 = valuta_allerte(&inp3);
        assert!(r3.allerte.is_empty());
        assert!(r3.stato["aperte"].get("voto-basso|w1").is_some());
        let c8 = vec![json!({"nome": "w1", "voto": 8})];
        let mut inp4 = input(piu(3));
        inp4.candidati = &c8;
        inp4.stato = &r3.stato;
        let r4 = valuta_allerte(&inp4);
        assert!(r4.stato["votiBassi"].get("w1").is_none());
        assert!(r4.stato["aperte"].get("voto-basso|w1").is_none());
        let mut inp5 = input(piu(20));
        inp5.candidati = &c;
        inp5.stato = &r4.stato;
        let r5 = valuta_allerte(&inp5);
        assert!(r5.allerte.is_empty());
        let mut inp6 = input(piu(21));
        inp6.candidati = &c;
        inp6.stato = &r5.stato;
        let r6 = valuta_allerte(&inp6);
        assert_eq!(r6.allerte.len(), 1);
    }

    #[test]
    fn fermo_e_senza_progresso_soglie() {
        let fermo = vec![
            json!({"nome": "w1", "attesa": false, "haCompito": true, "minutiFermo": 11, "voto": null}),
        ];
        let mut inp = input(BASE);
        inp.candidati = &fermo;
        let r = valuta_allerte(&inp);
        assert_eq!(r.allerte.len(), 1);
        assert_eq!(r.allerte[0]["livello"], json!("rosso"));
        assert!(
            r.allerte[0]["motivo"]
                .as_str()
                .unwrap()
                .contains("fermo da 11 min con compito aperto")
        );
        for mut c in [
            json!({"nome":"w1","attesa":true,"haCompito":true,"minutiFermo":11}),
            json!({"nome":"w1","attesa":false,"haCompito":false,"minutiFermo":11}),
            json!({"nome":"w1","attesa":false,"haCompito":true,"minutiFermo":10}),
        ] {
            let v = vec![c.take()];
            let mut i = input(BASE);
            i.candidati = &v;
            assert!(valuta_allerte(&i).allerte.is_empty());
        }
        let work = vec![
            json!({"nome": "w2", "working": true, "attesa": false, "haPr": false, "minutiSenzaProgresso": 91, "voto": 7}),
        ];
        let mut inp = input(BASE);
        inp.candidati = &work;
        let r = valuta_allerte(&inp);
        assert_eq!(r.allerte.len(), 1);
        assert_eq!(r.allerte[0]["livello"], json!("giallo"));
        assert!(
            r.allerte[0]["motivo"]
                .as_str()
                .unwrap()
                .contains("nessuna PR o commit da 91 min")
        );
        for mut c in [
            json!({"nome":"w2","working":true,"attesa":false,"haPr":true,"minutiSenzaProgresso":91}),
            json!({"nome":"w2","working":true,"attesa":true,"haPr":false,"minutiSenzaProgresso":91}),
            json!({"nome":"w2","working":true,"attesa":false,"haPr":false,"minutiSenzaProgresso":90}),
        ] {
            let v = vec![c.take()];
            let mut i = input(BASE);
            i.candidati = &v;
            assert!(valuta_allerte(&i).allerte.is_empty());
        }
    }

    #[test]
    fn cancello_rosso_dedup_e_nuovo_cancello() {
        let rosso =
            json!({"stato": "rosso", "nome": "gate-1-run.log", "ultimaRiga": "GATE ROSSO test"});
        let mut inp = input(BASE);
        inp.cancello = Some(&rosso);
        let r1 = valuta_allerte(&inp);
        assert_eq!(r1.allerte.len(), 1);
        assert_eq!(r1.allerte[0]["agente"], json!("gate"));
        assert!(
            r1.allerte[0]["motivo"]
                .as_str()
                .unwrap()
                .contains("GATE ROSSO gate-1-run.log")
        );
        let mut inp2 = input(piu(1));
        inp2.cancello = Some(&rosso);
        inp2.stato = &r1.stato;
        let r2 = valuta_allerte(&inp2);
        assert!(r2.allerte.is_empty());
        let ok = json!({"stato": "ok", "nome": "gate-1-run.log"});
        let mut inp3 = input(piu(2));
        inp3.cancello = Some(&ok);
        inp3.stato = &r2.stato;
        let okr = valuta_allerte(&inp3);
        assert!(okr.stato["aperte"].get("gate-rosso").is_none());
        let altro =
            json!({"stato": "rosso", "nome": "gate-2-run.log", "ultimaRiga": "GATE ROSSO bis"});
        let mut inp4 = input(piu(11));
        inp4.cancello = Some(&altro);
        inp4.stato = &okr.stato;
        let ar = valuta_allerte(&inp4);
        assert_eq!(ar.allerte.len(), 1);
        assert!(
            ar.allerte[0]["motivo"]
                .as_str()
                .unwrap()
                .contains("gate-2-run.log")
        );
    }

    #[test]
    fn massimo_una_notifica_per_agente_ogni_dieci_minuti() {
        let c = vec![
            json!({"nome": "w1", "voto": 4.2, "attesa": false, "haCompito": true, "minutiFermo": 11}),
        ];
        let mut stato = stato_allerte_vuoto();
        stato["votiBassi"]["w1"] = json!({"letture": 1, "ultimo": BASE, "voto": 4.2});
        let mut inp = input(BASE);
        inp.candidati = &c;
        inp.stato = &stato;
        let r1 = valuta_allerte(&inp);
        assert_eq!(r1.allerte.len(), 1);
        assert!(
            r1.allerte[0]["motivo"]
                .as_str()
                .unwrap()
                .contains("fermo da 11 min")
        );
        assert!(r1.stato["inAttesa"].get("voto-basso|w1").is_some());
        let mut inp2 = input(piu(9));
        inp2.candidati = &c;
        inp2.stato = &r1.stato;
        assert!(valuta_allerte(&inp2).allerte.is_empty());
        let mut inp3 = input(piu(10));
        inp3.candidati = &c;
        inp3.stato = &r1.stato;
        let r3 = valuta_allerte(&inp3);
        assert_eq!(r3.allerte.len(), 1);
        assert!(
            r3.allerte[0]["motivo"]
                .as_str()
                .unwrap()
                .contains("voto 4.2/10")
        );
        assert!(r3.stato["inAttesa"].get("voto-basso|w1").is_none());
    }

    #[test]
    fn messaggio_senza_risposta_ripetizione_e_allerta_gialla() {
        let m = |id: u64, da: &str, a: &str, body: &str, reply: Option<u64>, ts: &str| json!({"id": id, "da": da, "a": a, "testo": body, "inRispostaA": reply, "ts": ts});
        let messaggi = vec![
            m(
                1,
                "w1",
                "w2",
                "domanda con risposta?",
                None,
                "2026-12-19T09:49:00+0100",
            ),
            m(
                2,
                "w2",
                "w1",
                "risposta",
                Some(1),
                "2026-12-19T09:51:00+0100",
            ),
            m(
                3,
                "w1",
                "w3",
                "domanda ignorata?",
                None,
                "2026-12-19T09:49:00+0100",
            ),
            m(
                4,
                "w1",
                "tutti",
                "a tutti",
                None,
                "2026-12-19T09:49:00+0100",
            ),
            m(
                5,
                "t3j",
                "w4",
                "ordine: spingi il ramo e aggiorna la PR",
                None,
                "2026-12-19T09:49:00+0100",
            ),
            m(
                6,
                "w21",
                "w5",
                "informazione: PR in bozza, test verdi",
                None,
                "2026-12-19T09:49:00+0100",
            ),
        ];
        let mut inp = input(BASE);
        inp.messaggi = &messaggi;
        let r1 = valuta_allerte(&inp);
        assert!(r1.allerte.is_empty());
        assert_eq!(r1.ripetizioni.len(), 1);
        assert_eq!(r1.ripetizioni[0]["id"], json!(3));
        assert_eq!(r1.ripetizioni[0]["address"], json!("w3"));
        assert_eq!(
            r1.ripetizioni[0]["testo"],
            json!("[bacheca da w1 #3] (nessuna risposta dopo 10 min) domanda ignorata?")
        );
        assert_eq!(r1.stato["messaggi"]["ripetuti"]["3"], json!(BASE));
        assert!(r1.stato["messaggi"]["ripetuti"].get("5").is_none());

        let mut inp2 = input(piu(1));
        inp2.messaggi = &messaggi;
        inp2.stato = &r1.stato;
        let r2 = valuta_allerte(&inp2);
        assert!(r2.ripetizioni.is_empty());
        assert!(r2.allerte.is_empty());

        let mut inp3 = input(piu(10));
        inp3.messaggi = &messaggi;
        inp3.stato = &r2.stato;
        let r3 = valuta_allerte(&inp3);
        assert_eq!(r3.allerte.len(), 1);
        assert_eq!(r3.allerte[0]["livello"], json!("giallo"));
        assert_eq!(r3.allerte[0]["agente"], json!("w3"));
        assert!(
            r3.allerte[0]["motivo"]
                .as_str()
                .unwrap()
                .contains("messaggio #3 di w1 senza risposta")
        );

        let mut inp4 = input(piu(11));
        inp4.messaggi = &messaggi;
        inp4.stato = &r3.stato;
        assert!(valuta_allerte(&inp4).allerte.is_empty());

        let mut con = messaggi.clone();
        con.push(m(7, "w3", "w1", "eccomi", Some(3), "2026-12-19T10:12:00Z"));
        let mut inp5 = input(piu(13));
        inp5.messaggi = &con;
        let stato5 = r4_stato(&r3.stato);
        inp5.stato = &stato5;
        let r5 = valuta_allerte(&inp5);
        assert!(r5.ripetizioni.is_empty());
        assert!(r5.stato["messaggi"]["ripetuti"].get("3").is_none());
        assert!(r5.stato["aperte"].get("messaggio-3").is_none());
    }

    fn r4_stato(s: &Value) -> Value {
        // r4 would not change state materially after empty alerts
        s.clone()
    }

    #[test]
    fn agenti_finiti_o_chiusi_non_allertano() {
        let messaggi = vec![
            json!({"id": 1, "da": "t3j", "a": "t1r", "testo": "mi rispondi?", "inRispostaA": null, "ts": "2026-12-19T09:49:00Z"}),
            json!({"id": 2, "da": "t3j", "a": "wChiuso", "testo": "dimmi se hai finito", "inRispostaA": null, "ts": "2026-12-19T09:49:00Z"}),
        ];
        let mut stato = stato_allerte_vuoto();
        stato["aperte"]["messaggio-1"] = json!({"tipo": "messaggio", "chiave": "messaggio-1", "livello": "giallo", "agente": "t1r", "motivo": "vecchio", "voto": null, "ts": "2026-12-19T09:00:00.000Z"});
        stato["aperte"]["messaggio-2"] = json!({"tipo": "messaggio", "chiave": "messaggio-2", "livello": "giallo", "agente": "wChiuso", "motivo": "vecchio", "voto": null, "ts": "2026-12-19T09:00:00.000Z"});
        stato["messaggi"]["ripetuti"]["1"] = json!(BASE - 20 * 60_000);
        stato["messaggi"]["ripetuti"]["2"] = json!(BASE - 20 * 60_000);
        let finiti = vec!["t1r".to_string()];
        let chiusi = vec!["wChiuso".to_string()];
        let mut inp = input(BASE);
        inp.stato = &stato;
        inp.messaggi = &messaggi;
        inp.agenti_finiti = &finiti;
        inp.agenti_chiusi = &chiusi;
        let r1 = valuta_allerte(&inp);
        assert!(r1.ripetizioni.is_empty());
        assert!(r1.allerte.is_empty());
        assert!(r1.stato["aperte"].get("messaggio-1").is_none());
        assert!(r1.stato["aperte"].get("messaggio-2").is_none());
        assert!(r1.stato["messaggi"]["ripetuti"].get("1").is_none());
        assert!(r1.stato["messaggi"]["ripetuti"].get("2").is_none());

        let mut stato_voti = stato_allerte_vuoto();
        for i in 0..3 {
            let c = vec![
                json!({"nome": "wFinito", "address": "t1r", "stato": "finito", "voto": 4, "attesa": false, "haCompito": true, "minutiFermo": 11}),
                json!({"nome": "wChiuso", "address": "t1x", "voto": 4, "attesa": false, "haCompito": true, "minutiFermo": 11}),
            ];
            let mut inp = input(piu(i));
            inp.candidati = &c;
            inp.stato = &stato_voti;
            inp.agenti_chiusi = &chiusi;
            let r = valuta_allerte(&inp);
            assert!(r.allerte.is_empty());
            stato_voti = r.stato;
        }
        assert!(stato_voti["votiBassi"].get("wFinito").is_none());
        assert!(stato_voti["votiBassi"].get("wChiuso").is_none());
    }

    #[test]
    fn file_allerta_bacheca_notifiche_e_stato() {
        let dir = tempfile::tempdir().unwrap();
        let allerte_path = dir.path().join("allerte.jsonl");
        let riga1_v = json!({"ts": ms_iso(BASE), "livello": "rosso", "agente": "w1", "motivo": "voto basso", "voto": 4});
        let riga2_v = json!({"ts": ms_iso(piu(1)), "livello": "giallo", "agente": "w2", "motivo": "fermo", "voto": null});
        let riga1 = aggiungi_allerta(&allerte_path, &riga1_v).unwrap();
        let riga2 = aggiungi_allerta(&allerte_path, &riga2_v).unwrap();
        let lette = leggi_allerte(&allerte_path, None);
        assert_eq!(lette, vec![riga1.clone(), riga2.clone()]);
        assert_eq!(leggi_allerte(&allerte_path, Some(1)), vec![riga2.clone()]);
        assert_eq!(
            formatta_riga_allerta(&riga1),
            "ALLERTA [rosso] w1: voto basso"
        );

        let bacheca = dir.path().join("bacheca/stato.md");
        std::fs::create_dir_all(bacheca.parent().unwrap()).unwrap();
        std::fs::write(
            &bacheca,
            "riga uno\nALLERTA [giallo] vecchio: x\nriga due\n",
        )
        .unwrap();
        prependi_allerta_bacheca(&bacheca, &riga1).unwrap();
        let testo = std::fs::read_to_string(&bacheca).unwrap();
        let linee: Vec<&str> = testo.trim().split('\n').collect();
        assert_eq!(linee[0], "ALLERTA [rosso] w1: voto basso");
        assert_eq!(linee[1], "ALLERTA [giallo] vecchio: x");
        assert_eq!(&linee[2..], &["riga uno", "riga due"]);
        prependi_allerta_bacheca(&bacheca, &riga1).unwrap();
        let testo = std::fs::read_to_string(&bacheca).unwrap();
        assert_eq!(testo.matches("ALLERTA [rosso] w1: voto basso").count(), 1);
        prependi_allerta_bacheca(&bacheca, &riga2).unwrap();
        let testo = std::fs::read_to_string(&bacheca).unwrap();
        let linee: Vec<&str> = testo.trim().split('\n').collect();
        assert_eq!(
            &linee[0..3],
            &[
                "ALLERTA [giallo] w2: fermo",
                "ALLERTA [rosso] w1: voto basso",
                "ALLERTA [giallo] vecchio: x"
            ]
        );

        let notifiche = dir.path().join("notifiche-pc.jsonl");
        let n1 = aggiungi_notifica_pc(&notifiche, &riga1).unwrap();
        let n2 = aggiungi_notifica_pc(&notifiche, &riga2).unwrap();
        assert_eq!(n1["id"], json!(1));
        assert_eq!(n2["id"], json!(2));

        let percorso = dir.path().join("allerte-stato.json");
        assert_eq!(leggi_stato_allerte(&percorso), stato_allerte_vuoto());
        let mut stato = stato_allerte_vuoto();
        stato["aperte"]["voto-basso|w1"] = json!({"ts": "2026-12-19T09:00:00.000Z", "livello": "rosso", "agente": "w1", "motivo": "vecchia", "voto": 4});
        stato["aperte"]["fermo-compito|w2"] = json!({"ts": "2026-12-19T10:00:00.000Z", "livello": "rosso", "agente": "w2", "motivo": "nuova", "voto": null});
        scrivi_stato_allerte(&percorso, &stato).unwrap();
        assert_eq!(leggi_stato_allerte(&percorso), stato);
        let aperte = allerte_aperte(&stato);
        assert_eq!(aperte[0]["motivo"], json!("nuova"));
        assert_eq!(aperte[1]["motivo"], json!("vecchia"));
    }

    #[test]
    fn ultimo_cancello_tra_remoto_e_tradizionali() {
        let dir = tempfile::tempdir().unwrap();
        let remoto = dir.path().join("gate-remoto/g1");
        std::fs::create_dir_all(&remoto).unwrap();
        std::fs::write(
            remoto.join("gate.log"),
            "\u{1b}[31mGATE ROSSO\u{1b}[0m\nultima riga\n",
        )
        .unwrap();
        let vecchio = dir.path().join("gate-vecchio-run.log");
        std::fs::write(&vecchio, "GATE OK\n").unwrap();
        // Make vecchio older by setting mtime via touch -d
        let _ = std::process::Command::new("touch")
            .args(["-d", "1 hour ago"])
            .arg(&vecchio)
            .status();
        let r = leggi_ultimo_cancello_allerta(dir.path());
        assert_eq!(r["stato"], json!("rosso"));
        assert_eq!(r["nome"], json!("g1/gate.log"));
        assert_eq!(r["ultimaRiga"], json!("ultima riga"));
        let vuota = tempfile::tempdir().unwrap();
        assert_eq!(
            leggi_ultimo_cancello_allerta(vuota.path())["stato"],
            json!("assente")
        );
    }
}
