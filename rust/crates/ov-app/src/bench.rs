//! Daily model bench from the Team plugin cache.
//!
//! The Team bench job writes `~/.cache/teamswarm/banco.json` (quality on real
//! coding tasks, one sample per model) and the daily ranking writes
//! `~/.cache/modelli-migliori-oggi.json`. The proxy only reads them: the
//! dashboard shows the same quality the Team Bench tab does, plus the age of
//! the run, so an old or missing bench is visible instead of silent.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// The bench job runs once a day; a result older than this is shown as stale.
pub const FRESH_HOURS: u64 = 24;

/// The Team plugin for Herdr writes under `~/.cache/squadra`; the teamswarm
/// bench writes the same file under `~/.cache/teamswarm`. Read whichever exists.
pub fn default_paths(home: &Path) -> (PathBuf, PathBuf) {
    let squadra = home.join(".cache").join("squadra").join("banco.json");
    let teamswarm = home.join(".cache").join("teamswarm").join("banco.json");
    let banco = if squadra.exists() { squadra } else { teamswarm };
    (
        banco,
        home.join(".cache").join("modelli-migliori-oggi.json"),
    )
}

/// The bench and the ranking name an OpenVidia model `openvidia/<id>`; the
/// proxy traffic records `<id>`. One row per served model.
fn served(model: &str) -> &str {
    model.strip_prefix("openvidia/").unwrap_or(model)
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn read_json(path: &Path) -> (Option<Value>, Option<String>, Option<u64>) {
    let updated = fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|since| since.as_secs());
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == ErrorKind::NotFound => return (None, None, updated),
        Err(error) => return (None, Some(error.to_string()), updated),
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(value) => (Some(value), None, updated),
        Err(error) => (None, Some(format!("invalid JSON: {error}")), updated),
    }
}

fn fresh(updated: Option<u64>, now_s: u64) -> Option<bool> {
    updated.map(|when| now_s.saturating_sub(when) < FRESH_HOURS * 3_600)
}

/// Finished tasks below which the time of a model says nothing.
const TIMED_TASKS: usize = 3;

/// How a model did in time on the hard tasks, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Pace {
    Timed,
    /// Too few tasks to know.
    Unknown,
    /// It left a task unfinished: that is no answer, not a slow one.
    Expired,
}

/// The pace, and the seconds for one task when they are known: some models had more tasks than others.
fn pace(hard: &Value) -> (Pace, f64) {
    let tasks: Vec<&Value> = hard
        .get("dettaglio")
        .and_then(Value::as_object)
        .map(|tasks| tasks.values().collect())
        .unwrap_or_default();
    // `6/8` is an answer with two errors; `0/0` and words are a task that did not end.
    let finished = |task: &&&Value| {
        let of = task.as_str().and_then(|text| text.split_once('/'));
        of.is_some_and(|(_, all)| all.parse::<u32>().is_ok_and(|all| all > 0))
    };
    let done = tasks.iter().filter(finished).count();
    if done < tasks.len() {
        return (Pace::Expired, f64::MAX);
    }
    match hard.get("secondi").and_then(number) {
        Some(seconds) if done >= TIMED_TASKS => (Pace::Timed, seconds / done as f64),
        _ => (Pace::Unknown, f64::MAX),
    }
}

/// Models with a score on the hard tasks of the bench: first those that finished them all, the
/// quickest ahead, and last those that left one unfinished. The caller decides which score is
/// enough: past it, a client that waits is served by who ends in time.
/// Models of other providers are left out: a question goes there only when a person says so.
pub fn hard_scores(banco: &Path) -> Vec<(String, f64)> {
    let (data, _, _) = read_json(banco);
    let Some(models) = data
        .as_ref()
        .and_then(|data| data.get("modelli"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let mut scored: Vec<(String, f64, (Pace, f64))> = models
        .iter()
        .filter_map(|(model, info)| {
            let id = model.strip_prefix("openvidia/")?;
            let own = crate::providers::resolve(id).0 == crate::providers::ProviderId::Nim;
            let hard = info.get("ruoli")?.get("difficile")?;
            let score = hard.get("punteggio").and_then(number)?;
            (own && id.contains('/') && score > 0.0).then(|| (id.to_string(), score, pace(hard)))
        })
        .collect();
    scored.sort_by(|(_, a_score, a), (_, b_score, b)| {
        let pace = a.0.cmp(&b.0).then(a.1.total_cmp(&b.1));
        pace.then(b_score.total_cmp(a_score))
    });
    scored.into_iter().map(|(m, score, _)| (m, score)).collect()
}

#[derive(Default)]
struct Row {
    quality: Option<f64>,
    quality_source: &'static str,
    quality_when: String,
    seconds: Option<f64>,
    ranking_score: Option<f64>,
}

/// Read the two cache files and merge them per served model. Missing files are
/// not errors: the dashboard still has the live traffic. A corrupt file is
/// reported next to the other source, which stays usable.
pub fn load(banco: &Path, ranking: &Path, now_s: u64) -> Value {
    let (banco_data, banco_error, banco_updated) = read_json(banco);
    let (ranking_data, ranking_error, ranking_updated) = read_json(ranking);
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    let mut banco_models = 0;
    let mut ranking_models = 0;

    if let Some(models) = banco_data
        .as_ref()
        .and_then(|data| data.get("modelli"))
        .and_then(Value::as_object)
    {
        for (model, info) in models {
            // The teamswarm cache also holds models from other providers
            // (openrouter-free, experiential, ...). OpenVidia only serves its own.
            if !model.starts_with("openvidia/") {
                continue;
            }
            // The dashboard writes its own `openvidia` auto-select entry; it is
            // not a model the proxy serves, so it must not reach the board.
            let id = served(model);
            if id == "openvidia" {
                continue;
            }
            banco_models += 1;
            let row = rows.entry(id.to_string()).or_default();
            row.quality = info.get("punteggio").and_then(number);
            row.quality_source = "bench";
            row.quality_when = text(info, "quando").to_string();
            row.seconds = info.get("secondi").and_then(number);
        }
    }

    let ranking_when = ranking_data
        .as_ref()
        .map(|data| text(data, "generated_at"))
        .unwrap_or_default();
    let ranking_items: &[Value] = ranking_data
        .as_ref()
        .and_then(|data| data.get("ranking"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();

    for item in ranking_items {
        let model = text(item, "opencode");
        if !model.starts_with("openvidia/") {
            continue;
        }
        let id = served(model);
        if id == "openvidia" {
            continue;
        }
        ranking_models += 1;
        let row = rows.entry(id.to_string()).or_default();
        let score = item.get("score").and_then(number);
        row.ranking_score = score;
        if row.quality.is_none() {
            row.quality = score;
            row.quality_source = "ranking";
            row.quality_when = ranking_when.to_string();
        }
        if row.seconds.is_none() {
            row.seconds = item.get("avg_seconds").and_then(number);
        }
    }

    let mut merged: Vec<(String, Row)> = rows.into_iter().collect();
    merged.sort_by(|(a_id, a), (b_id, b)| {
        b.quality
            .unwrap_or(-1.0)
            .total_cmp(&a.quality.unwrap_or(-1.0))
            .then_with(|| a_id.cmp(b_id))
    });
    let models: Vec<Value> = merged
        .into_iter()
        .map(|(model, row)| {
            json!({
                "model": model,
                "quality": row.quality,
                "quality_source": row.quality_source,
                "quality_when": row.quality_when,
                "seconds": row.seconds,
                "ranking_score": row.ranking_score,
            })
        })
        .collect();

    let bench = json!({
        "updated_epoch_s": banco_updated,
        "fresh": fresh(banco_updated, now_s),
        "models": banco_models,
        "error": banco_error,
    });
    let ranking = json!({
        "updated_epoch_s": ranking_updated,
        "fresh": fresh(ranking_updated, now_s),
        "models": ranking_models,
        "error": ranking_error,
    });

    json!({"bench": bench, "ranking": ranking, "models": models})
}

pub fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_dir() -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "ov-bench-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn time_counts_from_three_finished_tasks_and_an_unfinished_one_goes_last() {
        let hard = |score: f64, seconds: u32, tasks: &[&str]| {
            let tasks: serde_json::Map<String, Value> = tasks
                .iter()
                .enumerate()
                .map(|(n, task)| (n.to_string(), json!(task)))
                .collect();
            json!({"ruoli": {"difficile": {
                "punteggio": score, "secondi": seconds, "dettaglio": tasks}}})
        };
        let path = std::env::temp_dir().join(format!("ov-pace-{}.json", std::process::id()));
        let bench = json!({"modelli": {
            "openvidia/a/expired": hard(1.0, 10, &["8/8", "8/8", "8/8", "0/0"]),
            "openvidia/a/broken": hard(0.9, 5, &["8/8", "non misurato", "8/8"]),
            "openvidia/a/once": hard(1.0, 1, &["8/8"]),
            "openvidia/a/three": hard(1.0, 300, &["8/8", "8/8", "8/8"]),
            "openvidia/a/five": hard(0.8, 350, &["8/8", "8/8", "8/8", "4/8", "0/8"]),
        }});
        std::fs::write(&path, bench.to_string()).unwrap();
        let order: Vec<String> = hard_scores(&path).into_iter().map(|(m, _)| m).collect();
        std::fs::remove_file(&path).unwrap();
        // Five tasks in 350 seconds are quicker than three in 300.
        let expected = ["a/five", "a/three", "a/once", "a/expired", "a/broken"];
        assert_eq!(order, expected);
    }

    #[test]
    fn joins_prefixed_bench_and_ranking_rows_with_the_served_model() {
        let dir = temp_dir();
        let banco = dir.join("banco.json");
        let ranking = dir.join("ranking.json");
        fs::write(
            &banco,
            r#"{"modelli":{"openvidia/nvidia/model-a":{"punteggio":0.82,"secondi":40,"quando":"2026-12-10T07:00:00Z"}}}"#,
        )
        .unwrap();
        fs::write(
            &ranking,
            r#"{"generated_at":"2026-12-12T01:00","ranking":[{"opencode":"openvidia/nvidia/model-a","score":0.7,"avg_seconds":12},{"opencode":"opencode/free-model","score":0.95}]}"#,
        )
        .unwrap();

        let now = fs::metadata(&banco)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 60;
        let value = load(&banco, &ranking, now);
        let models = value["models"].as_array().unwrap();
        // The ranking also names a non-OpenVidia model: OpenVidia does not
        // benchmark it, so it must not appear.
        assert_eq!(models.len(), 1);
        assert_eq!(models[0]["model"], "nvidia/model-a");
        assert_eq!(models[0]["quality"], 0.82);
        assert_eq!(models[0]["quality_source"], "bench");
        assert_eq!(models[0]["ranking_score"], 0.7);
        assert_eq!(models[0]["seconds"].as_f64(), Some(40.0));
        assert_eq!(value["bench"]["models"], 1);
        assert_eq!(value["ranking"]["models"], 1);
        assert_eq!(value["bench"]["fresh"], true);
        assert_eq!(value["bench"]["error"], Value::Null);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_models_from_other_providers_are_ignored() {
        let dir = temp_dir();
        let banco = dir.join("banco.json");
        let ranking = dir.join("ranking.json");
        fs::write(
            &banco,
            r#"{"modelli":{"experiential/gpt-6-luna:free":{"punteggio":1,"secondi":500},"openvidia/nvidia/model-a":{"punteggio":0.82,"secondi":40}}}"#,
        )
        .unwrap();
        fs::write(
            &ranking,
            r#"{"generated_at":"2026-12-12T01:00","ranking":[{"opencode":"experiential/gpt-6-luna:free","score":1}]}"#,
        )
        .unwrap();
        let value = load(&banco, &ranking, now_s());
        let models = value["models"].as_array().unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0]["model"], "nvidia/model-a");
        assert_eq!(value["bench"]["models"], 1);
        assert_eq!(value["ranking"]["models"], 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_files_are_not_an_error_and_fresh_is_null() {
        let dir = temp_dir();
        let value = load(&dir.join("missing.json"), &dir.join("none.json"), now_s());
        assert_eq!(value["models"], json!([]));
        assert_eq!(value["bench"]["fresh"], Value::Null);
        assert_eq!(value["ranking"]["fresh"], Value::Null);
        assert_eq!(value["bench"]["error"], Value::Null);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrupt_file_is_reported_without_losing_the_other() {
        let dir = temp_dir();
        let banco = dir.join("banco.json");
        let ranking = dir.join("ranking.json");
        fs::write(&banco, "{not json").unwrap();
        fs::write(
            &ranking,
            r#"{"generated_at":"2026-12-12T01:00","ranking":[{"opencode":"openvidia/nvidia/model-a","score":0.7}]}"#,
        )
        .unwrap();

        let value = load(&banco, &ranking, now_s());
        assert!(value["bench"]["error"].as_str().unwrap().contains("JSON"));
        assert_eq!(value["models"][0]["model"], "nvidia/model-a");
        assert_eq!(value["models"][0]["quality"], 0.7);
        assert_eq!(value["models"][0]["quality_source"], "ranking");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_dashboard_auto_select_entry_is_not_a_served_model() {
        let dir = temp_dir();
        let banco = dir.join("banco.json");
        let ranking = dir.join("ranking.json");
        fs::write(
            &banco,
            r#"{"modelli":{"openvidia/openvidia":{"punteggio":0.99,"secondi":1},"openvidia/nvidia/model-a":{"punteggio":0.82,"secondi":40}}}"#,
        )
        .unwrap();
        fs::write(
            &ranking,
            r#"{"generated_at":"2026-12-12T01:00","ranking":[{"opencode":"openvidia/openvidia","score":0.99},{"opencode":"openvidia/nvidia/model-a","score":0.7}]}"#,
        )
        .unwrap();

        let value = load(&banco, &ranking, now_s());
        let models = value["models"].as_array().unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0]["model"], "nvidia/model-a");
        assert_eq!(value["bench"]["models"], 1);
        assert_eq!(value["ranking"]["models"], 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_bench_is_older_than_a_day() {
        let dir = temp_dir();
        let banco = dir.join("banco.json");
        fs::write(&banco, r#"{"modelli":{}}"#).unwrap();
        let updated = fs::metadata(&banco)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let value = load(
            &banco,
            &dir.join("none.json"),
            updated + FRESH_HOURS * 3_600 + 1,
        );
        assert_eq!(value["bench"]["fresh"], false);
        let _ = fs::remove_dir_all(&dir);
    }
}
