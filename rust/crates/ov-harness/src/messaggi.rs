//! Shared inter-agent noticeboard: one JSON line per message with the
//! canonical `bacheca-scrivi` shape, threads, delivery with `hc send` and
//! unanswered reminders. Ported from `messaggi.mjs`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

pub const NOME_FILE_MESSAGGI: &str = "messaggi.jsonl";
pub const MINUTI_SENZA_RISPOSTA: i64 = 10;
pub const MASSIMO_MESSAGGIO: usize = 600;

fn due_cifre(n: u32) -> String {
    format!("{n:02}")
}

/// Address offset in minutes east of UTC (local timezone).
pub fn offset_locale_minuti() -> i32 {
    let Ok(out) = std::process::Command::new("date").arg("+%z").output() else {
        return 0;
    };
    let s = String::from_utf8_lossy(&out.stdout);
    let s = s.trim();
    if s.len() < 5 {
        return 0;
    }
    let sign = if s.starts_with('-') { -1 } else { 1 };
    let h: i32 = s[1..3].parse().unwrap_or(0);
    let m: i32 = s[3..5].parse().unwrap_or(0);
    sign * (h * 60 + m)
}

fn giorni_da_epoca_a_civile(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    (y, m as u32, d as u32)
}

/// `YYYY-MM-DDTHH:MM:SS+HHMM` in local time with explicit offset.
pub fn timestamp_locale(ms: i64, offset_minuti: i32) -> String {
    let local = ms + i64::from(offset_minuti) * 60_000;
    let secs = local.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, mo, d) = giorni_da_epoca_a_civile(days);
    let h = (rem / 3600) as u32;
    let mi = ((rem % 3600) / 60) as u32;
    let s = (rem % 60) as u32;
    let segno = if offset_minuti >= 0 { '+' } else { '-' };
    let assoluto = offset_minuti.unsigned_abs();
    format!(
        "{y:04}-{}-{}T{}:{}:{}{}{}{}",
        due_cifre(mo),
        due_cifre(d),
        due_cifre(h),
        due_cifre(mi),
        due_cifre(s),
        segno,
        due_cifre(assoluto / 60),
        due_cifre(assoluto % 60)
    )
}

pub fn adesso_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

pub fn istante_ms(ts: &str) -> Option<i64> {
    crate::allerte::istante_ms(ts.trim())
}

pub fn percorso_messaggi(radice: Option<&Path>, percorso: Option<&Path>) -> PathBuf {
    if let Some(p) = percorso {
        return p.to_path_buf();
    }
    let r = radice
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("TEAMSWARM_BACHECA").map(PathBuf::from))
        .unwrap_or_else(|| crate::paths::cache_dir().join("bacheca"));
    r.join(NOME_FILE_MESSAGGI)
}

/// True only when the message asks for an answer: ends with ? or says rispondi/dimmi.
pub fn richiede_risposta(testo: &str) -> bool {
    let s = testo.trim();
    if s.is_empty() {
        return false;
    }
    let low = s.to_lowercase();
    s.ends_with('?') || low.contains("rispondi") || low.contains("dimmi")
}

fn sostituisci_parola(testo: &str, pred: impl Fn(&str) -> bool, rimpiazzo: &str) -> String {
    let mut out = String::new();
    let mut token = String::new();
    for c in testo.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '/' | '=' | '.') {
            token.push(c);
        } else {
            if !token.is_empty() {
                if pred(&token) {
                    out.push_str(rimpiazzo);
                } else {
                    out.push_str(&token);
                }
                token.clear();
            }
            out.push(c);
        }
    }
    if !token.is_empty() {
        if pred(&token) {
            out.push_str(rimpiazzo);
        } else {
            out.push_str(&token);
        }
    }
    out
}

/// Remove credentials in the same places as `bacheca.mjs` `filtraSegreti`.
pub fn filtra_segreti(testo: &str) -> String {
    let mut s = testo.to_string();
    // KEY=value assignments
    let mut out = String::new();
    for riga in s.split('\n') {
        let mut nuova = String::new();
        let mut resto = riga;
        loop {
            let low = resto.to_lowercase();
            let mut trovato: Option<(usize, usize)> = None;
            for chiave in ["key", "token", "secret", "password"] {
                if let Some(pos) = low.find(chiave) {
                    // find '=' after key
                    let after = &resto[pos + chiave.len()..];
                    if let Some(eq) = after.find('=') {
                        let mut starts = pos;
                        while starts > 0 {
                            let ch = resto.as_bytes()[starts - 1] as char;
                            if ch.is_ascii_alphanumeric() || ch == '_' {
                                starts -= 1;
                            } else {
                                break;
                            }
                        }
                        let eq_pos = pos + chiave.len() + eq;
                        // skip spaces after = then value token
                        let mut v = eq_pos + 1;
                        while v < resto.len() && resto.as_bytes()[v].is_ascii_whitespace() {
                            v += 1;
                        }
                        let mut end = v;
                        if end < resto.len()
                            && (resto.as_bytes()[end] == b'"' || resto.as_bytes()[end] == b'\'')
                        {
                            let q = resto.as_bytes()[end] as char;
                            end += 1;
                            while end < resto.len() && resto.as_bytes()[end] as char != q {
                                end += 1;
                            }
                            if end < resto.len() {
                                end += 1;
                            }
                        } else {
                            while end < resto.len() && !resto.as_bytes()[end].is_ascii_whitespace()
                            {
                                end += 1;
                            }
                        }
                        trovato = Some((starts, end));
                        break;
                    }
                }
            }
            match trovato {
                Some((a, b)) => {
                    nuova.push_str(&resto[..a]);
                    // keep key and =, replace value (or whole with key + [segreto])
                    if let Some(eq) = resto[a..b].find('=') {
                        nuova.push_str(&resto[a..a + eq + 1]);
                    } else {
                        nuova.push_str(&resto[a..b]);
                    }
                    nuova.push_str("[segreto]");
                    resto = &resto[b..];
                }
                None => {
                    nuova.push_str(resto);
                    break;
                }
            }
        }
        out.push_str(&nuova);
        out.push('\n');
    }
    if s.ends_with('\n') || out.ends_with('\n') {
        out.pop();
    }
    s = out;
    s = sostituisci_parola(&s, |t| t.starts_with("sk-") && t.len() >= 11, "[segreto]");
    s = sostituisci_parola(&s, |t| t.starts_with("ghp_") && t.len() >= 12, "[segreto]");
    s = sostituisci_parola(&s, |t| t.starts_with("AKIA") && t.len() >= 12, "[segreto]");
    s = sostituisci_parola(
        &s,
        |t| {
            t.len() >= 40
                && t.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        },
        "[segreto]",
    );
    // Bearer token
    let mut risultato = String::new();
    let mut iter = s.split_whitespace().peekable();
    while let Some(tok) = iter.next() {
        risultato.push_str(tok);
        if tok.eq_ignore_ascii_case("bearer")
            && let Some(next) = iter.peek()
            && next.len() >= 8
            && next
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._~+/=-".contains(c))
        {
            iter.next();
            risultato.push(' ');
            risultato.push_str("[segreto]");
        }
        if iter.peek().is_some() {
            risultato.push(' ');
        }
    }
    // Preserve newlines roughly: process line by line instead if multiline
    if s.contains('\n') {
        s.split('\n')
            .map(|riga| {
                let mut r = String::new();
                let mut it = riga.split_whitespace().peekable();
                while let Some(tok) = it.next() {
                    r.push_str(tok);
                    if tok.eq_ignore_ascii_case("bearer")
                        && let Some(next) = it.peek()
                        && next.len() >= 8
                        && next
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "._~+/=-".contains(c))
                    {
                        it.next();
                        r.push_str(" [segreto]");
                    }
                    if it.peek().is_some() {
                        r.push(' ');
                    }
                }
                r
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        risultato
    }
}

pub fn tronca_testo(testo: &str, massimo: usize) -> String {
    let chars: Vec<char> = testo.chars().collect();
    if chars.len() <= massimo {
        return testo.to_string();
    }
    let mut out: String = chars.into_iter().take(massimo.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn nome_valido(nome: &str, che: &str) -> Result<String, String> {
    let s = nome.trim();
    if s.is_empty()
        || s == "."
        || s == ".."
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!("{che} non valido: «{s}»"));
    }
    Ok(s.to_string())
}

/// Read shared messages, skipping broken lines. `limite` keeps the last N rows.
pub fn leggi_messaggi(percorso: &Path, limite: Option<usize>) -> Vec<Value> {
    let Ok(testo) = std::fs::read_to_string(percorso) else {
        return Vec::new();
    };
    let mut righe = Vec::new();
    for riga in testo.split('\n') {
        if riga.trim().is_empty() {
            continue;
        }
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(riga) else {
            continue;
        };
        let t = map
            .get("testo")
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            })
            .unwrap_or_default();
        let in_risposta = match map.get("inRispostaA") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s.is_empty() => None,
            Some(v) => v
                .as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                .or_else(|| v.as_f64().map(|f| f as u64)),
        };
        let mut out = Map::new();
        out.insert(
            "id".into(),
            json!(map.get("id").and_then(Value::as_u64).unwrap_or(0)),
        );
        out.insert(
            "da".into(),
            json!(map.get("da").and_then(Value::as_str).unwrap_or("")),
        );
        out.insert(
            "a".into(),
            json!(map.get("a").and_then(Value::as_str).unwrap_or("")),
        );
        out.insert("testo".into(), json!(t));
        out.insert(
            "inRispostaA".into(),
            in_risposta.map(|n| json!(n)).unwrap_or(Value::Null),
        );
        out.insert(
            "ts".into(),
            json!(map.get("ts").and_then(Value::as_str).unwrap_or("")),
        );
        out.insert(
            "letto".into(),
            json!(map.get("letto").and_then(Value::as_bool).unwrap_or(false)),
        );
        out.insert("richiedeRisposta".into(), json!(richiede_risposta(&t)));
        righe.push(Value::Object(out));
    }
    righe.sort_by_key(|r| r.get("id").and_then(Value::as_u64).unwrap_or(0));
    if let Some(lim) = limite.filter(|n| *n > 0)
        && righe.len() > lim
    {
        let start = righe.len() - lim;
        return righe[start..].to_vec();
    }
    righe
}

/// Append one shared message with the exact bacheca-scrivi row shape.
#[allow(clippy::too_many_arguments)]
pub fn scrivi_messaggio(
    da: &str,
    a: &str,
    testo: &str,
    in_risposta_a: Option<Value>,
    radice: Option<&Path>,
    percorso: Option<&Path>,
    adesso_ms: i64,
    offset_minuti: i32,
) -> Result<Value, String> {
    let mittente = nome_valido(da, "mittente")?;
    let destinatario = if a.trim() == "tutti" {
        "tutti".to_string()
    } else {
        nome_valido(a, "destinatario")?
    };
    let pulito = tronca_testo(filtra_segreti(testo).trim(), MASSIMO_MESSAGGIO);
    if pulito.is_empty() {
        return Err("il messaggio è vuoto".into());
    }
    let mut risposta: Option<u64> = None;
    if let Some(v) = in_risposta_a {
        let non_nullo =
            !matches!(v, Value::Null) && !matches!(&v, Value::String(s) if s.is_empty());
        if non_nullo {
            let n = match &v {
                Value::Number(num) => num.as_i64(),
                Value::String(s) => s.trim().parse::<i64>().ok(),
                _ => None,
            };
            match n {
                Some(n) if n > 0 => risposta = Some(n as u64),
                _ => {
                    let mostrato = match &v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    return Err(format!("--rispondi-a non valido: {mostrato}"));
                }
            }
        }
    }
    let file = percorso_messaggi(radice, percorso);
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let esistenti = leggi_messaggi(&file, None);
    let id = esistenti.len() as u64 + 1;
    let mut row = Map::new();
    row.insert("id".into(), json!(id));
    row.insert("da".into(), json!(mittente));
    row.insert("a".into(), json!(destinatario));
    row.insert("testo".into(), json!(pulito));
    row.insert(
        "inRispostaA".into(),
        risposta.map(|n| json!(n)).unwrap_or(Value::Null),
    );
    row.insert(
        "ts".into(),
        json!(timestamp_locale(adesso_ms, offset_minuti)),
    );
    row.insert("letto".into(), json!(false));
    let attuale = std::fs::read_to_string(&file).unwrap_or_default();
    let separatore = if !attuale.is_empty() && !attuale.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
        .map_err(|e| e.to_string())?;
    writeln!(f, "{separatore}{}", Value::Object(row.clone())).map_err(|e| e.to_string())?;
    row.insert("richiedeRisposta".into(), json!(richiede_risposta(&pulito)));
    Ok(Value::Object(row))
}

/// Resolve an agent name or terminal address to live hc terminal addresses.
pub fn risolvi_terminali<F>(a: &str, esegui_hc: &F) -> Vec<String>
where
    F: Fn(&[String]) -> String,
{
    let destinatario = a.trim();
    if destinatario.is_empty() {
        return Vec::new();
    }
    let mut risultato = Vec::new();
    let out = esegui_hc(&["ls".into(), "--json".into()]);
    if let Ok(val) = serde_json::from_str::<Value>(out.trim()) {
        let lista: Vec<Value> = val
            .get("terminals")
            .or_else(|| val.get("result").and_then(|r| r.get("terminals")))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if destinatario == "tutti" {
            for t in &lista {
                let addr = t.get("address").and_then(Value::as_str).unwrap_or("");
                let stato = t.get("state").and_then(Value::as_str).unwrap_or("");
                let finito = t.get("finished").and_then(Value::as_bool).unwrap_or(false);
                if !addr.is_empty()
                    && stato != "finished"
                    && !finito
                    && !risultato.contains(&addr.to_string())
                {
                    risultato.push(addr.to_string());
                }
            }
            return risultato;
        }
        for t in &lista {
            let addr = t.get("address").and_then(Value::as_str).unwrap_or("");
            let name = t.get("name").and_then(Value::as_str).unwrap_or("");
            if addr == destinatario || name == destinatario {
                return vec![addr.to_string()];
            }
        }
        for t in &lista {
            let addr = t.get("address").and_then(Value::as_str).unwrap_or("");
            if addr.is_empty() {
                continue;
            }
            let det_out = esegui_hc(&["get".into(), addr.to_string(), "--json".into()]);
            let Ok(det) = serde_json::from_str::<Value>(det_out.trim()) else {
                continue;
            };
            let etichetta = det
                .pointer("/labels/agente")
                .or_else(|| det.pointer("/labels/teamswarm.agente"))
                .or_else(|| det.pointer("/labels/squadra.agente"))
                .or_else(|| det.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if det.get("name").and_then(Value::as_str) == Some(destinatario)
                || etichetta == destinatario
            {
                return vec![addr.to_string()];
            }
        }
    }
    vec![destinatario.to_string()]
}

/// Deliver one message row with the canonical prefix, recording per-target errors.
pub fn consegna_messaggio<F, G>(row: &Value, esegui_hc: &F, consegna: Option<&G>) -> Value
where
    F: Fn(&[String]) -> String,
    G: Fn(&str, &str, &Value) -> Result<(), String>,
{
    let da = row.get("da").and_then(Value::as_str).unwrap_or("");
    let id = row.get("id").and_then(Value::as_u64).unwrap_or(0);
    let testo = format!(
        "[bacheca da {da} #{id}] {}",
        row.get("testo").and_then(Value::as_str).unwrap_or("")
    );
    let a = row.get("a").and_then(Value::as_str).unwrap_or("");
    let destinatari = risolvi_terminali(a, esegui_hc);
    let mut consegnati: Vec<String> = Vec::new();
    let mut errori: Vec<Value> = Vec::new();
    for address in destinatari {
        let esito = match consegna {
            Some(f) => f(&address, &testo, row),
            None => {
                let _ = esegui_hc(&["send".into(), address.clone(), testo.clone()]);
                Ok(())
            }
        };
        match esito {
            Ok(()) => consegnati.push(address),
            Err(e) => errori.push(json!({"address": address, "errore": e})),
        }
    }
    json!({"consegnati": consegnati, "errori": errori, "testo": testo})
}

/// True when a row has at least one reply from another row pointing at it.
pub fn ha_risposta(row: &Value, messaggi: &[Value]) -> bool {
    let id = row.get("id").and_then(Value::as_u64);
    let da = row.get("da").and_then(Value::as_str);
    messaggi.iter().any(|m| {
        m.get("inRispostaA").and_then(Value::as_u64) == id
            && m.get("id").and_then(Value::as_u64) != id
            && m.get("da").and_then(Value::as_str) != da
    })
}

/// Top-level messages that ask for a reply and have none yet, with their age in minutes.
pub fn messaggi_senza_risposta(messaggi: &[Value], adesso_ms: i64) -> Vec<Value> {
    let mut out = Vec::new();
    for m in messaggi {
        if !matches!(m.get("inRispostaA"), None | Some(Value::Null)) {
            continue;
        }
        let a = m.get("a").and_then(Value::as_str).unwrap_or("");
        if a.is_empty() || a == "tutti" {
            continue;
        }
        let testo = m.get("testo").and_then(Value::as_str).unwrap_or("");
        if !richiede_risposta(testo) {
            continue;
        }
        if ha_risposta(m, messaggi) {
            continue;
        }
        let Some(ts) = m.get("ts").and_then(Value::as_str).and_then(istante_ms) else {
            continue;
        };
        let minuti = (adesso_ms - ts).div_euclid(60_000);
        if minuti < 0 {
            continue;
        }
        let mut copia = m.clone();
        if let Some(obj) = copia.as_object_mut() {
            obj.insert("richiedeRisposta".into(), json!(true));
            obj.insert("minuti".into(), json!(minuti));
        }
        out.push(copia);
    }
    out
}

/// Classify a message for threads in the UI: risposta, passaggio or domanda.
pub fn tipo_messaggio(m: &Value) -> &'static str {
    if !matches!(m.get("inRispostaA"), None | Some(Value::Null)) {
        return "risposta";
    }
    let testo = m
        .get("testo")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_start();
    let low = testo.to_lowercase();
    if let Some(rest) = low.strip_prefix("passaggio") {
        let dopo_ok = rest
            .chars()
            .next()
            .map(|c| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(true);
        if dopo_ok {
            return "passaggio";
        }
    }
    "domanda"
}

/// Group shared messages into threads rooted at the original message.
pub fn costruisci_thread(messaggi: &[Value]) -> Vec<Value> {
    let per_id: BTreeMap<u64, &Value> = messaggi
        .iter()
        .filter_map(|m| Some((m.get("id")?.as_u64()?, m)))
        .collect();
    let mut radici: Vec<&Value> = Vec::new();
    for m in messaggi {
        let parent = m.get("inRispostaA").and_then(Value::as_u64);
        let orfano = match parent {
            None => true,
            Some(p) => !per_id.contains_key(&p),
        };
        if orfano {
            radici.push(m);
        }
    }
    radici.sort_by_key(|m| m.get("id").and_then(Value::as_u64).unwrap_or(0));
    radici
        .into_iter()
        .map(|root| {
            let id = root.get("id").and_then(Value::as_u64).unwrap_or(0);
            let mut figli: Vec<&Value> = messaggi
                .iter()
                .filter(|m| m.get("inRispostaA").and_then(Value::as_u64) == Some(id))
                .collect();
            figli.sort_by_key(|m| m.get("id").and_then(Value::as_u64).unwrap_or(0));
            let mut radice = root.as_object().cloned().unwrap_or_default();
            radice.insert("tipo".into(), json!(tipo_messaggio(root)));
            let risposte: Vec<Value> = figli
                .into_iter()
                .map(|r| {
                    let mut o = r.as_object().cloned().unwrap_or_default();
                    o.insert("tipo".into(), json!(tipo_messaggio(r)));
                    Value::Object(o)
                })
                .collect();
            json!({
                "id": id,
                "tipo": tipo_messaggio(root),
                "radice": Value::Object(radice),
                "risposte": risposte
            })
        })
        .collect()
}

/// Sender identity from flags/environment (same fallbacks as bacheca.agenteCorrente).
pub fn agente_corrente<F>(
    come: Option<&str>,
    ambiente: &std::collections::HashMap<String, String>,
    esegui_hc: &F,
) -> String
where
    F: Fn(&[String]) -> String,
{
    if let Some(v) = ambiente.get("TEAMSWARM_AGENTE")
        && !v.trim().is_empty()
    {
        return v.trim().to_string();
    }
    let id_terminale = ambiente.get("HC_TERMINAL_ID").cloned();
    let mut nome_terminale = String::new();
    if let Some(id) = &id_terminale
        && !id.is_empty()
    {
        let out = esegui_hc(&["get".into(), id.clone(), "--json".into()]);
        if let Ok(dati) = serde_json::from_str::<Value>(out.trim()) {
            let da_etichetta = dati
                .pointer("/labels/agente")
                .or_else(|| dati.pointer("/labels/teamswarm.agente"))
                .or_else(|| dati.pointer("/labels/squadra.agente"))
                .or_else(|| dati.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !da_etichetta.trim().is_empty() && da_etichetta.trim() != "1" {
                return da_etichetta.trim().to_string();
            }
            nome_terminale = dati
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
        }
    }
    if let Some(c) = come
        && !c.trim().is_empty()
    {
        return c.trim().to_string();
    }
    if !nome_terminale.is_empty() {
        return nome_terminale;
    }
    if let Some(id) = &id_terminale
        && !id.trim().is_empty()
    {
        return id.trim().to_string();
    }
    "agente".into()
}

/// CLI `--scrivi-a` handling: same file and row shape as `bacheca-scrivi`.
#[allow(clippy::too_many_arguments)]
pub fn comando_scrivi_a<F, G, S>(
    argomenti: &[String],
    radice: Option<&Path>,
    esegui_hc: &F,
    consegna: Option<&G>,
    ambiente: &std::collections::HashMap<String, String>,
    adesso_ms: i64,
    offset_minuti: i32,
    stampa: &S,
) -> Result<Value, String>
where
    F: Fn(&[String]) -> String,
    G: Fn(&str, &str, &Value) -> Result<(), String>,
    S: Fn(&str),
{
    let resto: Vec<String> = if argomenti.first().map(String::as_str) == Some("--scrivi-a") {
        argomenti[1..].to_vec()
    } else {
        argomenti.to_vec()
    };
    let valore = |nome: &str| -> Option<String> {
        resto
            .iter()
            .position(|a| a == nome)
            .and_then(|i| resto.get(i + 1).cloned())
    };
    let con_valore = ["--rispondi-a", "--come"];
    let posizionali: Vec<String> = resto
        .iter()
        .enumerate()
        .filter(|(i, a)| {
            !a.starts_with("--") && (*i == 0 || !con_valore.contains(&resto[i - 1].as_str()))
        })
        .map(|(_, a)| a.clone())
        .collect();
    let destinatario = posizionali.first().cloned().unwrap_or_default();
    let testo = posizionali
        .iter()
        .skip(1)
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    if destinatario.is_empty() || testo.is_empty() {
        return Err(
            "uso: teamswarm --scrivi-a <agente|tutti> \"testo\" [--rispondi-a <id>]".into(),
        );
    }
    let come = valore("--come");
    let da = agente_corrente(come.as_deref(), ambiente, esegui_hc);
    let rispondi = valore("--rispondi-a").map(Value::String);
    let row = scrivi_messaggio(
        &da,
        &destinatario,
        &testo,
        rispondi,
        radice,
        None,
        adesso_ms,
        offset_minuti,
    )?;
    let esito = consegna_messaggio(&row, esegui_hc, consegna);
    let errori = esito
        .get("errori")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let id = row.get("id").and_then(Value::as_u64).unwrap_or(0);
    if !errori.is_empty() {
        let indirizzi: Vec<String> = errori
            .iter()
            .filter_map(|e| e.get("address").and_then(Value::as_str).map(str::to_string))
            .collect();
        stampa(&format!(
            "messaggio #{id} salvato ma non consegnato a {}",
            indirizzi.join(", ")
        ));
        for e in errori {
            stampa(&format!(
                "  {}: {}",
                e.get("address").and_then(Value::as_str).unwrap_or(""),
                e.get("errore").and_then(Value::as_str).unwrap_or("")
            ));
        }
    } else {
        let consegnati: Vec<String> = esito
            .get("consegnati")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let elenco = if consegnati.is_empty() {
            row.get("a")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        } else {
            consegnati.join(", ")
        };
        stampa(&format!("messaggio #{id} consegnato a {elenco}"));
    }
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    fn fake_hc(terminali: Value) -> impl Fn(&[String]) -> String {
        move |args: &[String]| {
            if args.first().map(String::as_str) == Some("ls") {
                return json!({"terminals": terminali}).to_string();
            }
            if args.first().map(String::as_str) == Some("get") {
                let addr = args.get(1).map(String::as_str).unwrap_or("");
                let trovato = terminali
                    .as_array()
                    .and_then(|arr| {
                        arr.iter()
                            .find(|t| t.get("address").and_then(Value::as_str) == Some(addr))
                    })
                    .cloned();
                if let Some(mut t) = trovato {
                    t["labels"] = json!({"teamswarm": "1"});
                    return t.to_string();
                }
                return "{}".into();
            }
            String::new()
        }
    }

    #[test]
    fn scrive_righe_con_campi_esatti_e_id_progressivo() {
        let dir = tempfile::tempdir().unwrap();
        let base = 1_797_674_400_000i64; // 2026-12-19T10:00:00+01:00
        let r1 =
            scrivi_messaggio("w1", "w2", "primo", None, Some(dir.path()), None, base, 60).unwrap();
        let r2 = scrivi_messaggio(
            "w2",
            "w1",
            "secondo",
            Some(json!(1)),
            Some(dir.path()),
            None,
            base + 60_000,
            60,
        )
        .unwrap();
        assert_eq!(r1["id"], json!(1));
        assert_eq!(r1["da"], json!("w1"));
        assert_eq!(r1["a"], json!("w2"));
        assert_eq!(r1["testo"], json!("primo"));
        assert_eq!(r1["inRispostaA"], Value::Null);
        assert_eq!(r1["letto"], json!(false));
        assert_eq!(r2["id"], json!(2));
        assert_eq!(r2["inRispostaA"], json!(1));
        let ts = r1["ts"].as_str().unwrap();
        assert!(ts.len() == 24 && ts.as_bytes()[10] == b'T' && ts.ends_with("+0100"));
        assert_eq!(ts, timestamp_locale(base, 60));
        let file = percorso_messaggi(Some(dir.path()), None);
        assert_eq!(file, dir.path().join("messaggi.jsonl"));
        let testo = std::fs::read_to_string(&file).unwrap();
        let righe: Vec<Value> = testo
            .trim()
            .split('\n')
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(righe.len(), 2);
        let mut chiavi: Vec<String> = righe[0].as_object().unwrap().keys().cloned().collect();
        chiavi.sort();
        assert_eq!(
            chiavi,
            vec!["a", "da", "id", "inRispostaA", "letto", "testo", "ts"]
        );
        let letti = leggi_messaggi(&file, None);
        assert_eq!(
            letti
                .iter()
                .map(|m| m["id"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        let ultimi = leggi_messaggi(&file, Some(1));
        assert_eq!(
            ultimi
                .iter()
                .map(|m| m["id"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            vec![2]
        );
    }

    #[test]
    fn filtra_segreti_e_rifiuta_messaggi_vuoti_o_destinatari_non_validi() {
        let dir = tempfile::tempdir().unwrap();
        let chiave = ["sk", "abcdefghijklmnop"].join("-");
        let r = scrivi_messaggio(
            "w1",
            "w2",
            &format!("ciao {chiave}"),
            None,
            Some(dir.path()),
            None,
            0,
            0,
        )
        .unwrap();
        let testo = r["testo"].as_str().unwrap();
        assert!(!testo.contains(&chiave));
        assert!(testo.contains("[segreto]"));
        assert!(
            scrivi_messaggio("w1", "w2", "   ", None, Some(dir.path()), None, 0, 0)
                .unwrap_err()
                .contains("vuoto")
        );
        assert!(
            scrivi_messaggio("w1", "brutto;rm", "x", None, Some(dir.path()), None, 0, 0)
                .unwrap_err()
                .contains("destinatario")
        );
        assert!(
            scrivi_messaggio(
                "w1",
                "w2",
                "x",
                Some(json!(0)),
                Some(dir.path()),
                None,
                0,
                0
            )
            .unwrap_err()
            .contains("rispondi-a")
        );
    }

    #[test]
    fn tre_agenti_finti_messaggio_risposta_e_uno_senza_risposta() {
        let dir = tempfile::tempdir().unwrap();
        let terminali = json!([
            {"address": "t1", "name": "w1", "state": "live"},
            {"address": "t2", "name": "w2", "state": "live"},
            {"address": "t3", "name": "w3", "state": "live"}
        ]);
        let esegui_hc = fake_hc(terminali);
        let consegne: RefCell<Vec<(String, String)>> = RefCell::new(Vec::new());
        let consegna = |addr: &str, testo: &str, _row: &Value| -> Result<(), String> {
            consegne
                .borrow_mut()
                .push((addr.to_string(), testo.to_string()));
            Ok(())
        };
        let out: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let stampa = |r: &str| out.borrow_mut().push(r.to_string());
        let amb = HashMap::new();
        let base = 1_797_674_400_000i64;
        let scrivi = |args: Vec<String>, ora: i64| {
            comando_scrivi_a(
                &args,
                Some(dir.path()),
                &esegui_hc,
                Some(&consegna),
                &amb,
                ora,
                60,
                &stampa,
            )
            .unwrap()
        };
        let primo = scrivi(
            vec![
                "--scrivi-a".into(),
                "w2".into(),
                "domanda a w2?".into(),
                "--come".into(),
                "w1".into(),
            ],
            base,
        );
        let risposta = scrivi(
            vec![
                "--scrivi-a".into(),
                "w1".into(),
                "risposta di w2".into(),
                "--come".into(),
                "w2".into(),
                "--rispondi-a".into(),
                "1".into(),
            ],
            base + 60_000,
        );
        let senza = scrivi(
            vec![
                "--scrivi-a".into(),
                "w3".into(),
                "resto senza risposta?".into(),
                "--come".into(),
                "w1".into(),
            ],
            base + 120_000,
        );
        assert_eq!(primo["id"], json!(1));
        assert_eq!(risposta["id"], json!(2));
        assert_eq!(risposta["inRispostaA"], json!(1));
        assert_eq!(senza["id"], json!(3));
        let c = consegne.borrow();
        assert_eq!(
            c.iter().map(|x| x.0.clone()).collect::<Vec<_>>(),
            vec!["t2", "t1", "t3"]
        );
        assert_eq!(c[0].1, "[bacheca da w1 #1] domanda a w2?");
        assert_eq!(c[1].1, "[bacheca da w2 #2] risposta di w2");
        assert_eq!(c[2].1, "[bacheca da w1 #3] resto senza risposta?");
        assert!(
            out.borrow()
                .iter()
                .any(|r| r.contains("messaggio #1 consegnato a t2"))
        );
        drop(c);
        let file = percorso_messaggi(Some(dir.path()), None);
        let messaggi = leggi_messaggi(&file, None);
        assert_eq!(messaggi.len(), 3);
        let req: Vec<bool> = messaggi
            .iter()
            .map(|m| m["richiedeRisposta"].as_bool().unwrap())
            .collect();
        assert_eq!(req, vec![true, false, true]);
        let threads = costruisci_thread(&messaggi);
        assert_eq!(threads.len(), 2);
        assert_eq!(threads[0]["radice"]["id"], json!(1));
        assert_eq!(threads[0]["radice"]["tipo"], json!("domanda"));
        assert_eq!(threads[0]["risposte"].as_array().unwrap().len(), 1);
        assert_eq!(threads[0]["risposte"][0]["tipo"], json!("risposta"));
        assert_eq!(threads[1]["radice"]["id"], json!(3));
        assert!(threads[1]["risposte"].as_array().unwrap().is_empty());
        let senza_risposta = messaggi_senza_risposta(&messaggi, base + 13 * 60_000);
        assert_eq!(
            senza_risposta
                .iter()
                .map(|m| m["id"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            vec![3]
        );
        assert_eq!(senza_risposta[0]["minuti"], json!(11));
        let presto = messaggi_senza_risposta(&messaggi, base + 5 * 60_000);
        assert_eq!(
            presto
                .iter()
                .map(|m| m["id"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            vec![3]
        );
    }

    #[test]
    fn richiede_risposta_solo_per_domande_non_per_ordini() {
        assert!(richiede_risposta("puoi controllare?"));
        assert!(richiede_risposta("  fatto?  "));
        assert!(richiede_risposta("Rispondi quando puoi"));
        assert!(richiede_risposta("dimmi se va bene"));
        assert!(!richiede_risposta("Spingi il ramo e aggiorna la PR 14"));
        assert!(!richiede_risposta("PR #15 in bozza, 122 test passati"));
    }

    #[test]
    fn classifica_domanda_risposta_passaggio_e_consegna_a_tutti_i_vivi() {
        assert_eq!(
            tipo_messaggio(&json!({"inRispostaA": null, "testo": "ciao"})),
            "domanda"
        );
        assert_eq!(
            tipo_messaggio(&json!({"inRispostaA": 1, "testo": "ciao"})),
            "risposta"
        );
        assert_eq!(
            tipo_messaggio(
                &json!({"inRispostaA": null, "testo": "Passaggio: lascio il ramo a w2"})
            ),
            "passaggio"
        );
        let terminali = json!([
            {"address": "t1", "name": "w1", "state": "live"},
            {"address": "t2", "name": "w2", "state": "live"},
            {"address": "tx", "name": "morto", "state": "finished"}
        ]);
        let esegui_hc = fake_hc(terminali);
        let consegnati: RefCell<Vec<(String, String)>> = RefCell::new(Vec::new());
        let consegna = |addr: &str, testo: &str, _row: &Value| -> Result<(), String> {
            consegnati
                .borrow_mut()
                .push((addr.to_string(), testo.to_string()));
            Ok(())
        };
        let row = json!({"id": 9, "da": "w1", "a": "tutti", "testo": "a tutti"});
        let esito = consegna_messaggio(&row, &esegui_hc, Some(&consegna));
        assert_eq!(esito["errori"], json!([]));
        let mut indirizzi: Vec<String> = esito["consegnati"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        indirizzi.sort();
        assert_eq!(indirizzi, vec!["t1", "t2"]);
        let c = consegnati.borrow();
        assert_eq!(c[0].1, "[bacheca da w1 #9] a tutti");
        assert_eq!(c[1].1, "[bacheca da w1 #9] a tutti");
    }

    #[test]
    fn errore_di_consegna_lascia_la_riga_salvata_e_lo_segnala() {
        let dir = tempfile::tempdir().unwrap();
        let esegui_hc = fake_hc(json!([{"address": "t2", "name": "w2", "state": "live"}]));
        let consegna = |_addr: &str, _testo: &str, _row: &Value| -> Result<(), String> {
            Err("hc giu".into())
        };
        let out: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let stampa = |r: &str| out.borrow_mut().push(r.to_string());
        let amb = HashMap::new();
        let args: Vec<String> = ["--scrivi-a", "w2", "salvato comunque", "--come", "w1"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let row = comando_scrivi_a(
            &args,
            Some(dir.path()),
            &esegui_hc,
            Some(&consegna),
            &amb,
            0,
            0,
            &stampa,
        )
        .unwrap();
        assert_eq!(row["id"], json!(1));
        let file = percorso_messaggi(Some(dir.path()), None);
        assert_eq!(leggi_messaggi(&file, None).len(), 1);
        let testo = out.borrow().join("\n");
        assert!(testo.contains("salvato ma non consegnato a t2"), "{testo}");
    }
}
