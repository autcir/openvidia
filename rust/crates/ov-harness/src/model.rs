//! Native model selection for TeamSwarm workers.
//!
//! The native harness uses the same OpenCode model identifiers, provider
//! configuration and cache files as the Node TeamSwarm: `~/.config/opencode/
//! opencode.json`, `~/.cache/teamswarm/sonda.json`, `banco.json` and
//! `provider-stato.json`. Only free models can be picked automatically.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::order::is_free_model;
use crate::paths::{cache_dir, home_dir};

pub const SONDA_MINUTES: u64 = 60;

#[derive(Clone, Debug)]
pub struct ModelChoice {
    pub model: String,
    pub reason: String,
}

pub fn parse_iso(text: &str) -> Option<i64> {
    let text = text.trim();
    let bytes = text.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let year: i64 = text.get(0..4)?.parse().ok()?;
    let month: i64 = text.get(5..7)?.parse().ok()?;
    let day: i64 = text.get(8..10)?.parse().ok()?;
    let hour: i64 = text.get(11..13)?.parse().ok()?;
    let minute: i64 = text.get(14..16)?.parse().ok()?;
    let second: i64 = text.get(17..19)?.parse().ok()?;
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

pub fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    format_iso(secs)
}

pub fn format_iso(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

fn read_json(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

/// All model identifiers configured in OpenCode, in configuration order.
pub fn configured_models(opencode_config: &Path) -> Vec<String> {
    let root = read_json(opencode_config);
    let mut models = Vec::new();
    let Some(providers) = root.get("provider").and_then(Value::as_object) else {
        return models;
    };
    for (provider, value) in providers {
        let Some(entries) = value.get("models").and_then(Value::as_object) else {
            continue;
        };
        for model in entries.keys() {
            let full = format!("{provider}/{model}");
            if is_free_model(&full)
                && crate::sonda::modello_di_chat(&full)
                && !models.contains(&full)
            {
                models.push(full);
            }
        }
    }
    models
}

#[derive(Default)]
struct SondaInfo {
    fresh_ok: bool,
    fresh_bad: bool,
}

fn model_entry<'a>(root: &'a Value, model: &str) -> Option<&'a Value> {
    root.get("modelli")
        .and_then(Value::as_object)
        .and_then(|map| map.get(model))
}

fn sonda_state(sonda: &Value, model: &str, now: i64) -> SondaInfo {
    let Some(entry) = model_entry(sonda, model) else {
        return SondaInfo::default();
    };
    let quando = entry
        .get("quando")
        .and_then(Value::as_str)
        .and_then(parse_iso)
        .unwrap_or(0);
    let ok = entry.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let tipo = entry.get("tipo").and_then(Value::as_str).unwrap_or("");
    let fresh = now >= quando - 60 && now - quando < (SONDA_MINUTES as i64) * 60;
    if !fresh {
        return SondaInfo::default();
    }
    if ok {
        SondaInfo {
            fresh_ok: true,
            fresh_bad: false,
        }
    } else if tipo == "occupato" {
        let retry = entry
            .get("riprovaDopo")
            .and_then(Value::as_str)
            .and_then(parse_iso)
            .unwrap_or(quando + 600);
        SondaInfo {
            fresh_ok: false,
            fresh_bad: now < retry,
        }
    } else {
        SondaInfo {
            fresh_ok: false,
            fresh_bad: true,
        }
    }
}

fn unavailable(provider_state: &Value, model: &str, now: i64) -> bool {
    let Some(entry) = model_entry(provider_state, model) else {
        return false;
    };
    if entry.get("quotaFinita").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    if let Some(until) = entry
        .get("ripartiAlle")
        .and_then(Value::as_str)
        .and_then(parse_iso)
        && until > now
    {
        return true;
    }
    false
}

pub fn role_for_order(order: &crate::order::Order) -> &'static str {
    match order.kind.as_str() {
        "file" => "file",
        "difficile" => "difficile",
        "agente" => "agente",
        "revisione" => "revisione",
        "testo" => "testo",
        "3d" => "3d",
        "scena" => "scena",
        _ => {
            if order.files.len() > 1 {
                "agente"
            } else {
                "file"
            }
        }
    }
}

fn bench_score(banco: &Value, model: &str, role: &str) -> Option<f64> {
    let entry = model_entry(banco, model)?;
    if let Some(score) = entry
        .pointer(&format!("/ruoli/{role}/punteggio"))
        .and_then(Value::as_f64)
        && score > 0.0
    {
        return Some(score);
    }
    entry.get("punteggio").and_then(Value::as_f64)
}

fn bench_seconds(banco: &Value, model: &str, role: &str) -> f64 {
    let Some(entry) = model_entry(banco, model) else {
        return 9999.0;
    };
    entry
        .pointer(&format!("/ruoli/{role}/secondi"))
        .and_then(Value::as_f64)
        .or_else(|| entry.get("secondi").and_then(Value::as_f64))
        .unwrap_or(9999.0)
}

/// Pick a free model from the configured OpenCode list and TeamSwarm caches.
/// Returns the chosen model and a readable reason for the RAPPORTO and logs.
pub fn select_model(
    order: &crate::order::Order,
    cache: &Path,
    opencode_config: &Path,
) -> Option<ModelChoice> {
    if order.model != "auto" {
        return Some(ModelChoice {
            model: order.model.clone(),
            reason: format!("model named in the order: {}", order.model),
        });
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    let configured = configured_models(opencode_config);
    let sonda = read_json(&cache.join("sonda.json"));
    let banco = read_json(&cache.join("banco.json"));
    let provider_state = read_json(&cache.join("provider-stato.json"));
    let role = role_for_order(order);
    let mut candidates: Vec<(f64, f64, bool, String)> = Vec::new();
    for model in &configured {
        if unavailable(&provider_state, model, now) {
            continue;
        }
        let state = sonda_state(&sonda, model, now);
        if state.fresh_bad {
            continue;
        }
        let score = bench_score(&banco, model, role).unwrap_or(-1.0);
        let seconds = bench_seconds(&banco, model, role);
        candidates.push((score, seconds, state.fresh_ok, model.clone()));
    }
    if candidates.is_empty() {
        // OpenCode lists its own free models without a configuration: one is worth a try, once.
        let own = "opencode/deepseek-v4.1-flash-free";
        let tried =
            unavailable(&provider_state, own, now) || sonda_state(&sonda, own, now).fresh_bad;
        return (configured.is_empty() && !tried).then(|| ModelChoice {
            model: own.to_string(),
            reason: format!("auto: OpenCode has no model configured, trying its own «{own}»"),
        });
    }
    candidates.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| b.0.total_cmp(&a.0))
            .then_with(|| a.1.total_cmp(&b.1))
            .then_with(|| a.3.cmp(&b.3))
    });
    let (score, seconds, fresh, model) = candidates.remove(0);
    let reason = if fresh {
        format!(
            "auto: «{model}» is available and answered a moment ago (quality {:.2}, {} s, role {role})",
            score.max(0.0),
            seconds
        )
    } else if score >= 0.0 {
        format!(
            "auto: «{model}» is available, quality {:.2} in the bench (role {role})",
            score
        )
    } else {
        format!("auto: «{model}» is configured and free, not measured yet")
    };
    Some(ModelChoice { model, reason })
}

/// True when `sonda.json` has a fresh successful probe for the model.
pub fn sonda_fresh_ok(cache: &Path, model: &str) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    let sonda = read_json(&cache.join("sonda.json"));
    sonda_state(&sonda, model, now).fresh_ok
}

/// Record a successful probe in `sonda.json`.
pub fn mark_probe_ok(cache: &Path, model: &str, seconds: f64) {
    let path = cache.join("sonda.json");
    let mut root = read_json(&path);
    if !root.is_object() {
        root = serde_json::json!({"versione": 1, "modelli": {}});
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    if let Some(models) = root.get_mut("modelli").and_then(Value::as_object_mut) {
        models.insert(
            model.to_string(),
            serde_json::json!({
                "ok": true,
                "secondi": seconds,
                "errore": "",
                "quando": format_iso(now),
            }),
        );
    }
    if let Ok(text) = serde_json::to_string_pretty(&root) {
        let _ = std::fs::create_dir_all(cache);
        let _ = std::fs::write(&path, text);
    }
}

/// Record one probe outcome (ok or broken) in `sonda.json`.
pub fn record_probe(cache: &Path, model: &str, ok: bool, seconds: f64, error: &str) {
    if ok {
        mark_probe_ok(cache, model, seconds);
        return;
    }
    let path = cache.join("sonda.json");
    let mut root = read_json(&path);
    if !root.is_object() {
        root = serde_json::json!({"versione": 1, "modelli": {}});
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    let lower = error.to_lowercase();
    let occupied = lower.contains("429")
        || lower.contains("rate limit")
        || lower.contains("quota")
        || lower.contains("usage limit")
        || lower.contains("retry");
    if let Some(models) = root.get_mut("modelli").and_then(Value::as_object_mut) {
        models.insert(
            model.to_string(),
            serde_json::json!({
                "ok": false,
                "secondi": seconds,
                "errore": error.chars().take(240).collect::<String>(),
                "quando": format_iso(now),
                "tipo": if occupied { "occupato" } else { "errore_modello" },
            }),
        );
    }
    if let Ok(text) = serde_json::to_string_pretty(&root) {
        let _ = std::fs::create_dir_all(cache);
        let _ = std::fs::write(&path, text);
    }
}

/// Mark a model as broken in `sonda.json` after a fast failure, mirroring TeamSwarm.
pub fn mark_broken(cache: &Path, model: &str, reason: &str) {
    let path = cache.join("sonda.json");
    let mut root = read_json(&path);
    if !root.is_object() {
        root = serde_json::json!({"versione": 1, "modelli": {}});
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    if let Some(models) = root.get_mut("modelli").and_then(Value::as_object_mut) {
        let previous = models.get(model).cloned().unwrap_or(Value::Null);
        let entry = serde_json::json!({
            "ok": false,
            "secondi": previous.get("secondi").and_then(Value::as_f64).unwrap_or(0.0),
            "errore": reason.chars().take(240).collect::<String>(),
            "quando": format_iso(now),
            "tipo": "errore_modello",
        });
        models.insert(model.to_string(), entry);
    }
    if let Ok(text) = serde_json::to_string_pretty(&root)
        && let Some(parent) = path.parent()
    {
        let _ = std::fs::create_dir_all(parent);
        let _ = std::fs::write(&path, text);
    }
}

/// Append one outcome row to `provider-stato.json` (quota/reset state).
pub fn register_provider_outcome(cache: &Path, model: &str, failed: bool, reason: &str) {
    let path = cache.join("provider-stato.json");
    let mut root = read_json(&path);
    if !root.is_object() {
        root = serde_json::json!({"giorno": "", "modelli": {}});
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    let today = format_iso(now)[..10].to_string();
    if root.get("giorno").and_then(Value::as_str) != Some(today.as_str()) {
        root["giorno"] = Value::String(today);
    }
    if let Some(models) = root.get_mut("modelli").and_then(Value::as_object_mut) {
        let entry = models
            .entry(model.to_string())
            .or_insert_with(|| serde_json::json!({}));
        let attempts = entry.get("tentativi").and_then(Value::as_u64).unwrap_or(0) + 1;
        entry["tentativi"] = serde_json::json!(attempts);
        if failed {
            let errors = entry.get("errori").and_then(Value::as_u64).unwrap_or(0) + 1;
            entry["errori"] = serde_json::json!(errors);
            entry["ultimoMotivo"] = Value::String(reason.chars().take(160).collect());
        } else {
            let ok = entry.get("riusciti").and_then(Value::as_u64).unwrap_or(0) + 1;
            entry["riusciti"] = serde_json::json!(ok);
            entry["ultimoMotivo"] = Value::String(String::new());
        }
    }
    if let Ok(text) = serde_json::to_string_pretty(&root) {
        let _ = std::fs::create_dir_all(cache);
        let _ = std::fs::write(&path, text);
    }
}

/// Default locations used by the CLI. The worker inherits `OPENCODE_CONFIG_DIR`, so the list of
/// models comes from the same place.
pub fn opencode_config_path() -> PathBuf {
    config_path_from(std::env::var_os("OPENCODE_CONFIG_DIR").map(PathBuf::from))
}

fn config_path_from(config_dir: Option<PathBuf>) -> PathBuf {
    if let Some(file) = config_dir
        .map(|dir| dir.join("opencode.json"))
        .filter(|file| file.is_file())
    {
        return file;
    }
    home_dir()
        .join(".config")
        .join("opencode")
        .join("opencode.json")
}

pub fn default_cache() -> PathBuf {
    cache_dir()
}

/// Provider prefix of a model id (`openvidia/...` -> `openvidia`).
pub fn provider_of(model: &str) -> String {
    model.split('/').next().unwrap_or(model).to_string()
}

/// Count how many workers already use each provider, for balanced auto selection.
pub fn provider_load(models: &[String]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for model in models {
        *counts.entry(provider_of(model)).or_insert(0) += 1;
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_round_trips() {
        assert_eq!(parse_iso("2026-12-19T16:00:00Z"), Some(1_797_696_000));
        assert_eq!(format_iso(1_797_696_000), "2026-12-19T16:00:00Z");
        assert!(parse_iso("bad").is_none());
    }

    #[test]
    fn automatic_choice_never_lists_a_model_that_cannot_chat() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("opencode.json");
        std::fs::write(
            &config,
            r#"{"provider":{"experiential":{"models":{"gpt-6-luna-decisions:free":{},"clef:free":{},"deepseek-v4.1-flash:free":{}}}}}"#,
        )
        .unwrap();
        assert_eq!(
            configured_models(&config),
            vec!["experiential/deepseek-v4.1-flash:free".to_string()]
        );
    }

    #[test]
    fn models_come_from_the_configuration_the_worker_uses() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("opencode.json");
        let default = config_path_from(None);
        assert_eq!(config_path_from(Some(dir.path().to_path_buf())), default);
        std::fs::write(&file, "{}").unwrap();
        assert_eq!(config_path_from(Some(dir.path().to_path_buf())), file);
    }

    #[test]
    fn selection_prefers_sonda_ok_and_skips_broken() {
        let dir = tempfile::tempdir().unwrap();
        let opencode = dir.path().join("opencode.json");
        std::fs::write(
            &opencode,
            r#"{"provider":{"openvidia":{"models":{"a":{"id":"a"},"b":{"id":"b"}}},"opencode":{"models":{"deepseek-v4.1-flash-free":{"id":"x"}}}}}"#,
        )
        .unwrap();
        let cache = dir.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        std::fs::write(
            cache.join("sonda.json"),
            serde_json::json!({"modelli": {
                "openvidia/a": {"ok": true, "quando": format_iso(now - 30)},
                "openvidia/b": {"ok": false, "errore": "x", "quando": format_iso(now - 30)}
            }})
            .to_string(),
        )
        .unwrap();
        let order = crate::order::parse_order(
            "r.md",
            "---\nmodello: auto\ntipo: file\nfile:\n  - a.rs\n---\nGOAL: x\n\n1. y\n\nCHECK:\n- z\n",
        )
        .unwrap();
        let choice = select_model(&order, &cache, &opencode).unwrap();
        assert_eq!(
            choice.model,
            "openvidea/a".replace("openvidea", "openvidia")
        );
    }

    /// The fixed model used to come back after it had just failed, four times in a row.
    #[test]
    fn a_model_that_just_failed_is_not_offered_again() {
        let dir = tempfile::tempdir().unwrap();
        let opencode = dir.path().join("opencode.json");
        let order = crate::order::Order {
            model: "auto".into(),
            kind: "file".into(),
            ..Default::default()
        };
        let first = select_model(&order, dir.path(), &opencode).unwrap();
        mark_broken(dir.path(), &first.model, "free usage limit");
        assert!(select_model(&order, dir.path(), &opencode).is_none());

        std::fs::write(
            &opencode,
            r#"{"provider":{"openvidia":{"models":{"openvidia":{}}}}}"#,
        )
        .unwrap();
        let next = select_model(&order, dir.path(), &opencode).unwrap();
        assert_eq!(next.model, "openvidia/openvidia");
        mark_broken(dir.path(), &next.model, "timeout");
        assert!(select_model(&order, dir.path(), &opencode).is_none());
    }
}
