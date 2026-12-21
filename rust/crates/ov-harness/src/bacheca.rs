//! Shared inter-agent noticeboard (`~/.cache/teamswarm/bacheca/messaggi.jsonl`).
//!
//! Rows keep the exact shape of `bacheca-scrivi` and `messaggi.mjs`: `id`,
//! `da`, `a`, `testo`, `inRispostaA`, `ts`, `letto`.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::{format_iso, now_iso, parse_iso};
use crate::paths::is_secret_line;

pub const MASSIMO_MESSAGGIO: usize = 600;
pub const MINUTI_SENZA_RISPOSTA: u64 = 10;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    pub id: u64,
    pub da: String,
    pub a: String,
    pub testo: String,
    #[serde(default)]
    pub in_risposta_a: Option<u64>,
    pub ts: String,
    #[serde(default)]
    pub letto: bool,
}

fn normalize_field(value: &serde_json::Value, long: &str, short: &str) -> String {
    value
        .get(long)
        .or_else(|| value.get(short))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn number_field(value: &serde_json::Value) -> Option<u64> {
    value
        .get("inRispostaA")
        .or_else(|| value.get("in_risposta_a"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
}

pub fn messages_path(cache: &Path) -> PathBuf {
    cache.join("bacheca").join("messaggi.jsonl")
}

pub fn read_messages(cache: &Path) -> Vec<Message> {
    let path = messages_path(cache);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let id = value
            .get("id")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let in_risposta_a = number_field(&value);
        rows.push(Message {
            id,
            da: normalize_field(&value, "da", "da"),
            a: normalize_field(&value, "a", "a"),
            testo: normalize_field(&value, "testo", "testo"),
            in_risposta_a,
            ts: normalize_field(&value, "ts", "ts"),
            letto: value
                .get("letto")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        });
    }
    rows.sort_by_key(|row| row.id);
    rows
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn filter_secrets(text: &str) -> String {
    if is_secret_line(text) {
        return "[segreto rimosso]".to_string();
    }
    let mut out = Vec::new();
    for token in text.split_whitespace() {
        if token.len() > 20
            && (token.starts_with("sk-")
                || token.starts_with("ghp_")
                || token.starts_with("github_pat_")
                || token.starts_with("eyJ"))
        {
            out.push("[segreto]".to_string());
        } else {
            out.push(token.to_string());
        }
    }
    out.join(" ")
}

pub fn requires_answer(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.ends_with('?')
        || trimmed.to_lowercase().contains("rispondi")
        || trimmed.to_lowercase().contains("dimmi")
}

pub fn write_message(
    cache: &Path,
    da: &str,
    a: &str,
    text: &str,
    reply_to: Option<u64>,
) -> Result<Message, String> {
    let sender = da.trim();
    let recipient = a.trim();
    if !valid_name(sender) {
        return Err(format!("mittente non valido: «{sender}»"));
    }
    if recipient != "tutti" && !valid_name(recipient) {
        return Err(format!("destinatario non valido: «{recipient}»"));
    }
    let cleaned = filter_secrets(text.trim());
    if cleaned.trim().is_empty() {
        return Err("il messaggio è vuoto".to_string());
    }
    let truncated: String = if cleaned.chars().count() > MASSIMO_MESSAGGIO {
        cleaned.chars().take(MASSIMO_MESSAGGIO).collect()
    } else {
        cleaned
    };
    let existing = read_messages(cache);
    let id = existing.iter().map(|row| row.id).max().unwrap_or(0) + 1;
    let row = Message {
        id,
        da: sender.to_string(),
        a: recipient.to_string(),
        testo: truncated,
        in_risposta_a: reply_to,
        ts: now_iso(),
        letto: false,
    };
    let path = messages_path(cache);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let value = serde_json::json!({
        "id": row.id,
        "da": row.da,
        "a": row.a,
        "testo": row.testo,
        "inRispostaA": row.in_risposta_a,
        "ts": row.ts,
        "letto": row.letto,
    });
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| error.to_string())?;
    writeln!(file, "{value}").map_err(|error| error.to_string())?;
    Ok(row)
}

pub fn message_kind(row: &Message) -> &'static str {
    if row.in_risposta_a.is_some() {
        "risposta"
    } else if row.testo.trim().to_lowercase().starts_with("passaggio") {
        "passaggio"
    } else {
        "domanda"
    }
}

pub fn threads(messages: &[Message]) -> serde_json::Value {
    let ids: Vec<u64> = messages.iter().map(|m| m.id).collect();
    let mut roots = Vec::new();
    for root in messages {
        if root
            .in_risposta_a
            .is_some_and(|parent| ids.contains(&parent))
        {
            continue;
        }
        let replies: Vec<serde_json::Value> = messages
            .iter()
            .filter(|m| m.in_risposta_a == Some(root.id))
            .map(|m| {
                serde_json::json!({
                    "id": m.id, "da": m.da, "a": m.a, "testo": m.testo,
                    "inRispostaA": m.in_risposta_a, "ts": m.ts, "letto": m.letto,
                    "tipo": message_kind(m),
                })
            })
            .collect();
        roots.push(serde_json::json!({
            "id": root.id,
            "tipo": message_kind(root),
            "radice": {
                "id": root.id, "da": root.da, "a": root.a, "testo": root.testo,
                "inRispostaA": root.in_risposta_a, "ts": root.ts, "letto": root.letto,
                "tipo": message_kind(root),
            },
            "risposte": replies,
        }));
    }
    serde_json::Value::Array(roots)
}

/// Messages that ask a question and have no reply yet, with their age.
pub fn unanswered(messages: &[Message]) -> Vec<(Message, u64)> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    let mut out = Vec::new();
    for row in messages {
        if row.in_risposta_a.is_some() || row.a.is_empty() || row.a == "tutti" {
            continue;
        }
        if !requires_answer(&row.testo) {
            continue;
        }
        if messages
            .iter()
            .any(|other| other.in_risposta_a == Some(row.id) && other.da != row.da)
        {
            continue;
        }
        let Some(ts) = parse_iso(&row.ts.replace(' ', "T")) else {
            continue;
        };
        let minutes = ((now - ts).max(0) / 60) as u64;
        out.push((row.clone(), minutes));
    }
    out
}

pub fn current_agent(come: Option<&str>) -> String {
    if let Ok(value) = std::env::var("TEAMSWARM_AGENTE")
        && !value.trim().is_empty()
    {
        return value.trim().to_string();
    }
    if let Some(value) = come
        && !value.trim().is_empty()
    {
        return value.trim().to_string();
    }
    "agente".to_string()
}

/// `teamswarm --scrivi-a <agente|tutti> "testo" [--rispondi-a id] [--come nome]`
pub fn cli_scrivi_a(cache: &Path, args: &[String]) -> Result<(), String> {
    let mut come: Option<String> = None;
    let mut reply: Option<u64> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--come" => {
                come = args.get(index + 1).cloned();
                index += 2;
            }
            "--rispondi-a" => {
                let value = args.get(index + 1).cloned().unwrap_or_default();
                reply = value.parse::<u64>().ok();
                index += 2;
            }
            value if value.starts_with("--") => {
                index += 1;
            }
            value => {
                positional.push(value.to_string());
                index += 1;
            }
        }
    }
    let Some(target) = positional.first() else {
        return Err(
            "uso: teamswarm --scrivi-a <agente|tutti> \"testo\" [--rispondi-a <id>]".to_string(),
        );
    };
    let text = positional[1..].join(" ");
    if text.trim().is_empty() {
        return Err(
            "uso: teamswarm --scrivi-a <agente|tutti> \"testo\" [--rispondi-a <id>]".to_string(),
        );
    }
    let sender = current_agent(come.as_deref());
    let row = write_message(cache, &sender, target, &text, reply)?;
    println!("messaggio #{} consegnato a {}", row.id, row.a);
    Ok(())
}

pub fn cli_posta(cache: &Path, args: &[String]) -> Result<(), String> {
    let agent = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .cloned()
        .unwrap_or_else(|| current_agent(None));
    let mut shown = 0usize;
    for row in read_messages(cache) {
        if row.a == agent || row.a == "tutti" {
            let reply = row
                .in_risposta_a
                .map(|v| format!(" (risposta a #{v})"))
                .unwrap_or_default();
            println!(
                "[bacheca da {} #{}] {} -> {}{reply}: {}",
                row.da, row.id, row.da, row.a, row.testo
            );
            shown += 1;
        }
    }
    if shown == 0 {
        println!("nessun messaggio per {agent}");
    }
    Ok(())
}

pub fn cli_bacheca(cache: &Path) -> Result<(), String> {
    let rows = read_messages(cache);
    println!("{} messaggi in bacheca", rows.len());
    for row in rows.iter().rev().take(20).rev() {
        println!(
            "#{} [{}] {} -> {}: {}",
            row.id,
            message_kind(row),
            row.da,
            row.a,
            row.testo.chars().take(120).collect::<String>()
        );
    }
    Ok(())
}

/// Open or claimed tasks across the noticeboard (`bacheca/<progetto>/compiti/*.json`).
pub fn compiti_in_corso(radice: Option<&Path>, progetto: Option<&str>) -> Vec<serde_json::Value> {
    let base = radice
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("TEAMSWARM_BACHECA").map(std::path::PathBuf::from))
        .unwrap_or_else(|| crate::paths::cache_dir().join("bacheca"));
    let cartelle: Vec<String> = match progetto {
        Some(p) => vec![p.to_string()],
        None => {
            let Ok(entries) = std::fs::read_dir(&base) else {
                return Vec::new();
            };
            let mut names: Vec<String> = entries
                .filter_map(Result::ok)
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect();
            names.sort();
            names
        }
    };
    let mut compiti = Vec::new();
    for nome in cartelle {
        let dir = base.join(&nome).join("compiti");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<std::path::PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("json"))
            .collect();
        files.sort();
        for f in files {
            let Ok(testo) = std::fs::read_to_string(&f) else {
                continue;
            };
            let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&testo) else {
                continue;
            };
            let stato = val
                .get("stato")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if stato == "aperto" || stato == "preso" {
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("progetto".into(), serde_json::json!(nome));
                }
                compiti.push(val);
            }
        }
    }
    compiti
}

/// Task currently in a worker's name (owner matches name, address or owner alias).
pub fn compito_di_operaio(
    compiti: &[serde_json::Value],
    nome: &str,
    address: &str,
    proprietario: &str,
) -> Option<serde_json::Value> {
    let mut nomi: Vec<String> = Vec::new();
    for v in [nome, address, proprietario] {
        if !v.is_empty() {
            let l = v.to_lowercase();
            if !nomi.contains(&l) {
                nomi.push(l);
            }
        }
    }
    if nomi.is_empty() {
        return None;
    }
    for c in compiti {
        let stato = c
            .get("stato")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if stato == "fatto" || stato == "bloccato" {
            continue;
        }
        let prop = c
            .get("proprietario")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim()
            .to_lowercase();
        if !prop.is_empty() && nomi.contains(&prop) {
            return Some(c.clone());
        }
    }
    None
}

pub fn iso_now() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    format_iso(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_keep_shape_and_threads() {
        let dir = tempfile::tempdir().unwrap();
        let first = write_message(dir.path(), "alpha", "beta", "Fatto? dimmi", None).unwrap();
        let second = write_message(dir.path(), "beta", "alpha", "si", Some(first.id)).unwrap();
        assert_eq!(first.id, 1);
        assert_eq!(second.in_risposta_a, Some(1));
        let rows = read_messages(dir.path());
        assert_eq!(rows.len(), 2);
        let json = threads(&rows);
        let list = json.as_array().cloned().unwrap_or_default();
        assert_eq!(list.len(), 1);
        assert_eq!(
            list[0].get("tipo").and_then(|v| v.as_str()),
            Some("domanda")
        );
        let raw = std::fs::read_to_string(messages_path(dir.path())).unwrap();
        assert!(raw.contains("\"inRispostaA\":1"));
    }

    #[test]
    fn secrets_are_filtered_and_long_text_truncated() {
        let dir = tempfile::tempdir().unwrap();
        let long = "x".repeat(700);
        let row = write_message(dir.path(), "a", "b", &long, None).unwrap();
        assert_eq!(row.testo.chars().count(), MASSIMO_MESSAGGIO);
        let secret = write_message(dir.path(), "a", "b", "password=abc", None).unwrap();
        assert_eq!(secret.testo, "[segreto rimosso]");
    }

    #[test]
    fn empty_target_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        assert!(write_message(dir.path(), "a", "", "x", None).is_err());
        assert!(write_message(dir.path(), "bad name", "b", "x", None).is_err());
    }
}
