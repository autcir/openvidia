//! Native TeamSwarm guard (`--guardia --una-volta`).
//!
//! One deterministic pass over the native workers: keeps the same log line
//! shape (`<iso> <name> regola <id>: <text>`) and state files
//! (`guardia.log`, `richiami.jsonl`, `chiusi.log`, `guardia-stato.json`,
//! `stato.md`) as the Node TeamSwarm. Reminders are queued in the noticeboard
//! instead of typing into an interactive terminal because workers are headless.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::bacheca;
use crate::model::now_iso;
use crate::paths::run_git;
use crate::state::{self, WorkerStatus};
use crate::status;

pub const MINUTI_NON_SALVATI: u64 = 15;
pub const MINUTI_IDLE: u64 = 10;
pub const MINUTI_INTERVALLO_RICHIAMO: u64 = 10;
pub const MASSIMO_RICHIAMI: u64 = 3;
pub const MINUTI_LIBERO_KILL: u64 = 15;

#[derive(Clone, Debug)]
pub struct GuardOptions {
    pub cache_dir: PathBuf,
    pub state_dir: PathBuf,
    pub solo_leggi: bool,
    pub richiama: bool,
}

fn read_json(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

fn write_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(value) {
        let _ = std::fs::write(path, format!("{text}\n"));
    }
}

fn append_line(path: &Path, line: &str) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        use std::io::Write;
        let _ = writeln!(file, "{line}");
    }
}

fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    Path::new(&format!("/proc/{pid}")).exists()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

fn copy_dir(worker: &crate::state::Worker) -> Option<PathBuf> {
    let log = worker.log_path.as_ref()?;
    let parent = PathBuf::from(log).parent()?.to_path_buf();
    Some(parent.join(&worker.role))
}

fn dirty_files(dir: &Path) -> Vec<String> {
    run_git(dir, &["status", "--porcelain"])
        .map(|text| {
            text.lines()
                .filter(|line| !line.trim().is_empty())
                .filter(|line| !line.get(3..).unwrap_or("").starts_with(".opencode/"))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn oldest_dirty_minutes(dir: &Path, files: &[String]) -> u64 {
    let now = now_secs();
    let mut oldest = 0u64;
    for line in files {
        let path = line.get(3..).unwrap_or("").trim();
        let full = dir.join(path);
        if let Ok(meta) = std::fs::metadata(&full)
            && let Ok(modified) = meta.modified()
        {
            let secs = modified
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(now);
            let minutes = now.saturating_sub(secs) / 60;
            if minutes > oldest {
                oldest = minutes;
            }
        }
    }
    oldest
}

fn last_activity_minutes(worker: &crate::state::Worker, copy: &Path) -> u64 {
    let now = now_secs();
    let mut latest = worker.started_at.unwrap_or(0);
    if let Some(log) = &worker.log_path
        && let Ok(meta) = std::fs::metadata(log)
        && let Ok(modified) = meta.modified()
    {
        let secs = modified
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        latest = latest.max(secs);
    }
    if copy.exists()
        && let Ok(entries) = std::fs::read_dir(copy)
    {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata()
                && let Ok(modified) = meta.modified()
            {
                let secs = modified
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                latest = latest.max(secs);
            }
        }
    }
    if latest == 0 {
        0
    } else {
        now.saturating_sub(latest) / 60
    }
}

struct ReminderState {
    data: Value,
}

impl ReminderState {
    fn load(cache: &Path) -> Self {
        let path = cache.join("guardia-stato.json");
        let mut data = read_json(&path);
        if !data.is_object() {
            data = json!({"chiusi": {}, "richiami": {}, "richiami_gia_fatti": []});
        }
        if !data.get("chiusi").is_some_and(Value::is_object) {
            data["chiusi"] = json!({});
        }
        if !data.get("richiami").is_some_and(Value::is_object) {
            data["richiami"] = json!({});
        }
        if !data.get("richiami_gia_fatti").is_some_and(Value::is_array) {
            data["richiami_gia_fatti"] = json!([]);
        }
        Self { data }
    }

    fn save(&self, cache: &Path) {
        write_json(&cache.join("guardia-stato.json"), &self.data);
    }

    fn is_closed(&self, id: &str) -> bool {
        self.data.pointer(&format!("/chiusi/{id}")).is_some()
    }

    fn mark_closed(&mut self, id: &str) {
        if let Some(closed) = self.data.get_mut("chiusi").and_then(Value::as_object_mut) {
            closed.insert(id.to_string(), Value::String(now_iso()));
        }
    }

    fn can_remind(&mut self, key: &str, now: u64) -> bool {
        let Some(map) = self.data.get_mut("richiami").and_then(Value::as_object_mut) else {
            return false;
        };
        let entry = map
            .entry(key.to_string())
            .or_insert_with(|| json!({"ultimo": 0, "volte": 0}));
        let last = entry.get("ultimo").and_then(Value::as_u64).unwrap_or(0);
        let times = entry.get("volte").and_then(Value::as_u64).unwrap_or(0);
        if times >= MASSIMO_RICHIAMI {
            return false;
        }
        if last > 0 && now.saturating_sub(last) < MINUTI_INTERVALLO_RICHIAMO * 60 {
            return false;
        }
        entry["ultimo"] = json!(now);
        entry["volte"] = json!(times + 1);
        true
    }
}

struct GuardLog<'a> {
    cache: &'a Path,
    solo_leggi: bool,
    written: Vec<String>,
}

impl<'a> GuardLog<'a> {
    fn record(&mut self, worker: &str, rule: &str, message: &str) {
        let prefix = if self.solo_leggi { "solo-leggi " } else { "" };
        let line = format!("{} {prefix}{worker} regola {rule}: {message}", now_iso());
        append_line(&self.cache.join("guardia.log"), &line);
        self.written.push(line);
    }

    fn reminder(&mut self, worker: &str, rule: &str, message: &str, now: u64) -> bool {
        if self.solo_leggi {
            self.record(worker, rule, message);
            return false;
        }
        let key = format!("{worker}:{rule}");
        let mut state = ReminderState::load(self.cache);
        if !state.can_remind(&key, now) {
            return false;
        }
        state.save(self.cache);
        self.record(worker, rule, message);
        append_line(
            &self.cache.join("richiami.jsonl"),
            &json!({
                "ts": now_iso(),
                "operaio": worker,
                "regola": rule,
                "testo": message,
            })
            .to_string(),
        );
        true
    }
}

/// Run one guard pass and return the lines it wrote (for terminal tests).
pub fn guard_once(options: &GuardOptions) -> Result<Vec<String>, String> {
    let state_file = options.state_dir.join(state::STATE_FILE);
    let mut harness_state = state::load_state(&options.state_dir)?;
    let now = now_secs();
    let mut log = GuardLog {
        cache: &options.cache_dir,
        solo_leggi: options.solo_leggi,
        written: Vec::new(),
    };
    let mut chiusi = Vec::new();
    let mut closed_this_run = Vec::new();
    for worker in &mut harness_state.workers {
        let name = worker.role.clone();
        let copy = copy_dir(worker);
        let active = worker.status.is_active();
        let alive = worker.pid.map(pid_alive).unwrap_or(false);
        if active && worker.pid.is_some() && !alive {
            worker.status = WorkerStatus::Failed;
            worker.finished_at = Some(now);
            if worker.report.is_none() {
                worker.report = Some("processo terminato".to_string());
            }
            log.record(&name, "k", "processo finito, operaio chiuso");
        }
        if !active && !log.solo_leggi {
            let state = ReminderState::load(&options.cache_dir);
            if !state.is_closed(&worker.id) {
                append_line(
                    &options.cache_dir.join("chiusi.log"),
                    &format!(
                        "{} {} {} regola k: chiuso (esito presente)",
                        now_iso(),
                        worker.id,
                        name
                    ),
                );
                log.record(&name, "k", "chiuso");
                closed_this_run.push(worker.id.clone());
                chiusi.push(json!({
                    "nome": name, "id": worker.id, "motivo": "esito presente, operaio chiuso"
                }));
            }
        }
        if active
            && alive
            && let Some(copy) = copy.as_ref().filter(|p| p.exists())
        {
            {
                let dirty = dirty_files(copy);
                if !dirty.is_empty() {
                    let oldest = oldest_dirty_minutes(copy, &dirty);
                    if oldest > MINUTI_NON_SALVATI {
                        log.reminder(
                            &name,
                            "a",
                            "file non salvati da più di 15 minuti: salva con un commit adesso",
                            now,
                        );
                    }
                }
                let weak = weak_proof_signals(copy);
                if !weak.is_empty() {
                    log.reminder(
                        &name,
                        "g",
                        "Hai indebolito una prova per farla passare. Ripristinala o scrivi BLOCKED: con il motivo.",
                        now,
                    );
                } else {
                    let _ = &weak;
                }
                let idle = last_activity_minutes(worker, copy);
                if idle > MINUTI_IDLE && dirty.is_empty() && options.richiama {
                    let reminder = log.reminder(
                        &name,
                        "c",
                        "idle da più di 10 minuti senza PR e senza BLOCKED: continua il mandato o scrivi BLOCKED",
                        now,
                    );
                    if reminder {
                        let _ = bacheca::write_message(
                            &options.cache_dir,
                            "guardia",
                            &name,
                            "RICHIAMO AUTOMATICO: continua il mandato o scrivi BLOCKED",
                            None,
                        );
                    }
                }
            }
        }
        if active && !alive && !copy.as_ref().is_some_and(|p| p.exists()) {
            let state = ReminderState::load(&options.cache_dir);
            if !state.is_closed(&worker.id) && !log.solo_leggi {
                append_line(
                    &options.cache_dir.join("chiusi.log"),
                    &format!(
                        "{} {} {} regola k: chiuso (libero)",
                        now_iso(),
                        worker.id,
                        name
                    ),
                );
                log.record(&name, "k", "chiuso");
                closed_this_run.push(worker.id.clone());
                chiusi
                    .push(json!({"nome": name, "id": worker.id, "motivo": "libero, da chiudere"}));
            }
        }
    }
    if !log.solo_leggi {
        let mut state = ReminderState::load(&options.cache_dir);
        for id in &closed_this_run {
            state.mark_closed(id);
        }
        state.save(&options.cache_dir);
        state::save_state(&options.state_dir, &harness_state)?;
        let _ = state_file;
    }
    let status_value = status::status_json(&options.cache_dir, &options.state_dir);
    let _ = std::fs::write(
        options.cache_dir.join("stato.md"),
        format!("{}\n", status::format_status(&status_value)),
    );
    write_json(
        &options.cache_dir.join("guardia-stato.json"),
        &ReminderState::load(&options.cache_dir).data,
    );
    Ok(log.written)
}

fn parse_deadline(text: &str) -> Option<(u32, u32)> {
    let (hours, minutes) = text.split_once(':')?;
    Some((hours.trim().parse().ok()?, minutes.trim().parse().ok()?))
}

fn seconds_to_deadline(deadline: &str) -> Option<u64> {
    let (hours, minutes) = parse_deadline(deadline)?;
    let output = Command::new("date").arg("+%H:%M").output().ok()?;
    let now = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let (now_h, now_m) = parse_deadline(&now)?;
    let now_total = now_h * 60 + now_m;
    let target = hours * 60 + minutes;
    let target = if target < now_total {
        target + 24 * 60
    } else {
        target
    };
    Some((target - now_total) as u64 * 60)
}

fn weak_proof_signals(copy: &Path) -> Vec<String> {
    let mut signals = Vec::new();
    let diff = run_git(copy, &["diff", "--no-ext-diff", "--no-textconv"]).unwrap_or_default();
    for line in diff
        .lines()
        .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
    {
        let lower = line.to_lowercase();
        for marker in [
            ".skip(",
            ".only(",
            "xit(",
            "xdescribe(",
            "#[ignore]",
            "--no-verify",
            "|| true",
        ] {
            if lower.contains(marker) {
                signals.push(format!("aggiunta prova indebolita: {marker}"));
            }
        }
    }
    signals
}

/// Reminder rule (h): 15 minutes before the order deadline.
pub fn deadline_reminders(cache: &Path, options: &GuardOptions) -> Vec<String> {
    let operai = read_json(&cache.join("operai.json"));
    let Some(map) = operai.as_object() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut log = GuardLog {
        cache,
        solo_leggi: options.solo_leggi,
        written: Vec::new(),
    };
    let now = now_secs();
    for (name, entry) in map {
        let Some(scadenza) = entry.get("scadenza").and_then(Value::as_str) else {
            continue;
        };
        let Some(seconds) = seconds_to_deadline(scadenza) else {
            continue;
        };
        if seconds <= 15 * 60
            && log.reminder(
                name,
                "h",
                "Restano 15 minuti: committa, apri la PR in bozza e scrivi RESTA:",
                now,
            )
        {
            out.push(format!("{name}: restano 15 minuti"));
        }
    }
    out
}

/// `--chiudi <nome|--tutti-finiti>`: print what would be closed with rule (k).
pub fn chiudi_finiti(
    cache: &Path,
    state_dir: &Path,
    name: Option<&str>,
    tutti_finiti: bool,
) -> Result<String, String> {
    let state = state::load_state(state_dir)?;
    let mut lines = Vec::new();
    for worker in &state.workers {
        if worker.status.is_active() {
            continue;
        }
        if let Some(name) = name
            && worker.role != name
            && worker.id != name
        {
            continue;
        }
        if !tutti_finiti && name.is_none() {
            continue;
        }
        lines.push(format!(
            "{} {} chiuso ({})",
            worker.id,
            worker.role,
            worker.status.label()
        ));
        append_line(
            &cache.join("chiusi.log"),
            &format!(
                "{} {} {} regola k: chiuso a mano",
                now_iso(),
                worker.id,
                worker.role
            ),
        );
    }
    if lines.is_empty() {
        Ok("nessun operaio da chiudere".to_string())
    } else {
        Ok(lines.join("\n"))
    }
}

/// Used by tests to work with deterministic timestamps.
pub fn minutes_between(older: u64, newer: u64) -> u64 {
    newer.saturating_sub(older) / 60
}

/// A small helper kept for future rule (l) support.
pub fn sleep_short() {
    std::thread::sleep(Duration::from_millis(10));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_worker_is_closed_once_and_logged_in_teamswarm_shape() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let state_dir = cache.join("harness");
        let mut state = state::HarnessState::default();
        let mut worker = crate::state::Worker {
            id: "giro-1-alpha".into(),
            project: "demo".into(),
            round: "giro-1".into(),
            role: "alpha".into(),
            model: "openvidia/x".into(),
            status: WorkerStatus::Done,
            files: vec!["a.txt".into()],
            goal: "g".into(),
            steps: 1,
            checks: 1,
            log_path: None,
            pid: None,
            started_at: None,
            finished_at: Some(now_secs()),
            exit_code: Some(0),
            report: Some("applicato".into()),
        };
        worker.id = "giro-1-alpha".into();
        state.workers.push(worker);
        state::save_state(&state_dir, &state).unwrap();
        let options = GuardOptions {
            cache_dir: cache.clone(),
            state_dir,
            solo_leggi: false,
            richiama: true,
        };
        let first = guard_once(&options).unwrap();
        assert!(first.iter().any(|line| line.contains("regola k")));
        let second = guard_once(&options).unwrap();
        assert!(!second.iter().any(|line| line.contains("regola k")));
        let log = std::fs::read_to_string(cache.join("guardia.log")).unwrap();
        assert!(log.contains("alpha regola k"));
        let chiusi = std::fs::read_to_string(cache.join("chiusi.log")).unwrap();
        assert!(chiusi.contains("giro-1-alpha"));
    }

    #[test]
    fn solo_leggi_does_not_close_or_write_log_without_marker() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let state_dir = cache.join("harness");
        let mut state = state::HarnessState::default();
        state.workers.push(crate::state::Worker {
            id: "w".into(),
            project: "p".into(),
            round: "r".into(),
            role: "alpha".into(),
            model: "m".into(),
            status: WorkerStatus::Done,
            files: vec![],
            goal: "g".into(),
            steps: 0,
            checks: 0,
            log_path: None,
            pid: None,
            started_at: None,
            finished_at: None,
            exit_code: None,
            report: None,
        });
        state::save_state(&state_dir, &state).unwrap();
        let options = GuardOptions {
            cache_dir: cache.clone(),
            state_dir,
            solo_leggi: true,
            richiama: true,
        };
        guard_once(&options).unwrap();
        assert!(!cache.join("chiusi.log").exists());
        let _ = cache;
    }

    #[test]
    fn deadline_parser_handles_colon() {
        assert_eq!(parse_deadline("12:05"), Some((12, 5)));
        assert_eq!(parse_deadline("bad"), None);
    }
}
