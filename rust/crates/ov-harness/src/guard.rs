//! Native TeamSwarm guard (`--guardia --una-volta`).
//!
//! One deterministic pass over the native workers: keeps the same log line
//! shape (`<iso> <name> regola <id>: <text>`) and state files
//! (`guardia.log`, `richiami.jsonl`, `chiusi.log`, `guardia-stato.json`,
//! `stato.md`) as the Node TeamSwarm. Reminders are queued in the noticeboard
//! instead of typing into an interactive terminal because workers are headless.
//! Also contains the pure rule engine ported from `guardia.mjs`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::bacheca;
use crate::model::now_iso;
use crate::paths::run_git;
use crate::state::{self, WorkerStatus};
use crate::status;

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
        if times >= MASSIMO_RICHIAMI as u64 {
            return false;
        }
        if last > 0 && now.saturating_sub(last) < MINUTI_INTERVALLO_RICHIAMO as u64 * 60 {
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
                    if oldest > MINUTI_NON_SALVATI as u64 {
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
                if idle > MINUTI_IDLE as u64 && dirty.is_empty() && options.richiama {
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

pub const MESSAGGI_A: &str = "salva con un commit adesso";
pub const MESSAGGI_B: &str = "finisci una issue prima di aprirne un'altra";
pub const MESSAGGI_C: &str = "continua il mandato o scrivi BLOCKED";
pub const MESSAGGI_D: &str = "CANCELLO IN CORSO: fermati con i lavori pesanti";
pub const MESSAGGI_D_FINE: &str = "CANCELLO FINITO";
pub const MESSAGGI_E: &str = "scrivi il file di ripresa e committa";
pub const MESSAGGI_G: &str =
    "Hai indebolito una prova per farla passare. Ripristinala o scrivi BLOCKED: con il motivo.";
pub const MESSAGGI_J: &str = "Hai indebolito una prova per farla passare. Ripristinala o scrivi BLOCKED: con il motivo. ogni assume ha una riga nel registro";
pub const MESSAGGI_H: &str = "Restano 15 minuti: committa, apri la PR in bozza e scrivi RESTA:";
pub const MESSAGGI_K: &str = "Hai finito? Se si scrivi RESTA:/SERVE: e committa; se no continua";

pub const MINUTI_LIMITE_RICHIAMO: i64 = 10;
pub const MINUTI_NON_SALVATI: i64 = 15;
pub const MINUTI_IDLE: i64 = 10;
pub const MINUTI_IDLE_CHIUSURA: i64 = 5;
pub const MINUTI_IDLE_CHIESTA: i64 = 30;
pub const MINUTI_ORFANO: i64 = 30;
pub const MINUTI_IDLE_RICHIAMO: i64 = 3;
pub const MINUTI_INTERVALLO_RICHIAMO: i64 = 10;
pub const MASSIMO_RICHIAMI: i64 = 3;
pub const MINUTI_LAVORO_VUOTO: i64 = 90;
pub const MINUTI_LIBERO_KILL: i64 = 15;
pub const ATTESO_PREDEFINITO: &str = "Zen (rotator)";

pub fn messaggi_richiamo_riprendi(compito: &str) -> String {
    format!("RICHIAMO AUTOMATICO: riprendi {compito}, scrivi l'esito o dimmi cosa ti blocca")
}

pub fn messaggi_richiamo_cancello_finito(compito: &str) -> String {
    format!(
        "RICHIAMO AUTOMATICO: cancello finito, riprendi {compito}, scrivi l'esito o dimmi cosa ti blocca"
    )
}

pub fn messaggi_richiamo_vuoto() -> &'static str {
    "RICHIAMO AUTOMATICO: stai girando a vuoto? committa, scrivi l'esito o dimmi cosa ti blocca"
}

#[derive(Clone, Debug, PartialEq)]
pub struct Processo {
    pub utente: String,
    pub pid: u32,
    pub ppid: u32,
    pub tempo: Option<i64>,
    pub comando: String,
}

fn parole(testo: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in testo.char_indices() {
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                out.push(&testo[s..i]);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        out.push(&testo[s..]);
    }
    out
}

/// Parse `ps -eo user=,pid=,ppid=,args=` output.
pub fn parse_ps(testo: &str) -> Vec<Processo> {
    let mut out = Vec::new();
    for riga in testo.split('\n') {
        let riga = riga.trim();
        if riga.is_empty() {
            continue;
        }
        let mut parts = riga.splitn(4, char::is_whitespace);
        let Some(utente) = parts.next() else { continue };
        let Some(pid) = parts.next() else { continue };
        let Some(ppid) = parts.next() else { continue };
        let Some(comando) = parts.next() else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        let Ok(ppid) = ppid.parse::<u32>() else {
            continue;
        };
        out.push(Processo {
            utente: utente.to_string(),
            pid,
            ppid,
            tempo: None,
            comando: comando.trim_start().to_string(),
        });
    }
    out
}

/// Parse `ps -eo user=,pid=,ppid=,etimes=,args=` (also accepts the older form).
pub fn parse_ps_dettagliato(testo: &str) -> Vec<Processo> {
    let mut out = Vec::new();
    for riga in testo.split('\n') {
        let riga = riga.trim();
        if riga.is_empty() {
            continue;
        }
        let parts: Vec<&str> = parole(riga);
        if parts.len() >= 5
            && let (Ok(pid), Ok(ppid), Ok(tempo)) = (
                parts[1].parse::<u32>(),
                parts[2].parse::<u32>(),
                parts[3].parse::<i64>(),
            )
        {
            let idx = riga.find(parts[4]).unwrap_or(0);
            out.push(Processo {
                utente: parts[0].to_string(),
                pid,
                ppid,
                tempo: Some(tempo),
                comando: riga[idx..].to_string(),
            });
            continue;
        }
        if parts.len() >= 4
            && let (Ok(pid), Ok(ppid)) = (parts[1].parse::<u32>(), parts[2].parse::<u32>())
        {
            let idx = riga.find(parts[3]).unwrap_or(0);
            out.push(Processo {
                utente: parts[0].to_string(),
                pid,
                ppid,
                tempo: None,
                comando: riga[idx..].to_string(),
            });
        }
    }
    out
}

fn basename(token: &str) -> &str {
    token.rsplit('/').next().unwrap_or(token)
}

fn comando_contiene_parola(comando: &str, parola: &str) -> bool {
    comando.split_whitespace().any(|t| basename(t) == parola)
}

fn comando_contiene_sottostringa_parola(comando: &str, parola: &str) -> bool {
    let lower = comando.to_ascii_lowercase();
    let parola = parola.to_ascii_lowercase();
    let mut da = 0;
    while let Some(pos) = lower[da..].find(&parola) {
        let inizio = da + pos;
        let fine = inizio + parola.len();
        let prima_ok = inizio == 0
            || !lower.as_bytes()[inizio - 1].is_ascii_alphanumeric()
                && lower.as_bytes()[inizio - 1] != b'_';
        let dopo = lower.as_bytes().get(fine).copied();
        let dopo_ok = match dopo {
            None => true,
            Some(b) => !b.is_ascii_alphanumeric() && b != b'_',
        };
        if prima_ok && dopo_ok {
            return true;
        }
        da = inizio + 1;
        if da >= lower.len() {
            break;
        }
    }
    false
}

fn e_esadecimale(s: &str) -> bool {
    s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// True when a gate is running: `bash -s -- <40 hex>` under er0s-ci.
pub fn rileva_cancello(testo_ps: &str) -> bool {
    parse_ps(testo_ps).into_iter().any(|p| {
        p.utente.starts_with("er0s-ci") && {
            let tokens: Vec<&str> = p.comando.split_whitespace().collect();
            tokens.windows(4).any(|w| {
                basename(w[0]) == "bash" && w[1] == "-s" && w[2] == "--" && e_esadecimale(w[3])
            })
        }
    })
}

fn comando_pesante(comando: &str) -> bool {
    let tokens: Vec<&str> = comando.split_whitespace().collect();
    for (i, token) in tokens.iter().enumerate() {
        let b = basename(token);
        if matches!(b, "cargo" | "rustc" | "tsc" | "next") {
            return true;
        }
        if b == "bun" && tokens.get(i + 1).map(|t| basename(t)) == Some("test") {
            return true;
        }
    }
    false
}

fn discendente_di(
    p: &Processo,
    radici: &[u32],
    per_pid: &std::collections::HashMap<u32, Processo>,
) -> bool {
    let mut corrente = p.clone();
    for _ in 0..100 {
        if radici.contains(&corrente.pid) {
            return true;
        }
        if corrente.ppid == corrente.pid {
            break;
        }
        match per_pid.get(&corrente.ppid) {
            Some(next) => corrente = next.clone(),
            None => break,
        }
    }
    false
}

/// Heavy processes (cargo/rustc/tsc/next/bun test) descending from one of the worker pids.
pub fn processi_pesanti(testo_ps: &str, radici: &[u32]) -> Vec<Processo> {
    let radici: Vec<u32> = radici.iter().copied().filter(|n| *n > 0).collect();
    if radici.is_empty() {
        return Vec::new();
    }
    let processi = parse_ps(testo_ps);
    let per_pid: std::collections::HashMap<u32, Processo> =
        processi.iter().map(|p| (p.pid, p.clone())).collect();
    processi
        .into_iter()
        .filter(|p| comando_pesante(&p.comando) && discendente_di(p, &radici, &per_pid))
        .collect()
}

/// Minutes left until HH:MM given the current local minutes since midnight.
pub fn minuti_alla_scadenza(scadenza: &str, adesso_min_giorno: i64) -> Option<i64> {
    let (h, m) = scadenza.trim().split_once(':')?;
    let h: i64 = h.parse().ok()?;
    let m: i64 = m.parse().ok()?;
    if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
        return None;
    }
    let mut minuti = (h * 60 + m) - adesso_min_giorno;
    if minuti < -720 {
        minuti += 1440;
    }
    Some(minuti)
}

fn dentro_percorso(percorso: &str, base: &str) -> bool {
    let p = percorso.trim_end_matches('/');
    let b = base.trim_end_matches('/');
    b.is_empty() || p == b || p.starts_with(&format!("{b}/"))
}

fn processo_vivo(comando: &str) -> bool {
    comando.split_whitespace().any(|t| {
        matches!(
            basename(t),
            "cargo" | "rustc" | "tsc" | "node" | "bun" | "vitest" | "sccache"
        )
    })
}

fn processo_cancello(comando: &str) -> bool {
    let tokens: Vec<&str> = comando.split_whitespace().collect();
    for (i, token) in tokens.iter().enumerate() {
        let b = basename(token);
        if matches!(b, "cargo" | "rustc" | "tsc" | "next" | "vitest") {
            return true;
        }
        if b == "bun" && tokens.get(i + 1).map(|t| basename(t)) == Some("test") {
            return true;
        }
    }
    comando.contains("scripts/test-db.sh")
}

/// Live child processes of a worker: descendants of its terminal, or any
/// node/bun/cargo/... in its worktrees.
pub fn processi_vivi_operaio(
    operaio: &Value,
    processi: &[Processo],
    cwd_di: &dyn Fn(u32) -> Option<String>,
) -> Vec<Processo> {
    let mut radici: Vec<u32> = Vec::new();
    let mut aggiungi = |v: Option<&Value>| {
        if let Some(n) = v.and_then(Value::as_u64)
            && n > 0
            && !radici.contains(&(n as u32))
        {
            radici.push(n as u32);
        }
    };
    aggiungi(operaio.get("pid"));
    aggiungi(operaio.get("foregroundPid"));
    if let Some(arr) = operaio.get("pids").and_then(Value::as_array) {
        for v in arr {
            aggiungi(Some(v));
        }
    }
    let per_pid: std::collections::HashMap<u32, Processo> =
        processi.iter().map(|p| (p.pid, p.clone())).collect();
    let dirs: Vec<String> = operaio
        .get("worktree")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|w| w.get("percorso").and_then(Value::as_str))
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut trovati = Vec::new();
    for p in processi {
        if radici.contains(&p.pid) {
            continue;
        }
        if comando_contiene_sottostringa_parola(&p.comando, "opencode") {
            continue;
        }
        if !processo_vivo(&p.comando) {
            continue;
        }
        let mut vivo = !radici.is_empty() && discendente_di(p, &radici, &per_pid);
        if !vivo
            && !dirs.is_empty()
            && let Some(cwd) = cwd_di(p.pid)
        {
            vivo = dirs.iter().any(|d| dentro_percorso(&cwd, d));
        }
        if vivo {
            trovati.push(p.clone());
        }
    }
    trovati
}

fn pr_di<'a>(w: &'a Value, operaio: &'a Value) -> Option<&'a Value> {
    match w.get("pr") {
        Some(v) if !v.is_null() => Some(v),
        _ => operaio.get("pr").filter(|v| !v.is_null()),
    }
}

/// Check the four closure conditions for one worker.
pub fn valuta_chiusura_operaio(
    operaio: &Value,
    adesso_ms: i64,
    stato_idle: Option<&Value>,
    processi: &[Processo],
    cwd_di: &dyn Fn(u32) -> Option<String>,
    manuale: bool,
) -> Value {
    let mut motivi: Vec<String> = Vec::new();
    let stato = operaio.get("stato").and_then(Value::as_str).unwrap_or("");
    if stato != "idle" {
        let etichetta = if stato.is_empty() { "-" } else { stato };
        return json!({
            "chiudibile": false,
            "motivi": [format!("stato {etichetta} (non idle)")],
            "rami": [],
            "pr": [],
            "motivoChiusura": ""
        });
    }
    let letture = stato_idle
        .and_then(|s| s.get("letture"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let dal = stato_idle
        .and_then(|s| s.get("dal"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let cinque_min = MINUTI_IDLE_CHIUSURA * 60_000;
    let letto_due_volte = letture >= 2 && dal > 0 && adesso_ms - dal >= cinque_min;
    let abbastanza_attivita = manuale
        && operaio
            .get("attivitaMinuti")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            >= MINUTI_IDLE_CHIUSURA;
    if !letto_due_volte && !abbastanza_attivita {
        motivi.push(format!(
            "idle da meno di {MINUTI_IDLE_CHIUSURA} minuti o non visto in due letture"
        ));
    }
    let vivi = processi_vivi_operaio(operaio, processi, cwd_di);
    if !vivi.is_empty() {
        let elenco: Vec<String> = vivi
            .iter()
            .map(|p| format!("{} {}", p.pid, p.comando.trim()))
            .collect();
        motivi.push(format!("processi vivi: {}", elenco.join(", ")));
    }
    let worktrees: Vec<Value> = operaio
        .get("worktree")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let pulito = |w: &Value| -> bool {
        match w.get("pulito").and_then(Value::as_bool) {
            Some(v) => v,
            None => w.get("nonSalvati").and_then(Value::as_i64).unwrap_or(0) == 0,
        }
    };
    let sporchi: Vec<String> = worktrees
        .iter()
        .filter(|w| !pulito(w))
        .filter_map(|w| {
            w.get("percorso")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    if !sporchi.is_empty() {
        motivi.push(format!("worktree sporco: {}", sporchi.join(", ")));
    }
    let rami: Vec<&Value> = worktrees
        .iter()
        .filter(|w| {
            w.get("ramo")
                .and_then(Value::as_str)
                .map(|r| !r.is_empty() && !matches!(r, "-" | "main" | "master"))
                .unwrap_or(false)
        })
        .collect();
    if rami.is_empty() {
        motivi.push("nessun ramo del mandato".to_string());
    }
    let non_spinti: Vec<String> = rami
        .iter()
        .filter(|w| {
            let spinto = w.get("spinto").and_then(Value::as_bool).unwrap_or(false);
            let avanti = w.get("avanti").and_then(Value::as_i64).unwrap_or(0);
            !(spinto && avanti >= 1)
        })
        .filter_map(|w| w.get("ramo").and_then(Value::as_str).map(str::to_string))
        .collect();
    if !non_spinti.is_empty() {
        motivi.push(format!("ramo non spinto: {}", non_spinti.join(", ")));
    }
    let esito = operaio.get("esito").cloned().unwrap_or(json!({}));
    let bool_vero = |v: Option<&Value>| -> bool {
        match v {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => !s.is_empty(),
            Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
            _ => false,
        }
    };
    let ha_resta = bool_vero(operaio.get("resta")) || bool_vero(esito.get("resta"));
    let ha_serve = bool_vero(operaio.get("serve")) || bool_vero(esito.get("serve"));
    let pr_bozza = !rami.is_empty()
        && rami.iter().all(|w| {
            pr_di(w, operaio)
                .and_then(|p| p.get("bozza"))
                .and_then(Value::as_bool)
                == Some(true)
        });
    if !((ha_resta && ha_serve) || pr_bozza) {
        motivi.push("manca RESTA:/SERVE: o PR in bozza per ogni ramo".to_string());
    }
    let mut numeri_pr: Vec<Value> = Vec::new();
    for w in &rami {
        if let Some(numero) = pr_di(w, operaio).and_then(|p| p.get("numero"))
            && !numero.is_null()
            && !numeri_pr.contains(numero)
        {
            numeri_pr.push(numero.clone());
        }
    }
    let motivo_chiusura = if ha_resta && ha_serve && pr_bozza {
        "idle, pulito, rami spinti, RESTA/SERVE e PR in bozza"
    } else if ha_resta && ha_serve {
        "idle, pulito, rami spinti, RESTA/SERVE"
    } else {
        "idle, pulito, rami spinti, PR in bozza"
    };
    let rami_nomi: Vec<Value> = rami.iter().filter_map(|w| w.get("ramo").cloned()).collect();
    json!({
        "chiudibile": motivi.is_empty(),
        "motivi": motivi,
        "rami": rami_nomi,
        "pr": numeri_pr,
        "motivoChiusura": motivo_chiusura
    })
}

/// Rule (n): heavy trees running inside worktrees while a gate is active, never er0s-ci ones.
pub fn alberi_pesanti_cancello(
    processi: &[Processo],
    operai: &[Value],
    worktree_root: &str,
    radici_condivise: &[String],
    cwd_di: &dyn Fn(u32) -> Option<String>,
) -> Vec<Value> {
    let mut radici_percorsi: Vec<String> = vec![worktree_root.to_string()];
    radici_percorsi.extend(radici_condivise.iter().cloned());
    for o in operai {
        if let Some(arr) = o.get("worktree").and_then(Value::as_array) {
            for w in arr {
                if let Some(p) = w.get("percorso").and_then(Value::as_str)
                    && !p.is_empty()
                {
                    radici_percorsi.push(p.to_string());
                }
            }
        }
    }
    let per_pid: std::collections::HashMap<u32, Processo> =
        processi.iter().map(|p| (p.pid, p.clone())).collect();
    let candidati: Vec<&Processo> = processi
        .iter()
        .filter(|p| {
            if p.utente.starts_with("er0s-ci") {
                return false;
            }
            if !processo_cancello(&p.comando) {
                return false;
            }
            let Some(cwd) = cwd_di(p.pid) else {
                return false;
            };
            radici_percorsi.iter().any(|r| dentro_percorso(&cwd, r))
        })
        .collect();
    let candidati_pid: Vec<u32> = candidati.iter().map(|p| p.pid).collect();
    let radici: Vec<&Processo> = candidati
        .iter()
        .copied()
        .filter(|p| {
            let mut corrente = per_pid.get(&p.ppid).cloned();
            for _ in 0..100 {
                let Some(c) = corrente else { break };
                if candidati_pid.contains(&c.pid) {
                    return false;
                }
                if c.ppid == c.pid {
                    break;
                }
                corrente = per_pid.get(&c.ppid).cloned();
            }
            true
        })
        .collect();
    let mut out = Vec::new();
    for radice in radici {
        let Some(cwd) = cwd_di(radice.pid) else {
            continue;
        };
        let mut pids: Vec<u32> = Vec::new();
        let mut stack = vec![radice.pid];
        let mut visti: Vec<u32> = Vec::new();
        while let Some(pid) = stack.pop() {
            if visti.contains(&pid) {
                continue;
            }
            visti.push(pid);
            let Some(p) = per_pid.get(&pid) else { continue };
            if p.utente.starts_with("er0s-ci") {
                continue;
            }
            pids.push(p.pid);
            for figlio in processi {
                if figlio.ppid == p.pid && !visti.contains(&figlio.pid) {
                    stack.push(figlio.pid);
                }
            }
        }
        let operaio = operai.iter().find(|o| {
            o.get("worktree")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter().any(|w| {
                        w.get("percorso")
                            .and_then(Value::as_str)
                            .map(|p| dentro_percorso(&cwd, p))
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false)
        });
        let mut etichetta = operaio
            .and_then(|o| o.get("nome"))
            .and_then(Value::as_str)
            .map(str::to_string);
        if etichetta.is_none() {
            if let Some(i) = cwd.find("/.cache/wt/") {
                let resto = &cwd[i + "/.cache/wt/".len()..];
                etichetta = Some(resto.split('/').next().unwrap_or("").to_string());
            } else {
                etichetta = Some(cwd.rsplit('/').next().unwrap_or("").to_string());
            }
        }
        out.push(json!({
            "pid": radice.pid,
            "comando": radice.comando.trim(),
            "cwd": cwd,
            "pids": pids,
            "operaio": etichetta,
            "address": operaio.and_then(|o| o.get("address")).cloned().unwrap_or(Value::Null)
        }));
    }
    out
}

/// Rule (l): orphan processes per worker user.
pub fn analizza_orfani(
    testo_ps: &str,
    cwd_di: &dyn Fn(u32) -> Option<String>,
    utenti: &[String],
    worktree_di: &Map<String, Value>,
    terminali: &Value,
    ambiente_di: Option<&dyn Fn(u32) -> Option<String>>,
) -> Value {
    let processi = parse_ps_dettagliato(testo_ps);
    let mut sccache: Vec<Value> = Vec::new();
    let mut utenti_visti: Vec<String> = Vec::new();
    for u in utenti {
        if u.is_empty() || utenti_visti.contains(u) {
            continue;
        }
        utenti_visti.push(u.clone());
    }
    for utente in &utenti_visti {
        let sccache_pid: Vec<&Processo> = processi
            .iter()
            .filter(|p| {
                &p.utente == utente
                    && comando_contiene_parola(&p.comando, "sccache")
                    && !p.comando.contains("--stop-server")
            })
            .collect();
        if sccache_pid.is_empty() {
            continue;
        }
        let cargo_vivo = processi.iter().any(|p| {
            &p.utente == utente
                && (comando_contiene_parola(&p.comando, "cargo")
                    || comando_contiene_parola(&p.comando, "rustc"))
        });
        if cargo_vivo {
            continue;
        }
        let porta_di = |pid: u32| -> Option<i64> {
            let testo = match ambiente_di {
                Some(f) => f(pid)?,
                None => std::fs::read_to_string(format!("/proc/{pid}/environ")).ok()?,
            };
            for pezzo in testo.split('\0') {
                if let Some(v) = pezzo.strip_prefix("SCCACHE_SERVER_PORT=") {
                    return v.trim().parse::<i64>().ok();
                }
            }
            None
        };
        let porta = porta_di(sccache_pid[0].pid)
            .map(Value::from)
            .unwrap_or(Value::Null);
        sccache.push(json!({
            "utente": utente,
            "pids": sccache_pid.iter().map(|p| p.pid).collect::<Vec<_>>(),
            "porta": porta
        }));
    }
    let mut orfani: Vec<Value> = Vec::new();
    let mut visti_pid: Vec<u32> = Vec::new();
    let proprietari = worktree_di;
    let directory_di = |proprietario: &str| -> Vec<String> {
        proprietari
            .iter()
            .filter(|(_, prop)| prop.as_str() == Some(proprietario))
            .map(|(dir, _)| dir.clone())
            .collect()
    };
    let prop_di_terminale = |t: &Value| -> Option<String> {
        if let Some(p) = t.get("proprietario").and_then(Value::as_str) {
            return Some(p.to_string());
        }
        if let Some(cwd) = t.get("cwd").and_then(Value::as_str) {
            if let Some(p) = proprietari.get(cwd).and_then(Value::as_str) {
                return Some(p.to_string());
            }
            if let Some(p) = leggi_proprietario(cwd) {
                return Some(p);
            }
        }
        t.get("nome")
            .and_then(Value::as_str)
            .or_else(|| t.get("address").and_then(Value::as_str))
            .map(str::to_string)
    };
    if let Some(lista) = terminali.as_array() {
        for t in lista {
            if t.get("state").and_then(Value::as_str) != Some("finished") {
                continue;
            }
            let Some(prop) = prop_di_terminale(t) else {
                continue;
            };
            let dirs = directory_di(&prop);
            if dirs.is_empty() {
                continue;
            }
            for p in &processi {
                let Some(cwd) = cwd_di(p.pid) else { continue };
                if !dirs.iter().any(|d| dentro_percorso(&cwd, d)) {
                    continue;
                }
                if visti_pid.contains(&p.pid) {
                    continue;
                }
                visti_pid.push(p.pid);
                let address = t.get("address").and_then(Value::as_str).unwrap_or("");
                let nome = t
                    .get("nome")
                    .and_then(Value::as_str)
                    .map(|n| format!(" {n}"))
                    .unwrap_or_default();
                orfani.push(json!({
                    "pid": p.pid,
                    "comando": p.comando.trim(),
                    "cwd": cwd,
                    "motivo": format!("terminale finished {address}{nome}")
                }));
            }
        }
        let mut proprie_live: Vec<String> = Vec::new();
        for t in lista {
            if t.get("state").and_then(Value::as_str) == Some("finished") {
                continue;
            }
            if let Some(prop) = prop_di_terminale(t)
                && !proprie_live.contains(&prop)
            {
                proprie_live.push(prop);
            }
        }
        for p in &processi {
            if visti_pid.contains(&p.pid) {
                continue;
            }
            let Some(tempo) = p.tempo else { continue };
            if tempo < MINUTI_ORFANO * 60 {
                continue;
            }
            let Some(cwd) = cwd_di(p.pid) else { continue };
            let voce = proprietari
                .iter()
                .find(|(dir, _)| dentro_percorso(&cwd, dir));
            let Some((_, prop)) = voce else { continue };
            let prop = prop.as_str().unwrap_or("");
            if proprie_live.iter().any(|x| x == prop) {
                continue;
            }
            visti_pid.push(p.pid);
            orfani.push(json!({
                "pid": p.pid,
                "comando": p.comando.trim(),
                "cwd": cwd,
                "motivo": format!("senza terminali da {} min (proprietario {prop})", tempo / 60)
            }));
        }
    }
    json!({ "sccache": sccache, "orfani": orfani })
}

fn leggi_proprietario(dir: &str) -> Option<String> {
    let testo =
        std::fs::read_to_string(std::path::Path::new(dir).join(".er0s-lavoro.json")).ok()?;
    let v: Value = serde_json::from_str(&testo).ok()?;
    v.get("proprietario")
        .and_then(Value::as_str)
        .map(str::to_string)
}

pub fn riga_orfano(o: &Value) -> String {
    format!(
        "orfano: PID {} comando {} — cwd {} ({})",
        o.get("pid").and_then(Value::as_u64).unwrap_or(0),
        o.get("comando").and_then(Value::as_str).unwrap_or(""),
        o.get("cwd").and_then(Value::as_str).unwrap_or(""),
        o.get("motivo").and_then(Value::as_str).unwrap_or("")
    )
}

pub fn stato_guardia_vuoto() -> Value {
    json!({
        "invii": {},
        "cancelloAttivo": null,
        "allertatiCancello": [],
        "idle": {},
        "chiusi": {},
        "richiami": {},
        "bloccati": {},
        "lavoro": {},
        "attese": {}
    })
}

/// True when an er0s gate unit (er0s-gate*) or its bwrap process is visible in ps.
pub fn rileva_unita_cancello(testo_ps: &str) -> bool {
    parse_ps_dettagliato(testo_ps).into_iter().any(|p| {
        let contiene = p.comando.contains("er0s-gate");
        if p.utente.starts_with("er0s-ci") && contiene {
            return true;
        }
        contiene
            && (comando_contiene_parola(&p.comando, "systemd-run")
                || comando_contiene_parola(&p.comando, "systemctl"))
    })
}

fn stringa(v: Option<&Value>) -> String {
    v.and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub fn compito_di_richiamo(o: &Value, meta: &Value) -> String {
    if let Some(c) = o.get("compito") {
        match c {
            Value::Object(_) => {
                let id = stringa(c.get("id"));
                let titolo = stringa(c.get("titolo"));
                let parti: Vec<String> =
                    [id, titolo].into_iter().filter(|s| !s.is_empty()).collect();
                if !parti.is_empty() {
                    return parti.join(" ");
                }
            }
            Value::String(s) if !s.trim().is_empty() => return s.trim().to_string(),
            _ => {}
        }
    }
    let ordine = o
        .get("ordineFile")
        .and_then(Value::as_str)
        .or_else(|| meta.get("ordineFile").and_then(Value::as_str));
    if let Some(ordine) = ordine
        && !ordine.is_empty()
    {
        let base = ordine.rsplit('/').next().unwrap_or(ordine);
        return format!("l'ordine {base}");
    }
    if let Some(giro) = o
        .get("giro")
        .and_then(Value::as_str)
        .or_else(|| meta.get("giro").and_then(Value::as_str))
        && !giro.is_empty()
    {
        return format!("l'ordine {giro}");
    }
    "il compito".to_string()
}

pub fn compito_aperto_operaio(o: &Value) -> bool {
    match o.get("compito") {
        Some(Value::Object(_)) => {
            let stato = o
                .pointer("/compito/stato")
                .and_then(Value::as_str)
                .unwrap_or("preso");
            !matches!(stato, "fatto" | "bloccato")
        }
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Bool(b)) => *b,
        _ => false,
    }
}

pub fn ordine_aperto_operaio(o: &Value, meta: &Value) -> bool {
    if let Some(b) = o.get("ordineAperto").and_then(Value::as_bool) {
        return b;
    }
    if o.get("finito").and_then(Value::as_bool) == Some(true)
        || meta.get("finito").and_then(Value::as_bool) == Some(true)
    {
        return false;
    }
    if o.get("esitoPresente").and_then(Value::as_bool) == Some(true)
        || o.pointer("/esito/stato").and_then(Value::as_str).is_some()
    {
        return false;
    }
    let ordine = o
        .get("ordineFile")
        .and_then(Value::as_str)
        .or_else(|| meta.get("ordineFile").and_then(Value::as_str));
    if ordine.map(|s| s.is_empty()).unwrap_or(true) {
        return false;
    }
    if o.get("ordineChiuso").and_then(Value::as_bool) == Some(true)
        || meta.get("ordineChiuso").and_then(Value::as_bool) == Some(true)
    {
        return false;
    }
    let testo = format!(
        "{}\n{}\n{}",
        stringa(o.get("schermo")),
        stringa(o.get("ultime")),
        stringa(o.get("cosaFa"))
    );
    !testo.split_whitespace().any(|t| t == "FINITO")
}

pub fn worktrees_puliti_operaio(o: &Value) -> bool {
    o.get("worktree")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter().all(|w| {
                let pulito = w
                    .get("pulito")
                    .and_then(Value::as_bool)
                    .unwrap_or(w.get("nonSalvati").and_then(Value::as_i64).unwrap_or(0) == 0);
                pulito && w.get("nonSalvati").and_then(Value::as_i64).unwrap_or(0) == 0
            })
        })
        .unwrap_or(true)
}

fn valore_composto(w: &Value, campi: &[&str]) -> String {
    campi
        .iter()
        .map(|c| match w.get(*c) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join(":")
}

pub fn impronta_progresso(o: &Value) -> String {
    if let Some(i) = o.get("impronta")
        && !i.is_null()
    {
        return match i {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
    }
    let worktrees = o
        .get("worktree")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let parti: Vec<String> = worktrees
        .iter()
        .map(|w| {
            let mut base = valore_composto(
                w,
                &[
                    "percorso",
                    "ramo",
                    "impronta",
                    "ultimoCommit",
                    "avanti",
                    "nonSalvati",
                ],
            );
            if w.get("ultimoCommit").map(|v| v.is_null()).unwrap_or(true) {
                let alt = w
                    .get("ultimoCommitEpoch")
                    .map(|v| match v {
                        Value::Null => String::new(),
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default();
                base = base.replace(
                    &format!(":{}:", stringa(w.get("ultimoCommit"))),
                    &format!(":{alt}:"),
                );
            }
            let modificati = w
                .get("modificati")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .unwrap_or_default();
            let pulito = if w.get("pulito").and_then(Value::as_bool) == Some(false) {
                "sporco"
            } else {
                "pulito"
            };
            format!("{base}:{modificati}:{pulito}")
        })
        .collect();
    if !parti.is_empty() {
        return parti.join("|");
    }
    let finito = if o.get("finito").and_then(Value::as_bool) == Some(true) {
        "finito"
    } else {
        ""
    };
    let esito = if o.get("esitoPresente").and_then(Value::as_bool) == Some(true) {
        "esito"
    } else {
        ""
    };
    format!(
        "{}:{}:{}:{}",
        stringa(o.get("stato")),
        stringa(o.get("cwd")),
        finito,
        esito
    )
}

pub fn minuti_senza_progresso_lavoro(o: &Value) -> i64 {
    let mut eta: Vec<i64> = Vec::new();
    if let Some(worktrees) = o.get("worktree").and_then(Value::as_array) {
        for w in worktrees {
            for campo in [
                "ultimoCommitMinuti",
                "ultimaScritturaMinuti",
                "ultimaModificaMinuti",
            ] {
                if let Some(v) = w.get(campo).and_then(Value::as_i64)
                    && v >= 0
                {
                    eta.push(v);
                }
            }
            if w.get("nonSalvati").and_then(Value::as_i64).unwrap_or(0) > 0
                && let Some(v) = w.get("nonSalvatiMinuti").and_then(Value::as_i64)
                && v >= 0
            {
                eta.push(v);
            }
        }
    }
    if eta.is_empty() {
        if let Some(v) = o.get("minutiSenzaProgresso").and_then(Value::as_i64) {
            return v;
        }
        return o.get("attivitaMinuti").and_then(Value::as_i64).unwrap_or(0);
    }
    *eta.iter().min().unwrap_or(&0)
}

fn del_giro(o: &Value, meta: &Value) -> bool {
    o.get("giro")
        .map(|v| !v.is_null() && v.as_str() != Some(""))
        .unwrap_or(false)
        || meta.get("tipo").and_then(Value::as_str) == Some("giro")
}

pub struct GuardiaInput<'a> {
    pub operai: &'a [Value],
    pub adesso_ms: i64,
    pub adesso_min_giorno: i64,
    pub stato: &'a Value,
    pub testo_ps: &'a str,
    pub operai_meta: &'a Value,
    pub cancello: Option<bool>,
    pub minuti_limite: i64,
    pub richiama: bool,
    pub cwd_di: &'a dyn Fn(u32) -> Option<String>,
    pub worktree_root: &'a str,
    pub radici_condivise: &'a [String],
}

struct Acc {
    invii: Map<String, Value>,
    cancello_attivo: Value,
    allertati: Vec<Value>,
    idle: Map<String, Value>,
    #[allow(dead_code)]
    chiusi: Map<String, Value>,
    richiami: Map<String, Value>,
    bloccati: Map<String, Value>,
    #[allow(dead_code)]
    lavoro: Map<String, Value>,
    attese: Map<String, Value>,
    azioni: Vec<Value>,
}

fn mappa(v: Option<&Value>) -> Map<String, Value> {
    v.and_then(Value::as_object).cloned().unwrap_or_default()
}

impl Acc {
    fn puo_inviare(&mut self, chiave: &str, adesso_ms: i64, minuti_limite: i64) -> bool {
        let ultimo = self.invii.get(chiave).and_then(Value::as_i64).unwrap_or(0);
        if adesso_ms - ultimo < minuti_limite * 60_000 {
            return false;
        }
        self.invii.insert(chiave.to_string(), json!(adesso_ms));
        true
    }

    fn messaggio(
        &mut self,
        o: &Value,
        regola: &str,
        chiave: &str,
        testo: &str,
        adesso_ms: i64,
        minuti_limite: i64,
    ) -> bool {
        let nome = stringa(o.get("nome"));
        if !self.puo_inviare(&format!("{nome}|{chiave}"), adesso_ms, minuti_limite) {
            return false;
        }
        self.azioni.push(json!({
            "tipo": "messaggio",
            "regola": regola,
            "operaio": nome,
            "address": o.get("address").cloned().unwrap_or(Value::Null),
            "testo": testo
        }));
        true
    }

    fn segnala_bloccato(&mut self, o: &Value, richiamo: Option<&Value>, adesso_ms: i64) -> bool {
        let nome = stringa(o.get("nome"));
        if self
            .bloccati
            .get(&nome)
            .map(|v| !v.is_null())
            .unwrap_or(false)
        {
            return false;
        }
        let compito = richiamo
            .and_then(|r| r.get("compito"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| compito_di_richiamo(o, &json!({})));
        self.bloccati.insert(
            nome.clone(),
            json!({
                "dal": adesso_ms,
                "motivo": format!("{MASSIMO_RICHIAMI} richiami senza progresso"),
                "compito": compito,
                "address": o.get("address").cloned().unwrap_or(Value::Null)
            }),
        );
        self.azioni.push(json!({
            "tipo": "avviso",
            "regola": "r2",
            "operaio": nome,
            "address": o.get("address").cloned().unwrap_or(Value::Null),
            "destinatario": "coordinatore",
            "testo": format!("BLOCCATO {nome} ({}): {MASSIMO_RICHIAMI} richiami senza progresso su {compito}", stringa(o.get("address")))
        }));
        true
    }

    fn richiama(
        &mut self,
        o: &Value,
        regola: &str,
        testo: &str,
        compito: &str,
        adesso_ms: i64,
    ) -> bool {
        let nome = stringa(o.get("nome"));
        if self
            .bloccati
            .get(&nome)
            .map(|v| !v.is_null())
            .unwrap_or(false)
        {
            return false;
        }
        let precedente = self.richiami.get(&nome).cloned();
        if let Some(p) = &precedente {
            let ultimo = p.get("ultimo").and_then(Value::as_i64).unwrap_or(0);
            if adesso_ms - ultimo < MINUTI_INTERVALLO_RICHIAMO * 60_000 {
                return false;
            }
        }
        let count = precedente
            .as_ref()
            .and_then(|p| p.get("count"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
            + 1;
        if count > MASSIMO_RICHIAMI {
            self.segnala_bloccato(o, precedente.as_ref(), adesso_ms);
            return false;
        }
        let impronta = impronta_progresso(o);
        let nuovo = json!({
            "count": count,
            "ultimo": adesso_ms,
            "impronta": impronta,
            "compito": compito,
            "regola": regola
        });
        self.richiami.insert(nome.clone(), nuovo.clone());
        self.azioni.push(json!({
            "tipo": "richiamo",
            "regola": regola,
            "operaio": nome,
            "address": o.get("address").cloned().unwrap_or(Value::Null),
            "testo": testo,
            "compito": compito,
            "tentativo": count,
            "impronta": impronta
        }));
        if count >= MASSIMO_RICHIAMI {
            self.segnala_bloccato(o, Some(&nuovo), adesso_ms);
        }
        true
    }
}

fn segnali_nuclei(nuclei: &[Value], modificati: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for n in nuclei {
        let crate_nome = n.get("crate").and_then(Value::as_str).unwrap_or("");
        let pref = format!("crates/{crate_nome}/");
        let toccati: Vec<&String> = modificati
            .iter()
            .filter(|f| *f == &format!("crates/{crate_nome}") || f.starts_with(&pref))
            .collect();
        if toccati.is_empty() {
            continue;
        }
        let harness = toccati.iter().any(|f| {
            f.ends_with("formal_proofs.rs") || f.to_lowercase().ends_with("/formal_proofs.rs")
        });
        let registro = modificati.iter().any(|f| {
            f == "docs/formale/NUCLEI.md"
                || f == &format!("{pref}docs/formale/NUCLEI.md")
                || (f.starts_with(&pref) && f.to_lowercase().ends_with("docs/formale/nuclei.md"))
        });
        if !harness && !registro {
            out.push(format!(
                "Hai cambiato un nucleo ({}) senza toccare harness o registro: aggiorna la prova o scrivi BLOCKED:",
                n.get("id").and_then(Value::as_str).unwrap_or("")
            ));
        }
    }
    out
}

/// Evaluate all guard rules against the current workers without touching hc.
/// Returns `(azioni, nuovoStato)`.
pub fn valuta_guardia(input: &GuardiaInput) -> (Vec<Value>, Value) {
    let operai: Vec<Value> = input
        .operai
        .iter()
        .filter(|o| {
            let meta = input
                .operai_meta
                .get(stringa(o.get("nome")))
                .or_else(|| input.operai_meta.get(stringa(o.get("address"))))
                .cloned()
                .unwrap_or(json!({}));
            !del_giro(o, &meta)
        })
        .cloned()
        .collect();
    let stato = input.stato;
    let mut acc = Acc {
        invii: mappa(stato.get("invii")),
        cancello_attivo: stato.get("cancelloAttivo").cloned().unwrap_or(Value::Null),
        allertati: stato
            .get("allertatiCancello")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        idle: mappa(stato.get("idle")),
        chiusi: mappa(stato.get("chiusi")),
        richiami: mappa(stato.get("richiami")),
        bloccati: mappa(stato.get("bloccati")),
        lavoro: mappa(stato.get("lavoro")),
        attese: mappa(stato.get("attese")),
        azioni: Vec::new(),
    };
    let adesso = input.adesso_ms;
    let minuti_limite = input.minuti_limite;
    let processi = parse_ps_dettagliato(input.testo_ps);
    let cancello_ora = match input.cancello {
        Some(b) => b,
        None => rileva_cancello(input.testo_ps),
    };
    let unita_cancello = cancello_ora || rileva_unita_cancello(input.testo_ps);

    for o in &operai {
        let nome = stringa(o.get("nome"));
        let meta = input
            .operai_meta
            .get(&nome)
            .or_else(|| input.operai_meta.get(stringa(o.get("address"))))
            .cloned()
            .unwrap_or(json!({}));
        let worktrees: Vec<Value> = o
            .get("worktree")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let stato_o = stringa(o.get("stato"));

        if stato_o == "idle" {
            let prima = acc.idle.get(&nome).cloned();
            let dal = prima
                .as_ref()
                .and_then(|p| p.get("dal"))
                .and_then(Value::as_i64)
                .unwrap_or(adesso);
            let letture = prima
                .as_ref()
                .and_then(|p| p.get("letture"))
                .and_then(Value::as_i64)
                .unwrap_or(0)
                + 1;
            acc.idle
                .insert(nome.clone(), json!({"dal": dal, "letture": letture}));
        } else {
            acc.idle.remove(&nome);
        }

        let non_salvati_min = |w: &Value| -> i64 {
            w.get("nonSalvatiMinuti")
                .and_then(Value::as_i64)
                .unwrap_or(0)
        };
        if worktrees.iter().any(|w| {
            w.get("nonSalvati").and_then(Value::as_i64).unwrap_or(0) > 0
                && non_salvati_min(w) > MINUTI_NON_SALVATI
        }) {
            acc.messaggio(o, "a", "a", MESSAGGI_A, adesso, minuti_limite);
        }
        if worktrees
            .iter()
            .filter(|w| w.get("nonSalvati").and_then(Value::as_i64).unwrap_or(0) > 0)
            .count()
            > 1
        {
            acc.messaggio(o, "b", "b", MESSAGGI_B, adesso, minuti_limite);
        }
        let pr_presente = o.get("pr").map(|v| !v.is_null()).unwrap_or(false);
        let bloccato = o.get("bloccato").and_then(Value::as_bool).unwrap_or(false);
        if stato_o == "idle"
            && o.get("attivitaMinuti").and_then(Value::as_i64).unwrap_or(0) > MINUTI_IDLE
            && !pr_presente
            && !bloccato
        {
            acc.messaggio(o, "c", "c", MESSAGGI_C, adesso, minuti_limite);
        }
        if let Some(c) = o.get("contesto")
            && !c.is_null()
            && c.as_f64().unwrap_or(0.0) > 70.0
        {
            acc.messaggio(o, "e", "e", MESSAGGI_E, adesso, minuti_limite);
        }
        let debole = worktrees.iter().any(|w| {
            w.get("debole").and_then(Value::as_bool) == Some(true)
                || w.get("segnali")
                    .and_then(Value::as_array)
                    .map(|a| !a.is_empty())
                    .unwrap_or(false)
        });
        if debole {
            acc.messaggio(o, "g", "g", MESSAGGI_G, adesso, minuti_limite);
        }
        let prova_indebolita = worktrees.iter().any(|w| {
            w.get("provaIndebolita").and_then(Value::as_bool) == Some(true)
                || w.get("segnaliProva")
                    .and_then(Value::as_array)
                    .map(|a| !a.is_empty())
                    .unwrap_or(false)
        });
        if prova_indebolita {
            acc.messaggio(o, "j", "j", MESSAGGI_J, adesso, minuti_limite);
        }
        let mut segnali_nucleo: Vec<String> = Vec::new();
        for w in &worktrees {
            if let Some(arr) = w.get("segnaliNucleo").and_then(Value::as_array) {
                for s in arr {
                    if let Some(s) = s.as_str() {
                        segnali_nucleo.push(s.to_string());
                    }
                }
            } else {
                let nuclei = w
                    .get("nuclei")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let modificati: Vec<String> = w
                    .get("modificati")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                segnali_nucleo.extend(segnali_nuclei(&nuclei, &modificati));
            }
        }
        if !segnali_nucleo.is_empty()
            && acc.puo_inviare(&format!("{nome}|i"), adesso, minuti_limite)
        {
            acc.azioni.push(json!({
                "tipo": "messaggio",
                "regola": "i",
                "operaio": nome,
                "address": o.get("address").cloned().unwrap_or(Value::Null),
                "testo": segnali_nucleo[0]
            }));
        }

        let scadenza = meta
            .get("scadenza")
            .and_then(Value::as_str)
            .or_else(|| o.get("scadenza").and_then(Value::as_str));
        if let Some(scadenza) = scadenza
            && let Some(restano) = minuti_alla_scadenza(scadenza, input.adesso_min_giorno)
            && (0..=15).contains(&restano)
        {
            acc.messaggio(o, "h", "h", MESSAGGI_H, adesso, minuti_limite);
        }

        let atteso = match meta.get("atteso") {
            Some(v) if !v.is_null() => v.as_str().unwrap_or(ATTESO_PREDEFINITO).to_string(),
            _ => ATTESO_PREDEFINITO.to_string(),
        };
        if !atteso.is_empty() && !stringa(o.get("modello")).contains(&atteso) {
            let chiave = format!("{nome}|f");
            if stato_o == "idle" {
                if acc.puo_inviare(&chiave, adesso, minuti_limite) {
                    acc.azioni.push(json!({
                        "tipo": "riavvia",
                        "regola": "f",
                        "operaio": nome,
                        "address": o.get("address").cloned().unwrap_or(Value::Null),
                        "atteso": atteso,
                        "meta": meta
                    }));
                }
            } else if acc.puo_inviare(&chiave, adesso, minuti_limite) {
                acc.azioni.push(json!({
                    "tipo": "messaggio",
                    "regola": "f",
                    "operaio": nome,
                    "address": o.get("address").cloned().unwrap_or(Value::Null),
                    "testo": format!("Modello diverso da quello atteso ({atteso}): riavvia --avvia quando sei idle")
                }));
            }
        }

        // Recall and idle-kill rules (r1-r5).
        let mut chiudi_emesso = false;
        if input.richiama {
            let attesa = o.get("attesa").and_then(Value::as_bool) == Some(true)
                || o.get("attesa").and_then(Value::as_str) == Some("true")
                || o.get("statoVoto").and_then(Value::as_str) == Some("in attesa");
            let compito = compito_di_richiamo(o, &meta);
            let ha_compito = compito_aperto_operaio(o) || ordine_aperto_operaio(o, &meta);
            if !attesa {
                acc.attese.remove(&nome);
            }
            let mut precedente = acc.richiami.get(&nome).cloned();
            if let Some(p) = &precedente {
                let progresso = p
                    .get("impronta")
                    .and_then(Value::as_str)
                    .map(|imp| !imp.is_empty() && imp != impronta_progresso(o))
                    .unwrap_or(false);
                if progresso {
                    acc.richiami.remove(&nome);
                    acc.bloccati.remove(&nome);
                    acc.attese.remove(&nome);
                    precedente = None;
                }
            }
            if let Some(p) = &precedente
                && p.get("impronta")
                    .map(|v| v.is_null() || v.as_str() == Some(""))
                    .unwrap_or(true)
            {
                let mut nuovo = p.clone();
                if let Some(obj) = nuovo.as_object_mut() {
                    obj.insert("impronta".to_string(), json!(impronta_progresso(o)));
                }
                acc.richiami.insert(nome.clone(), nuovo.clone());
                precedente = Some(nuovo);
            }
            let bloccato_ora = acc
                .bloccati
                .get(&nome)
                .map(|v| !v.is_null())
                .unwrap_or(false);
            let count_prec = precedente
                .as_ref()
                .and_then(|p| p.get("count"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            if bloccato_ora {
                // already reported
            } else if precedente.is_some() && count_prec >= MASSIMO_RICHIAMI {
                if let Some(p) = &precedente {
                    let clone = p.clone();
                    acc.segnala_bloccato(o, Some(&clone), adesso);
                }
            } else if attesa {
                if unita_cancello {
                    if !acc.attese.get(&nome).map(|v| !v.is_null()).unwrap_or(false) {
                        acc.attese.insert(
                            nome.clone(),
                            json!({"dal": adesso, "compito": compito, "address": o.get("address").cloned().unwrap_or(Value::Null)}),
                        );
                    }
                } else {
                    let era_in_attesa =
                        acc.attese.get(&nome).map(|v| !v.is_null()).unwrap_or(false);
                    let dal = acc
                        .idle
                        .get(&nome)
                        .and_then(|v| v.get("dal"))
                        .and_then(Value::as_i64)
                        .unwrap_or(adesso);
                    let minuti_idle = std::cmp::max(
                        o.get("attivitaMinuti").and_then(Value::as_i64).unwrap_or(0),
                        (adesso - dal) / 60_000,
                    );
                    if (stato_o == "idle" && (era_in_attesa || minuti_idle > MINUTI_IDLE_RICHIAMO))
                        || stato_o == "working"
                    {
                        let testo = messaggi_richiamo_cancello_finito(&compito);
                        acc.richiama(o, "r5", &testo, &compito, adesso);
                    }
                }
            } else if stato_o == "idle" {
                let dal = acc
                    .idle
                    .get(&nome)
                    .and_then(|v| v.get("dal"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let da_stato = if dal > 0 { (adesso - dal) / 60_000 } else { 0 };
                let minuti_idle = std::cmp::max(
                    o.get("attivitaMinuti").and_then(Value::as_i64).unwrap_or(0),
                    da_stato,
                );
                if minuti_idle > MINUTI_IDLE_RICHIAMO && ha_compito && !bloccato {
                    let testo = messaggi_richiamo_riprendi(&compito);
                    acc.richiama(o, "r1", &testo, &compito, adesso);
                } else if minuti_idle >= MINUTI_LIBERO_KILL
                    && !ha_compito
                    && worktrees_puliti_operaio(o)
                    && !bloccato
                {
                    let rami: Vec<Value> = worktrees
                        .iter()
                        .filter_map(|w| w.get("ramo").and_then(Value::as_str))
                        .filter(|r| !r.is_empty() && *r != "-")
                        .map(|r| json!(r))
                        .collect();
                    acc.azioni.push(json!({
                        "tipo": "chiudi",
                        "regola": "r4",
                        "operaio": nome,
                        "address": o.get("address").cloned().unwrap_or(Value::Null),
                        "motivo": "libero, da chiudere",
                        "rami": rami,
                        "pr": []
                    }));
                    chiudi_emesso = true;
                }
            } else if stato_o == "working"
                && !attesa
                && !bloccato
                && minuti_senza_progresso_lavoro(o) > MINUTI_LAVORO_VUOTO
            {
                let testo = messaggi_richiamo_vuoto();
                acc.richiama(o, "r3", testo, &compito, adesso);
            }
        }

        let address = o.get("address").cloned().unwrap_or(Value::Null);
        let address_str = stringa(Some(&address));
        if stato_o == "idle"
            && !acc
                .chiusi
                .get(&address_str)
                .map(|v| !v.is_null())
                .unwrap_or(false)
        {
            let stato_idle = acc.idle.get(&nome).cloned();
            let chiusura = valuta_chiusura_operaio(
                o,
                adesso,
                stato_idle.as_ref(),
                &processi,
                input.cwd_di,
                false,
            );
            if chiusura.get("chiudibile").and_then(Value::as_bool) == Some(true) {
                if !chiudi_emesso {
                    acc.azioni.push(json!({
                        "tipo": "chiudi",
                        "regola": "k",
                        "operaio": nome,
                        "address": address,
                        "motivo": chiusura.get("motivoChiusura").cloned().unwrap_or(json!("")),
                        "rami": chiusura.get("rami").cloned().unwrap_or(json!([])),
                        "pr": chiusura.get("pr").cloned().unwrap_or(json!([]))
                    }));
                }
            } else {
                let dal = acc
                    .idle
                    .get(&nome)
                    .and_then(|v| v.get("dal"))
                    .and_then(Value::as_i64)
                    .unwrap_or(adesso);
                let minuti_idle = std::cmp::max(
                    o.get("attivitaMinuti").and_then(Value::as_i64).unwrap_or(0),
                    (adesso - dal) / 60_000,
                );
                if minuti_idle >= MINUTI_IDLE_CHIESTA
                    && acc.puo_inviare(&format!("{nome}|k"), adesso, minuti_limite)
                {
                    acc.azioni.push(json!({
                        "tipo": "messaggio",
                        "regola": "k",
                        "operaio": nome,
                        "address": o.get("address").cloned().unwrap_or(Value::Null),
                        "testo": MESSAGGI_K
                    }));
                }
            }
        }
    }

    if cancello_ora {
        let fermi = alberi_pesanti_cancello(
            &processi,
            &operai,
            input.worktree_root,
            input.radici_condivise,
            input.cwd_di,
        );
        let mut fermi_per_operaio: Vec<String> = Vec::new();
        for albero in &fermi {
            let nome = stringa(albero.get("operaio"));
            let address = albero.get("address").cloned().unwrap_or(Value::Null);
            let avvisa =
                !address.is_null() && acc.puo_inviare(&format!("{nome}|n"), adesso, minuti_limite);
            let comando = stringa(albero.get("comando"));
            acc.azioni.push(json!({
                "tipo": "ferma",
                "regola": "n",
                "operaio": nome,
                "address": address,
                "pids": albero.get("pids").cloned().unwrap_or(json!([])),
                "pid": albero.get("pid").cloned().unwrap_or(Value::Null),
                "comando": comando,
                "cwd": albero.get("cwd").cloned().unwrap_or(Value::Null),
                "avvisa": avvisa,
                "testo": format!("CANCELLO IN CORSO: fermato {comando}, lavora solo di modifica")
            }));
            if !nome.is_empty() {
                fermi_per_operaio.push(nome.clone());
            }
            if let Some(o) = operai.iter().find(|x| {
                stringa(x.get("address")) == stringa(Some(&address))
                    || stringa(x.get("nome")) == nome
            }) {
                let n = stringa(o.get("nome"));
                if !acc.allertati.iter().any(|a| a.as_str() == Some(&n)) {
                    acc.allertati.push(json!(n));
                }
            }
        }
        for o in &operai {
            let nome = stringa(o.get("nome"));
            let address = stringa(o.get("address"));
            if fermi_per_operaio.contains(&nome) || fermi_per_operaio.contains(&address) {
                continue;
            }
            let mut pids: Vec<u32> = Vec::new();
            if let Some(p) = o.get("pid").and_then(Value::as_u64)
                && p > 0
            {
                pids.push(p as u32);
            }
            if let Some(arr) = o.get("pids").and_then(Value::as_array) {
                for v in arr {
                    if let Some(p) = v.as_u64()
                        && p > 0
                        && !pids.contains(&(p as u32))
                    {
                        pids.push(p as u32);
                    }
                }
            }
            if processi_pesanti(input.testo_ps, &pids).is_empty() {
                continue;
            }
            let inviato = acc.messaggio(o, "d", "d", MESSAGGI_D, adesso, minuti_limite);
            let _ = inviato;
            if !acc.allertati.iter().any(|a| a.as_str() == Some(&nome)) {
                acc.allertati.push(json!(nome));
            }
        }
    } else if acc.cancello_attivo.as_bool() == Some(true) {
        for nome in acc.allertati.clone() {
            let Some(o) = operai
                .iter()
                .find(|x| stringa(x.get("nome")) == stringa(Some(&nome)))
            else {
                continue;
            };
            let n = stringa(o.get("nome"));
            if acc.puo_inviare(&format!("{n}|d-fine"), adesso, minuti_limite) {
                acc.azioni.push(json!({
                    "tipo": "messaggio",
                    "regola": "d",
                    "operaio": n,
                    "address": o.get("address").cloned().unwrap_or(Value::Null),
                    "testo": MESSAGGI_D_FINE
                }));
            }
        }
        acc.allertati.clear();
    }
    acc.cancello_attivo = json!(cancello_ora);
    let stato_nuovo = json!({
        "invii": acc.invii,
        "cancelloAttivo": acc.cancello_attivo,
        "allertatiCancello": acc.allertati,
        "idle": acc.idle,
        "chiusi": acc.chiusi,
        "richiami": acc.richiami,
        "bloccati": acc.bloccati,
        "lavoro": acc.lavoro,
        "attese": acc.attese
    });
    (acc.azioni, stato_nuovo)
}

pub fn leggi_stato_guardia(percorso: &std::path::Path) -> Value {
    let Ok(testo) = std::fs::read_to_string(percorso) else {
        return stato_guardia_vuoto();
    };
    let Ok(letto) = serde_json::from_str::<Value>(&testo) else {
        return stato_guardia_vuoto();
    };
    if !letto.is_object() {
        return stato_guardia_vuoto();
    }
    let mappa = |k: &str| -> Value {
        let v = letto.get(k);
        if v.map(Value::is_object).unwrap_or(false) {
            v.cloned().unwrap_or(json!({}))
        } else {
            json!({})
        }
    };
    let allertati = letto
        .get("allertatiCancello")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    json!({
        "invii": mappa("invii"),
        "cancelloAttivo": letto.get("cancelloAttivo").cloned().unwrap_or(Value::Null),
        "allertatiCancello": allertati,
        "idle": mappa("idle"),
        "chiusi": mappa("chiusi"),
        "richiami": mappa("richiami"),
        "bloccati": mappa("bloccati"),
        "lavoro": mappa("lavoro"),
        "attese": mappa("attese")
    })
}

pub fn scrivi_stato_guardia(percorso: &std::path::Path, stato: &Value) {
    if let Some(parent) = percorso.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(testo) = serde_json::to_string_pretty(stato) {
        let _ = std::fs::write(percorso, format!("{testo}\n"));
    }
}

/// Inputs for one synchronous guard pass (the port of `eseguiGuardia` used by
/// the native runner and its tests). Callbacks keep filesystem, clock and hc
/// out of the pure rule evaluator.
pub struct GuardiaRunner<'a> {
    pub solo_leggi: bool,
    pub richiama: bool,
    pub adesso_ms: i64,
    pub adesso_min_giorno: i64,
    pub stato_path: std::path::PathBuf,
    pub log_path: std::path::PathBuf,
    pub stato_md_path: std::path::PathBuf,
    pub chiusi_log_path: std::path::PathBuf,
    pub richiami_path: std::path::PathBuf,
    pub allerte_path: std::path::PathBuf,
    pub notifiche_pc_path: std::path::PathBuf,
    pub allerte_stato_path: std::path::PathBuf,
    pub bacheca_stato_path: std::path::PathBuf,
    pub messaggi_path: std::path::PathBuf,
    pub cartella_gate: std::path::PathBuf,
    pub coordinatore: Option<String>,
    pub operai_meta: Value,
    pub testo_ps: String,
    pub cancello: Option<bool>,
    pub worktree_root: String,
    pub radici_condivise: Vec<String>,
    pub terminali: Vec<Value>,
    pub raccogli: &'a dyn Fn() -> Vec<Value>,
    pub voti_fn: &'a dyn Fn(&Value) -> Value,
    pub hc_send: &'a dyn Fn(&str, &str) -> Result<(), String>,
    pub cwd_di: &'a dyn Fn(u32) -> Option<String>,
    pub minuti_limite: i64,
    pub notifica_ogni_minuti: i64,
}

pub struct GuardiaRunnerEsito {
    pub inviate: Vec<Value>,
    pub allerte: Vec<Value>,
    pub ripetizioni: Vec<Value>,
}

fn annota_riga(percorso: &std::path::Path, riga: &str) {
    if let Some(parent) = percorso.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(percorso)
    {
        use std::io::Write;
        let _ = writeln!(file, "{riga}");
    }
}

fn valore_vero(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Null) | None => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn voto_numerico_runner(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

fn leggi_messaggi_jsonl(percorso: &std::path::Path) -> Vec<Value> {
    let Ok(testo) = std::fs::read_to_string(percorso) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for riga in testo.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(letto) = serde_json::from_str::<Value>(riga) else {
            continue;
        };
        if !letto.is_object() {
            continue;
        }
        let testo_msg = letto
            .get("testo")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let in_risposta = letto
            .get("inRispostaA")
            .or_else(|| letto.get("in_risposta_a"))
            .and_then(|v| {
                if v.is_null() || v.as_str() == Some("") {
                    None
                } else {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                }
            });
        let id = letto
            .get("id")
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
            .unwrap_or(0);
        out.push(json!({
            "id": id,
            "da": letto.get("da").and_then(Value::as_str).unwrap_or(""),
            "a": letto.get("a").and_then(Value::as_str).unwrap_or(""),
            "testo": testo_msg,
            "inRispostaA": in_risposta,
            "ts": letto.get("ts").and_then(Value::as_str).unwrap_or(""),
            "letto": letto.get("letto").and_then(Value::as_bool).unwrap_or(false),
            "richiedeRisposta": crate::allerte::richiede_risposta(&testo_msg),
        }));
    }
    out
}

fn risolvi_coordinatore(esplicito: Option<&str>, terminali: &[Value]) -> Option<String> {
    if let Some(c) = esplicito.filter(|s| !s.is_empty()) {
        return Some(c.to_string());
    }
    if let Ok(env) = std::env::var("TEAMSWARM_COORDINATORE")
        && !env.trim().is_empty()
    {
        return Some(env);
    }
    for t in terminali {
        let nome = stringa(t.get("nome"));
        let address = stringa(t.get("address"));
        let testo = format!("{nome} {address}").to_lowercase();
        if testo.contains("coordinator")
            || testo.contains("coordinatore")
            || nome == "t3j"
            || address == "t3j"
        {
            let a = stringa(t.get("address"));
            if !a.is_empty() {
                return Some(a);
            }
        }
    }
    None
}

/// Run one guard pass: evaluate rules, deliver actions, evaluate automatic
/// alerts, write the alert files and noticeboard line, and persist state.
pub fn esegui_guardia(op: &GuardiaRunner<'_>) -> Result<GuardiaRunnerEsito, String> {
    let iso = crate::allerte::ms_iso(op.adesso_ms);
    let visti = (op.raccogli)();
    let meta = &op.operai_meta;
    let operai: Vec<Value> = visti
        .iter()
        .filter(|o| {
            let m = meta
                .get(stringa(o.get("nome")))
                .or_else(|| meta.get(stringa(o.get("address"))))
                .cloned()
                .unwrap_or(json!({}));
            !del_giro(o, &m)
        })
        .cloned()
        .collect();

    // stato.md snapshot (one line per worker seen).
    if let Some(parent) = op.stato_md_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let testo_stato = if visti.is_empty() {
        "Nessun operaio con etichetta teamswarm=1.".to_string()
    } else {
        visti
            .iter()
            .map(|o| {
                format!(
                    "{} {} {}",
                    stringa(o.get("nome")),
                    stringa(o.get("address")),
                    stringa(o.get("stato"))
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let _ = std::fs::write(&op.stato_md_path, format!("{testo_stato}\n"));

    let stato = leggi_stato_guardia(&op.stato_path);
    let stato_per_guardia = if op.solo_leggi {
        let mut s = stato.clone();
        if let Some(obj) = s.as_object_mut() {
            obj.insert("invii".into(), json!({}));
        }
        s
    } else {
        stato.clone()
    };
    let (azioni, mut nuovo_stato) = valuta_guardia(&GuardiaInput {
        operai: &operai,
        adesso_ms: op.adesso_ms,
        adesso_min_giorno: op.adesso_min_giorno,
        stato: &stato_per_guardia,
        testo_ps: &op.testo_ps,
        operai_meta: meta,
        cancello: op.cancello,
        minuti_limite: op.minuti_limite,
        richiama: op.richiama,
        cwd_di: op.cwd_di,
        worktree_root: &op.worktree_root,
        radici_condivise: &op.radici_condivise,
    });

    let mut inviate: Vec<Value> = Vec::new();
    for azione in &azioni {
        let tipo = stringa(azione.get("tipo"));
        let nome = stringa(azione.get("operaio"));
        let address = stringa(azione.get("address"));
        let regola = stringa(azione.get("regola"));
        if op.solo_leggi {
            let dettaglio = if tipo == "chiudi" {
                format!("chiuderebbe {address} ({})", stringa(azione.get("motivo")))
            } else if tipo == "ferma" {
                format!(
                    "fermerebbe PID {} comando {}",
                    stringa(azione.get("pids")),
                    stringa(azione.get("comando"))
                )
            } else if tipo == "riavvia" {
                "riavvio --avvia".to_string()
            } else {
                stringa(azione.get("testo"))
            };
            annota_riga(
                &op.log_path,
                &format!("{iso} solo-leggi {nome} regola {regola}: {dettaglio}"),
            );
            continue;
        }
        match tipo.as_str() {
            "messaggio" | "richiamo" => {
                let testo = stringa(azione.get("testo"));
                match (op.hc_send)(&address, &testo) {
                    Ok(()) => {
                        annota_riga(
                            &op.log_path,
                            &format!("{iso} {nome} regola {regola}: {testo}"),
                        );
                        if tipo == "richiamo" {
                            annota_riga(
                                &op.richiami_path,
                                &json!({
                                    "ts": iso,
                                    "evento": "richiamo",
                                    "operaio": nome,
                                    "address": address,
                                    "regola": regola,
                                    "compito": azione.get("compito").cloned().unwrap_or(Value::Null),
                                    "tentativo": azione.get("tentativo").cloned().unwrap_or(json!(1)),
                                    "testo": testo,
                                    "impronta": azione.get("impronta").cloned().unwrap_or(Value::Null)
                                })
                                .to_string(),
                            );
                        }
                        inviate.push(azione.clone());
                    }
                    Err(errore) => annota_riga(
                        &op.log_path,
                        &format!("{iso} {nome} regola {regola} ERRORE invio: {errore}"),
                    ),
                }
            }
            "avviso" => {
                let testo = stringa(azione.get("testo"));
                annota_riga(
                    &op.log_path,
                    &format!("{iso} {nome} regola {regola}: {testo}"),
                );
                annota_riga(
                    &op.richiami_path,
                    &json!({
                        "ts": iso,
                        "evento": "bloccato",
                        "operaio": nome,
                        "address": address,
                        "regola": regola,
                        "destinatario": azione.get("destinatario").cloned().unwrap_or(json!("coordinatore")),
                        "testo": testo
                    })
                    .to_string(),
                );
                if let Some(coord) = risolvi_coordinatore(op.coordinatore.as_deref(), &op.terminali)
                {
                    let _ = (op.hc_send)(&coord, &testo);
                }
                inviate.push(azione.clone());
            }
            "riavvia" => {
                let atteso = stringa(azione.get("atteso"));
                let ordine_file = azione
                    .get("meta")
                    .and_then(|m| m.get("ordineFile"))
                    .and_then(Value::as_str)
                    .map(std::path::PathBuf::from);
                let ha_ordine = ordine_file.map(|p| p.exists()).unwrap_or(false);
                if !ha_ordine {
                    let _ = (op.hc_send)(
                        &address,
                        &format!("Modello diverso da quello atteso ({atteso}): riavvia --avvia"),
                    );
                }
                annota_riga(
                    &op.log_path,
                    &format!("{iso} {nome} regola {regola}: riavvio --avvia"),
                );
                inviate.push(azione.clone());
            }
            "chiudi" => {
                let motivo = stringa(azione.get("motivo"));
                annota_riga(
                    &op.chiusi_log_path,
                    &format!("{iso} {address} {nome} motivo={motivo} ramo=- pr=-"),
                );
                annota_riga(
                    &op.log_path,
                    &format!("{iso} {nome} regola {regola}: chiuso {address} ({motivo})"),
                );
                if let Some(map) = nuovo_stato.get_mut("chiusi").and_then(Value::as_object_mut) {
                    map.insert(address.clone(), json!(iso));
                }
                inviate.push(azione.clone());
            }
            "ferma" => {
                annota_riga(
                    &op.log_path,
                    &format!("{iso} {nome} regola {regola}: fermo {address}"),
                );
                inviate.push(azione.clone());
            }
            _ => {}
        }
    }

    let mut allerte_out: Vec<Value> = Vec::new();
    let mut ripetizioni_out: Vec<Value> = Vec::new();
    if !op.solo_leggi {
        let log_testo = std::fs::read_to_string(&op.log_path).unwrap_or_default();
        let risultati_voti = (op.voti_fn)(&json!({
            "operai": operai,
            "logGuardia": log_testo
        }));
        let mut voti_per_nome: BTreeMap<String, Value> = BTreeMap::new();
        if let Some(lista) = risultati_voti.as_array() {
            for (i, r) in lista.iter().enumerate() {
                if !r.is_object() {
                    continue;
                }
                if let Some(nome) = r
                    .get("nome")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    voti_per_nome.insert(format!("n:{nome}"), r.clone());
                }
                if let Some(addr) = r
                    .get("address")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    voti_per_nome.insert(format!("a:{addr}"), r.clone());
                }
                if let Some(o) = operai.get(i)
                    && let Some(nome) = o.get("nome").and_then(Value::as_str)
                {
                    voti_per_nome.insert(format!("i:{nome}"), r.clone());
                }
            }
        } else if let Some(obj) = risultati_voti.as_object() {
            for (k, r) in obj {
                voti_per_nome.insert(format!("n:{k}"), r.clone());
            }
        }

        let mut agenti_non_attivi: BTreeSet<String> = BTreeSet::new();
        let segna = |set: &mut BTreeSet<String>, valore: Option<&Value>| {
            if let Some(v) = valore {
                let s = stringa(Some(v)).trim().to_lowercase();
                if !s.is_empty() {
                    set.insert(s);
                }
            }
        };
        for t in &op.terminali {
            if stringa(t.get("state")).to_lowercase() == "finished" {
                segna(&mut agenti_non_attivi, t.get("address"));
                segna(&mut agenti_non_attivi, t.get("nome"));
                segna(&mut agenti_non_attivi, t.get("proprietario"));
            }
        }
        for o in &operai {
            let stato_o = stringa(o.get("stato")).to_lowercase();
            if stato_o == "finito" || stato_o == "finished" {
                segna(&mut agenti_non_attivi, o.get("nome"));
                segna(&mut agenti_non_attivi, o.get("address"));
                segna(&mut agenti_non_attivi, o.get("proprietario"));
            }
        }
        if let Some(chiusi) = nuovo_stato.get("chiusi").and_then(Value::as_object) {
            for address in chiusi.keys() {
                agenti_non_attivi.insert(address.trim().to_lowercase());
                if let Some(o) = operai.iter().find(|o| {
                    stringa(o.get("address")) == *address || stringa(o.get("nome")) == *address
                }) {
                    segna(&mut agenti_non_attivi, o.get("nome"));
                    segna(&mut agenti_non_attivi, o.get("address"));
                    segna(&mut agenti_non_attivi, o.get("proprietario"));
                }
                if let Some(t) = op.terminali.iter().find(|t| {
                    stringa(t.get("address")) == *address || stringa(t.get("nome")) == *address
                }) {
                    segna(&mut agenti_non_attivi, t.get("nome"));
                    segna(&mut agenti_non_attivi, t.get("address"));
                    segna(&mut agenti_non_attivi, t.get("proprietario"));
                }
            }
        }

        let candidati: Vec<Value> = operai
            .iter()
            .map(|o| {
                let nome = stringa(o.get("nome"));
                let address = stringa(o.get("address"));
                let m = meta
                    .get(&nome)
                    .or_else(|| meta.get(&address))
                    .cloned()
                    .unwrap_or(json!({}));
                let risultato = voti_per_nome
                    .get(&format!("i:{nome}"))
                    .or_else(|| voti_per_nome.get(&format!("n:{nome}")))
                    .or_else(|| voti_per_nome.get(&format!("a:{address}")))
                    .or_else(|| voti_per_nome.get(&format!("n:{address}")))
                    .cloned();
                let voto_grezzo = match &risultato {
                    Some(r) if r.is_object() => r
                        .get("voto")
                        .filter(|v| !v.is_null())
                        .or_else(|| r.get("valore"))
                        .cloned(),
                    Some(r) => Some(r.clone()),
                    None => None,
                };
                let voto = voto_numerico_runner(voto_grezzo.as_ref());
                let attesa = risultato
                    .as_ref()
                    .and_then(|r| r.get("stato"))
                    .and_then(Value::as_str)
                    == Some("in attesa")
                    || o.get("attesa").and_then(Value::as_bool) == Some(true)
                    || o.get("attesa").and_then(Value::as_str) == Some("true")
                    || o.get("statoVoto").and_then(Value::as_str) == Some("in attesa");
                let ha_compito = compito_aperto_operaio(o) || ordine_aperto_operaio(o, &m);
                let fermo = stringa(o.get("stato")) == "idle";
                let minuti_fermo = if fermo {
                    o.get("attivitaMinuti")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0)
                } else {
                    0.0
                };
                let ha_pr = valore_vero(o.get("pr"))
                    || o.get("worktree")
                        .and_then(Value::as_array)
                        .map(|ws| ws.iter().any(|w| valore_vero(w.get("pr"))))
                        .unwrap_or(false);
                let stato_o = stringa(o.get("stato")).to_lowercase();
                let finito = (stato_o == "finito" || stato_o == "finished")
                    || agenti_non_attivi.contains(&nome.trim().to_lowercase())
                    || agenti_non_attivi.contains(&address.trim().to_lowercase());
                json!({
                    "nome": nome,
                    "address": address,
                    "voto": voto,
                    "attesa": attesa,
                    "haCompito": ha_compito,
                    "minutiFermo": minuti_fermo,
                    "working": stringa(o.get("stato")) == "working",
                    "minutiSenzaProgresso": minuti_senza_progresso_lavoro(o),
                    "haPr": ha_pr,
                    "finito": finito
                })
            })
            .collect();

        let stato_allerte = crate::allerte::leggi_stato_allerte(&op.allerte_stato_path);
        let cancello = crate::allerte::leggi_ultimo_cancello_allerta(&op.cartella_gate);
        let messaggi = leggi_messaggi_jsonl(&op.messaggi_path);
        let agenti_finiti: Vec<String> = agenti_non_attivi.iter().cloned().collect();
        let esito_allerte = crate::allerte::valuta_allerte(&crate::allerte::ValutaInput {
            candidati: &candidati,
            voti: None,
            stato: &stato_allerte,
            adesso_ms: op.adesso_ms,
            cancello: Some(&cancello),
            messaggi: &messaggi,
            agenti_finiti: &agenti_finiti,
            agenti_chiusi: &[],
            notifica_ogni_minuti: op.notifica_ogni_minuti,
        });
        let indirizzo_coord = risolvi_coordinatore(op.coordinatore.as_deref(), &op.terminali);
        for riga in &esito_allerte.allerte {
            let row = json!({
                "ts": riga.get("ts").cloned().unwrap_or(Value::Null),
                "livello": riga.get("livello").cloned().unwrap_or(Value::Null),
                "agente": riga.get("agente").cloned().unwrap_or(Value::Null),
                "motivo": riga.get("motivo").cloned().unwrap_or(Value::Null),
                "voto": riga.get("voto").cloned().unwrap_or(Value::Null)
            });
            crate::allerte::aggiungi_allerta(&op.allerte_path, &row)?;
            crate::allerte::aggiungi_notifica_pc(&op.notifiche_pc_path, &row)?;
            crate::allerte::prependi_allerta_bacheca(&op.bacheca_stato_path, &row)?;
            annota_riga(
                &op.log_path,
                &format!(
                    "{iso} ALLERTA [{}] {}: {}",
                    stringa(row.get("livello")),
                    stringa(row.get("agente")),
                    stringa(row.get("motivo"))
                ),
            );
            if let Some(coord) = &indirizzo_coord
                && let Err(errore) =
                    (op.hc_send)(coord, &crate::allerte::formatta_riga_allerta(&row))
            {
                annota_riga(
                    &op.log_path,
                    &format!("{iso} ALLERTA invio coordinatore {coord} ERRORE: {errore}"),
                );
            }
            allerte_out.push(row);
        }
        for ripetizione in &esito_allerte.ripetizioni {
            let id = stringa(ripetizione.get("id"));
            let a = stringa(ripetizione.get("a"));
            let destinatario = op
                .terminali
                .iter()
                .find(|t| stringa(t.get("address")) == a || stringa(t.get("nome")) == a)
                .map(|t| stringa(t.get("address")))
                .filter(|addr| !addr.is_empty())
                .unwrap_or(a);
            let testo = stringa(ripetizione.get("testo"));
            match (op.hc_send)(&destinatario, &testo) {
                Ok(()) => annota_riga(
                    &op.log_path,
                    &format!("{iso} ALLERTA promemoria messaggio #{id} a {destinatario}"),
                ),
                Err(errore) => annota_riga(
                    &op.log_path,
                    &format!("{iso} ALLERTA promemoria messaggio #{id} ERRORE: {errore}"),
                ),
            }
            ripetizioni_out.push(ripetizione.clone());
        }
        crate::allerte::scrivi_stato_allerte(&op.allerte_stato_path, &esito_allerte.stato)?;
    }

    if !op.solo_leggi {
        scrivi_stato_guardia(&op.stato_path, &nuovo_stato);
    }
    let di_giro = visti.len().saturating_sub(operai.len());
    annota_riga(
        &op.log_path,
        &format!(
            "{iso} giro: {} operai, {} azioni{}{}",
            operai.len(),
            azioni.len(),
            if di_giro > 0 {
                format!(", {di_giro} di un giro non toccati")
            } else {
                String::new()
            },
            if op.solo_leggi { " (solo-leggi)" } else { "" }
        ),
    );
    let _ = &mut nuovo_stato;
    Ok(GuardiaRunnerEsito {
        inviate,
        allerte: allerte_out,
        ripetizioni: ripetizioni_out,
    })
}

#[cfg(test)]
mod regole_tests {
    use super::*;
    use serde_json::json;

    fn base_operaio(extra: Value) -> Value {
        let mut base = json!({
            "address": "t1",
            "nome": "w1",
            "stato": "idle",
            "modello": "DeepSeek V4.1 Flash Free Zen (rotator)",
            "attivitaMinuti": 1,
            "contesto": 10,
            "cwd": "/wt",
            "pid": null,
            "worktree": [{
                "percorso": "/wt",
                "ramo": "lavoro/x",
                "avanti": 0,
                "nonSalvati": 0,
                "nonSalvatiMinuti": null,
                "debole": false,
                "segnali": []
            }],
            "pr": null,
            "consegna": null,
            "prova": null,
            "debole": false,
            "bloccato": false
        });
        if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                b.insert(k.clone(), v.clone());
            }
        }
        base
    }

    fn adesso_ms(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> i64 {
        // UTC epoch for constant test timestamps (no local offset needed here)
        let giorni = days_from_civil(y, mo, d);
        giorni * 86_400_000 + (h * 60 + mi) * 60_000
    }

    fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146097 + doe - 719468
    }

    fn ms(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> i64 {
        adesso_ms(y, mo, d, h, mi)
    }

    fn min_giorno(h: i64, mi: i64) -> i64 {
        h * 60 + mi
    }

    fn testi(azioni: &[Value]) -> Vec<String> {
        azioni
            .iter()
            .map(|a| {
                a.get("testo")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| stringa(a.get("tipo")))
            })
            .collect()
    }

    fn run(op: &[Value], adesso: i64, stato: &Value, ps: &str) -> (Vec<Value>, Value) {
        valuta_guardia(&GuardiaInput {
            operai: op,
            adesso_ms: adesso,
            adesso_min_giorno: 2 * 60 + 20,
            stato,
            testo_ps: ps,
            operai_meta: &json!({}),
            cancello: None,
            minuti_limite: MINUTI_LIMITE_RICHIAMO,
            richiama: true,
            cwd_di: &|_| None,
            worktree_root: "/home/utente/.cache/wt",
            radici_condivise: &[],
        })
    }

    #[test]
    fn ps_and_gate_detection() {
        let hex = "a".repeat(40);
        assert!(rileva_cancello(&format!(
            "er0s-ci 100 1 bash -s -- {hex}\n"
        )));
        assert!(!rileva_cancello(&format!(
            "autcir 100 1 bash -s -- {hex}\n"
        )));
        assert!(!rileva_cancello("er0s-ci 100 1 bash -s -- corto\n"));
        assert_eq!(
            parse_ps("autcir 200 1 zsh\n"),
            vec![Processo {
                utente: "autcir".into(),
                pid: 200,
                ppid: 1,
                tempo: None,
                comando: "zsh".into()
            }]
        );
    }

    #[test]
    fn heavy_processes_only_descendants() {
        let ps = [
            "autcir 200 1 zsh",
            "autcir 201 200 cargo build",
            "autcir 202 201 rustc lib.rs",
            "autcir 300 1 cargo test",
            "autcir 400 200 bun test",
        ]
        .join("\n");
        let pids: Vec<u32> = processi_pesanti(&ps, &[200])
            .iter()
            .map(|p| p.pid)
            .collect();
        assert_eq!(pids, vec![201, 202, 400]);
        assert!(processi_pesanti(&ps, &[]).is_empty());
    }

    #[test]
    fn rules_a_to_h() {
        let adesso = ms(2026, 12, 19, 2, 20);
        let vuoto = stato_guardia_vuoto();

        let w = base_operaio(json!({
            "worktree": [{"percorso": "/wt", "ramo": "lavoro/x", "nonSalvati": 1, "nonSalvatiMinuti": 20, "segnali": []}]
        }));
        let (a, _) = run(&[w], adesso, &vuoto, "");
        assert!(testi(&a).contains(&MESSAGGI_A.to_string()));
        let w15 = base_operaio(json!({
            "worktree": [{"percorso": "/wt", "ramo": "lavoro/x", "nonSalvati": 1, "nonSalvatiMinuti": 15, "segnali": []}]
        }));
        let (a, _) = run(&[w15], adesso, &vuoto, "");
        assert!(!testi(&a).contains(&MESSAGGI_A.to_string()));

        let b = base_operaio(json!({
            "worktree": [
                {"percorso": "/a", "ramo": "lavoro/a", "nonSalvati": 1, "nonSalvatiMinuti": 2, "segnali": []},
                {"percorso": "/b", "ramo": "lavoro/b", "nonSalvati": 1, "nonSalvatiMinuti": 2, "segnali": []}
            ]
        }));
        let (a, _) = run(&[b], adesso, &vuoto, "");
        assert!(testi(&a).contains(&MESSAGGI_B.to_string()));

        let (a, _) = run(
            &[base_operaio(json!({"attivitaMinuti": 11}))],
            adesso,
            &vuoto,
            "",
        );
        assert!(testi(&a).contains(&MESSAGGI_C.to_string()));
        let (a, _) = run(
            &[base_operaio(
                json!({"attivitaMinuti": 11, "pr": {"numero": 3}}),
            )],
            adesso,
            &vuoto,
            "",
        );
        assert!(!testi(&a).contains(&MESSAGGI_C.to_string()));
        let (a, _) = run(
            &[base_operaio(
                json!({"attivitaMinuti": 11, "bloccato": true}),
            )],
            adesso,
            &vuoto,
            "",
        );
        assert!(!testi(&a).contains(&MESSAGGI_C.to_string()));

        let hex = "b".repeat(40);
        let ps = [
            format!("er0s-ci 100 1 bash -s -- {hex}"),
            "autcir 200 1 zsh".to_string(),
            "autcir 201 200 cargo build".to_string(),
        ]
        .join("\n");
        let w = base_operaio(json!({"pid": 200}));
        let (azioni, stato1) = run(std::slice::from_ref(&w), adesso, &vuoto, &ps);
        assert_eq!(testi(&azioni), vec![MESSAGGI_D.to_string()]);
        assert_eq!(stato1["cancelloAttivo"], json!(true));
        assert_eq!(stato1["allertatiCancello"], json!(["w1"]));
        let (azioni, stato2) = run(&[w], adesso + 2 * 60_000, &stato1, "");
        assert_eq!(testi(&azioni), vec![MESSAGGI_D_FINE.to_string()]);
        assert_eq!(stato2["cancelloAttivo"], json!(false));
        assert_eq!(stato2["allertatiCancello"], json!([]));

        let (a, _) = run(&[base_operaio(json!({"contesto": 71}))], adesso, &vuoto, "");
        assert!(testi(&a).contains(&MESSAGGI_E.to_string()));
        let (a, _) = run(&[base_operaio(json!({"contesto": 70}))], adesso, &vuoto, "");
        assert!(!testi(&a).contains(&MESSAGGI_E.to_string()));

        let (a, _) = run(
            &[base_operaio(
                json!({"modello": "Altro modello", "stato": "idle"}),
            )],
            adesso,
            &vuoto,
            "",
        );
        assert_eq!(a.len(), 1);
        assert_eq!(a[0]["tipo"], json!("riavvia"));
        assert_eq!(a[0]["regola"], json!("f"));
        let (a, _) = run(
            &[base_operaio(
                json!({"modello": "Altro modello", "stato": "working"}),
            )],
            adesso,
            &vuoto,
            "",
        );
        assert_eq!(a.len(), 1);
        assert_eq!(a[0]["tipo"], json!("messaggio"));
        let (a, _) = run(&[base_operaio(json!({}))], adesso, &vuoto, "");
        assert!(a.is_empty());

        let w = base_operaio(json!({
            "worktree": [{"percorso": "/wt", "ramo": "lavoro/x", "nonSalvati": 0, "segnali": ["expect tolto"], "debole": true}]
        }));
        let (a, _) = run(&[w], adesso, &vuoto, "");
        assert_eq!(testi(&a), vec![MESSAGGI_G.to_string()]);

        assert_eq!(minuti_alla_scadenza("02:30", min_giorno(2, 20)), Some(10));
        let (a, _) = valuta_guardia(&GuardiaInput {
            operai: &[base_operaio(json!({}))],
            adesso_ms: adesso,
            adesso_min_giorno: min_giorno(2, 20),
            stato: &vuoto,
            testo_ps: "",
            operai_meta: &json!({"w1": {"scadenza": "02:30"}}),
            cancello: None,
            minuti_limite: MINUTI_LIMITE_RICHIAMO,
            richiama: true,
            cwd_di: &|_| None,
            worktree_root: "/home/utente/.cache/wt",
            radici_condivise: &[],
        });
        assert_eq!(testi(&a), vec![MESSAGGI_H.to_string()]);
    }

    #[test]
    fn rate_limit_one_message_per_ten_minutes() {
        let adesso = ms(2026, 12, 19, 2, 20);
        let w = base_operaio(json!({
            "worktree": [{"percorso": "/wt", "ramo": "lavoro/x", "nonSalvati": 1, "nonSalvatiMinuti": 20, "segnali": []}]
        }));
        let (a1, s1) = run(std::slice::from_ref(&w), adesso, &stato_guardia_vuoto(), "");
        assert_eq!(a1.len(), 1);
        let (a2, s2) = run(std::slice::from_ref(&w), adesso + 5 * 60_000, &s1, "");
        assert!(a2.is_empty());
        let (a3, _) = run(&[w], adesso + 11 * 60_000, &s2, "");
        assert_eq!(a3.len(), 1);
    }

    #[test]
    fn closure_requires_two_idle_reads_and_clean_tree() {
        let adesso = ms(2026, 12, 19, 3, 0);
        let pronto = |_extra: Value| -> Value {
            base_operaio(json!({
                "stato": "idle",
                "attivitaMinuti": 10,
                "worktree": [{
                    "percorso": "/wt",
                    "ramo": "lavoro/x",
                    "avanti": 2,
                    "spinto": true,
                    "pulito": true,
                    "nonSalvati": 0,
                    "nonSalvatiMinuti": null,
                    "debole": false,
                    "segnali": [],
                    "pr": {"numero": 7, "stato": "OPEN", "bozza": true}
                }],
                "pr": {"numero": 7, "stato": "OPEN", "bozza": true},
                "esito": {"resta": false, "serve": false},
                "resta": false,
                "serve": false
            }))
        };
        let _ = pronto;
        let w = {
            let mut v = base_operaio(json!({
                "stato": "idle",
                "attivitaMinuti": 10,
                "worktree": [{
                    "percorso": "/wt",
                    "ramo": "lavoro/x",
                    "avanti": 2,
                    "spinto": true,
                    "pulito": true,
                    "nonSalvati": 0,
                    "nonSalvatiMinuti": null,
                    "debole": false,
                    "segnali": [],
                    "pr": {"numero": 7, "stato": "OPEN", "bozza": true}
                }],
                "pr": {"numero": 7, "stato": "OPEN", "bozza": true},
                "esito": {"resta": false, "serve": false},
                "resta": false,
                "serve": false
            }));
            v["attivitaMinuti"] = json!(10);
            v
        };
        let (primo, s1) = run(std::slice::from_ref(&w), adesso, &stato_guardia_vuoto(), "");
        assert!(primo.iter().all(|a| a["tipo"] != json!("chiudi")));
        assert_eq!(s1["idle"]["w1"], json!({"dal": adesso, "letture": 1}));
        let (dopo, _) = run(std::slice::from_ref(&w), adesso + 5 * 60_000, &s1, "");
        let chiudi = dopo.iter().find(|a| a["tipo"] == json!("chiudi")).cloned();
        let chiudi = chiudi.expect("chiusura");
        assert_eq!(chiudi["regola"], json!("k"));
        assert_eq!(chiudi["address"], json!("t1"));
        assert_eq!(chiudi["rami"], json!(["lavoro/x"]));
        assert_eq!(chiudi["pr"], json!([7]));

        let mut working = w.clone();
        working["stato"] = json!("working");
        let (giro, s2) = run(&[working], adesso, &s1, "");
        assert!(giro.iter().all(|a| a["tipo"] != json!("chiudi")));
        assert!(s2["idle"].get("w1").is_none());
    }

    #[test]
    fn closure_missing_conditions_and_live_processes() {
        let adesso = ms(2026, 12, 19, 3, 0);
        let sporco = base_operaio(json!({
            "stato": "idle",
            "attivitaMinuti": 10,
            "worktree": [{
                "percorso": "/wt",
                "ramo": "lavoro/x",
                "avanti": 2,
                "spinto": true,
                "pulito": false,
                "nonSalvati": 1,
                "nonSalvatiMinuti": 5,
                "debole": false,
                "segnali": [],
                "pr": {"numero": 7, "stato": "OPEN", "bozza": true}
            }],
            "pr": {"numero": 7, "stato": "OPEN", "bozza": true},
            "resta": false,
            "serve": false
        }));
        let c = valuta_chiusura_operaio(
            &sporco,
            adesso,
            Some(&json!({"dal": adesso - 6 * 60_000, "letture": 2})),
            &[],
            &|_| None,
            false,
        );
        assert_eq!(c["chiudibile"], json!(false));
        let motivi = c["motivi"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("; ");
        assert!(motivi.contains("worktree sporco"));

        let w = base_operaio(json!({
            "stato": "idle",
            "attivitaMinuti": 10,
            "pid": 200,
            "worktree": [{
                "percorso": "/wt",
                "ramo": "lavoro/x",
                "avanti": 2,
                "spinto": true,
                "pulito": true,
                "nonSalvati": 0,
                "nonSalvatiMinuti": null,
                "pr": {"numero": 7, "stato": "OPEN", "bozza": true}
            }],
            "pr": {"numero": 7, "stato": "OPEN", "bozza": true},
            "resta": false,
            "serve": false
        }));
        let ps = [
            "autcir 200 1 20 zsh",
            "autcir 201 200 5 node server.js",
            "autcir 300 1 5 cargo test",
        ]
        .join("\n");
        let processi = parse_ps_dettagliato(&ps);
        let c = valuta_chiusura_operaio(
            &w,
            adesso,
            Some(&json!({"dal": adesso - 10 * 60_000, "letture": 2})),
            &processi,
            &|pid| {
                if pid == 300 {
                    Some("/wt".to_string())
                } else {
                    None
                }
            },
            false,
        );
        assert_eq!(c["chiudibile"], json!(false));
        let motivi = c["motivi"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("; ");
        assert!(motivi.contains("processi vivi: 201 node server.js, 300 cargo test"));
    }

    #[test]
    fn orphans_sccache_and_finished_terminals() {
        let senza = analizza_orfani(
            "autcir 900 1 120 /usr/bin/sccache\n",
            &|_| None,
            &["autcir".to_string()],
            &Map::new(),
            &json!([]),
            None,
        );
        assert_eq!(
            senza["sccache"],
            json!([{"utente": "autcir", "pids": [900], "porta": null}])
        );
        let con = analizza_orfani(
            "autcir 900 1 120 /usr/bin/sccache\nautcir 901 1 3 cargo build\n",
            &|_| None,
            &["autcir".to_string()],
            &Map::new(),
            &json!([]),
            None,
        );
        assert_eq!(con["sccache"], json!([]));
        let ps = [
            "autcir 700 1 600 node server.js",
            "autcir 800 1 4000 bun test",
            "autcir 850 1 4000 sleep 9999",
        ]
        .join("\n");
        let cwd = |pid: u32| -> Option<String> {
            match pid {
                700 => Some("/base/wt/vecchio".to_string()),
                800 => Some("/base/wt/solo".to_string()),
                850 => Some("/base/wt/vivo".to_string()),
                _ => None,
            }
        };
        let mut wt = Map::new();
        wt.insert("/base/wt/vecchio".into(), json!("vecchio"));
        wt.insert("/base/wt/solo".into(), json!("solo"));
        wt.insert("/base/wt/vivo".into(), json!("vivo"));
        let terminali = json!([
            {"address": "told", "nome": "vecchio", "state": "finished", "proprietario": "vecchio", "cwd": "/base/wt/vecchio"},
            {"address": "tvivo", "nome": "vivo", "state": "live", "proprietario": "vivo", "cwd": "/base/wt/vivo"}
        ]);
        let orf = analizza_orfani(&ps, &cwd, &[], &wt, &terminali, None);
        let pids: Vec<u64> = orf["orfani"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|o| o.get("pid").and_then(Value::as_u64))
            .collect();
        assert_eq!(pids, vec![700, 800]);
        assert!(
            orf["orfani"][0]["motivo"]
                .as_str()
                .unwrap()
                .contains("terminale finished told")
        );
        assert!(
            orf["orfani"][1]["motivo"]
                .as_str()
                .unwrap()
                .contains("senza terminali da 66 min")
        );
    }

    #[test]
    fn gate_trees_skip_erci_and_report_worker_trees() {
        let hex = "c".repeat(40);
        let wt1 = "/home/utente/.cache/wt/w1";
        let wt2 = "/home/utente/.cache/wt/w2";
        let ps = [
            format!("er0s-ci 100 1 20 bash -s -- {hex}"),
            "er0s-ci 101 100 10 cargo test -p web".to_string(),
            "autcir 200 1 10 zsh".to_string(),
            "autcir 201 200 5 cargo test -p er0s-web".to_string(),
            "autcir 202 201 4 rustc --crate-name er0s_web".to_string(),
            "autcir 300 1 10 zsh".to_string(),
            "autcir 301 300 6 vitest run".to_string(),
        ]
        .join("\n");
        let cwd = |pid: u32| -> Option<String> {
            match pid {
                101 | 201 | 202 => Some(wt1.to_string()),
                301 => Some(wt2.to_string()),
                _ => None,
            }
        };
        let w1 = base_operaio(
            json!({"address": "t1", "nome": "w1", "stato": "working", "pid": 200, "worktree": [{"percorso": wt1, "ramo": "lavoro/w1"}]}),
        );
        let w2 = base_operaio(
            json!({"address": "t2", "nome": "w2", "stato": "working", "pid": 300, "worktree": [{"percorso": wt2, "ramo": "lavoro/w2"}]}),
        );
        let alberi = alberi_pesanti_cancello(
            &parse_ps_dettagliato(&ps),
            &[w1, w2],
            "/home/utente/.cache/wt",
            &[],
            &cwd,
        );
        let pids: Vec<u64> = alberi.iter().filter_map(|a| a["pid"].as_u64()).collect();
        assert_eq!(pids, vec![201, 301]);
        let figli: Vec<u64> = alberi
            .iter()
            .flat_map(|a| a["pids"].as_array().cloned().unwrap_or_default())
            .filter_map(|v| v.as_u64())
            .collect();
        assert_eq!(figli, vec![201, 202, 301]);
    }

    #[test]
    fn formal_nuclei_and_weakened_proof() {
        let adesso = ms(2026, 12, 19, 3, 0);
        let w = base_operaio(json!({
            "worktree": [{
                "percorso": "/wt",
                "ramo": "lavoro/nucleo",
                "avanti": 1,
                "spinto": true,
                "pulito": false,
                "nonSalvati": 1,
                "nonSalvatiMinuti": 2,
                "debole": false,
                "segnali": [],
                "nuclei": [{"id": "VF-001", "crate": "nucleo-core"}],
                "modificati": ["crates/nucleo-core/src/lib.rs"],
                "segnaliNucleo": ["Hai cambiato un nucleo (VF-001) senza toccare harness o registro: aggiorna la prova o scrivi BLOCKED:"],
                "nucleiToccati": ["VF-001"]
            }]
        }));
        let (a, _) = run(&[w], adesso, &stato_guardia_vuoto(), "");
        let i = a.iter().find(|x| x["regola"] == json!("i")).expect("i");
        assert_eq!(
            i["testo"],
            json!(
                "Hai cambiato un nucleo (VF-001) senza toccare harness o registro: aggiorna la prova o scrivi BLOCKED:"
            )
        );
        let w = base_operaio(json!({
            "worktree": [{
                "percorso": "/wt",
                "ramo": "lavoro/kani",
                "avanti": 1,
                "spinto": true,
                "pulito": false,
                "nonSalvati": 1,
                "nonSalvatiMinuti": 2,
                "debole": false,
                "segnali": [],
                "provaIndebolita": true,
                "segnaliProva": ["kani::assume aggiunti in formal_proofs.rs: 1 contro 0 tolti"]
            }]
        }));
        let (a, _) = run(&[w], adesso, &stato_guardia_vuoto(), "");
        let j = a.iter().find(|x| x["regola"] == json!("j")).expect("j");
        assert_eq!(j["testo"], json!(MESSAGGI_J));
    }

    fn con_compito(extra: Value) -> Value {
        let mut base = base_operaio(json!({
            "stato": "idle",
            "attivitaMinuti": 4,
            "worktree": [{
                "percorso": "/wt",
                "ramo": "lavoro/x",
                "avanti": 1,
                "spinto": true,
                "pulito": true,
                "nonSalvati": 0,
                "nonSalvatiMinuti": null,
                "debole": false,
                "segnali": [],
                "impronta": "imp-1"
            }],
            "compito": {"id": "t-001", "titolo": "fare cose", "stato": "preso", "proprietario": "w1"},
            "attesa": false,
            "esitoPresente": false
        }));
        if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                b.insert(k.clone(), v.clone());
            }
        }
        base
    }

    #[test]
    fn recall_r1_interval_and_cap() {
        let adesso = ms(2026, 12, 19, 4, 0);
        let w = con_compito(json!({}));
        let vuoto = stato_guardia_vuoto();
        let (primo, s1) = run(std::slice::from_ref(&w), adesso, &vuoto, "");
        let r1: Vec<&Value> = primo
            .iter()
            .filter(|a| a["regola"] == json!("r1"))
            .collect();
        assert_eq!(r1.len(), 1);
        assert_eq!(r1[0]["tipo"], json!("richiamo"));
        assert_eq!(
            r1[0]["testo"],
            json!(messaggi_richiamo_riprendi("t-001 fare cose"))
        );
        assert_eq!(s1["richiami"]["w1"]["count"], json!(1));

        let (cinque, s2) = run(std::slice::from_ref(&w), adesso + 5 * 60_000, &s1, "");
        assert_eq!(
            cinque.iter().filter(|a| a["regola"] == json!("r1")).count(),
            0
        );
        let (dieci, s3) = run(std::slice::from_ref(&w), adesso + 10 * 60_000, &s2, "");
        assert_eq!(
            dieci.iter().filter(|a| a["regola"] == json!("r1")).count(),
            1
        );
        assert_eq!(s3["richiami"]["w1"]["count"], json!(2));
        let (venti, s4) = run(std::slice::from_ref(&w), adesso + 20 * 60_000, &s3, "");
        assert_eq!(
            venti.iter().filter(|a| a["regola"] == json!("r1")).count(),
            1
        );
        assert_eq!(s4["richiami"]["w1"]["count"], json!(3));
        assert!(!s4["bloccati"]["w1"].is_null());
        let avviso = venti
            .iter()
            .find(|a| a["regola"] == json!("r2"))
            .expect("avviso");
        assert_eq!(avviso["tipo"], json!("avviso"));
        assert_eq!(avviso["destinatario"], json!("coordinatore"));
        assert!(avviso["testo"].as_str().unwrap().contains("BLOCCATO"));
        let (dopo, _) = run(&[w], adesso + 30 * 60_000, &s4, "");
        assert_eq!(
            dopo.iter()
                .filter(|a| a["tipo"] == json!("richiamo") || a["tipo"] == json!("avviso"))
                .count(),
            0
        );
    }

    #[test]
    fn recall_r2_progress_resets_and_order_rule() {
        let adesso = ms(2026, 12, 19, 4, 0);
        let vuoto = stato_guardia_vuoto();
        let w = con_compito(json!({}));
        let (_, s1) = run(std::slice::from_ref(&w), adesso, &vuoto, "");
        let cambiato = con_compito(json!({
            "worktree": [{
                "percorso": "/wt",
                "ramo": "lavoro/x",
                "avanti": 2,
                "spinto": true,
                "pulito": true,
                "nonSalvati": 0,
                "nonSalvatiMinuti": null,
                "debole": false,
                "segnali": [],
                "impronta": "imp-2"
            }]
        }));
        let (dopo, s2) = run(&[cambiato], adesso + 11 * 60_000, &s1, "");
        assert_eq!(s2["richiami"]["w1"]["count"], json!(1));
        assert!(!s2["richiami"]["w1"]["impronta"].is_null());
        assert_eq!(
            dopo.iter().filter(|a| a["regola"] == json!("r1")).count(),
            1
        );

        let w = base_operaio(json!({
            "stato": "idle",
            "attivitaMinuti": 4,
            "compito": null,
            "attesa": false,
            "esitoPresente": false,
            "worktree": [{"percorso": "/wt", "ramo": "lavoro/x", "avanti": 0, "nonSalvati": 0, "nonSalvatiMinuti": null, "pulito": true, "debole": false, "segnali": [], "impronta": "imp-o"}]
        }));
        let input = GuardiaInput {
            operai: std::slice::from_ref(&w),
            adesso_ms: adesso,
            adesso_min_giorno: min_giorno(4, 0),
            stato: &vuoto,
            testo_ps: "",
            operai_meta: &json!({"w1": {"ordineFile": "/tmp/ordine-w1.md"}}),
            cancello: None,
            minuti_limite: MINUTI_LIMITE_RICHIAMO,
            richiama: true,
            cwd_di: &|_| None,
            worktree_root: "/home/utente/.cache/wt",
            radici_condivise: &[],
        };
        let (a, _) = valuta_guardia(&input);
        let r = a.iter().find(|x| x["regola"] == json!("r1")).expect("r1");
        assert!(
            r["testo"]
                .as_str()
                .unwrap()
                .contains("l'ordine ordine-w1.md")
        );
        let mut chiuso_w = w.clone();
        chiuso_w["esitoPresente"] = json!(true);
        let input_chiuso = GuardiaInput {
            operai: &[chiuso_w],
            ..input
        };
        let (a, _) = valuta_guardia(&input_chiuso);
        assert_eq!(a.iter().filter(|x| x["regola"] == json!("r1")).count(), 0);
        let mut finito_w = w.clone();
        finito_w["schermo"] = json!("FINITO");
        let input_finito = GuardiaInput {
            operai: &[finito_w],
            ..input
        };
        let (a, _) = valuta_guardia(&input_finito);
        assert_eq!(a.iter().filter(|x| x["regola"] == json!("r1")).count(), 0);
    }

    #[test]
    fn recall_r3_vuoto_r4_libero_r5_gate() {
        let adesso = ms(2026, 12, 19, 4, 0);
        let vuoto = stato_guardia_vuoto();
        let fermo = base_operaio(json!({
            "stato": "working",
            "attivitaMinuti": 5,
            "compito": {"id": "t-001", "titolo": "fare cose", "stato": "preso"},
            "worktree": [{"percorso": "/wt", "ramo": "lavoro/x", "avanti": 0, "nonSalvati": 0, "nonSalvatiMinuti": null, "pulito": true, "debole": false, "segnali": [], "ultimoCommitMinuti": 91, "impronta": "imp-l"}]
        }));
        let (a, _) = run(&[fermo], adesso, &vuoto, "");
        let r3 = a.iter().find(|x| x["regola"] == json!("r3")).expect("r3");
        assert!(
            r3["testo"]
                .as_str()
                .unwrap()
                .contains("stai girando a vuoto?")
        );
        let recente = base_operaio(json!({
            "stato": "working",
            "attivitaMinuti": 5,
            "compito": {"id": "t-001", "titolo": "fare cose", "stato": "preso"},
            "worktree": [{"percorso": "/wt", "ramo": "lavoro/x", "avanti": 0, "nonSalvati": 0, "nonSalvatiMinuti": null, "pulito": true, "debole": false, "segnali": [], "ultimoCommitMinuti": 5, "ultimaScritturaMinuti": 91, "impronta": "imp-r"}]
        }));
        let (a, _) = run(&[recente], adesso, &vuoto, "");
        assert_eq!(a.iter().filter(|x| x["regola"] == json!("r3")).count(), 0);

        let libero = base_operaio(json!({
            "stato": "idle",
            "attivitaMinuti": 16,
            "compito": null,
            "attesa": false,
            "esitoPresente": false,
            "worktree": [{"percorso": "/wt", "ramo": "lavoro/x", "avanti": 0, "nonSalvati": 0, "nonSalvatiMinuti": null, "pulito": true, "debole": false, "segnali": [], "impronta": "imp-free"}]
        }));
        let (a, _) = run(&[libero], adesso, &vuoto, "");
        let r4 = a.iter().find(|x| x["regola"] == json!("r4")).expect("r4");
        assert_eq!(r4["tipo"], json!("chiudi"));
        assert_eq!(r4["address"], json!("t1"));
        assert_eq!(r4["motivo"], json!("libero, da chiudere"));

        let ps_gate = "autcir 500 1 30 systemd-run --user --unit=er0s-gate-abc sleep 600\n";
        let attesa = base_operaio(json!({
            "stato": "idle",
            "attivitaMinuti": 5,
            "attesa": true,
            "compito": {"id": "t-001", "titolo": "fare cose", "stato": "preso"},
            "worktree": [{"percorso": "/wt", "ramo": "lavoro/x", "avanti": 0, "nonSalvati": 0, "nonSalvatiMinuti": null, "pulito": true, "debole": false, "segnali": [], "impronta": "imp-w"}]
        }));
        let input = GuardiaInput {
            operai: std::slice::from_ref(&attesa),
            adesso_ms: adesso,
            adesso_min_giorno: min_giorno(4, 0),
            stato: &vuoto,
            testo_ps: ps_gate,
            operai_meta: &json!({}),
            cancello: Some(false),
            minuti_limite: MINUTI_LIMITE_RICHIAMO,
            richiama: true,
            cwd_di: &|_| None,
            worktree_root: "/home/utente/.cache/wt",
            radici_condivise: &[],
        };
        let (durante, s1) = valuta_guardia(&input);
        assert_eq!(
            durante
                .iter()
                .filter(|a| a["tipo"] == json!("richiamo"))
                .count(),
            0
        );
        assert!(!s1["attese"]["w1"].is_null());
        let dopo = GuardiaInput {
            operai: &[attesa],
            adesso_ms: adesso + 4 * 60_000,
            adesso_min_giorno: min_giorno(4, 4),
            stato: &s1,
            testo_ps: "",
            operai_meta: &json!({}),
            cancello: Some(false),
            minuti_limite: MINUTI_LIMITE_RICHIAMO,
            richiama: true,
            cwd_di: &|_| None,
            worktree_root: "/home/utente/.cache/wt",
            radici_condivise: &[],
        };
        let (a, _) = valuta_guardia(&dopo);
        let r5 = a.iter().find(|x| x["regola"] == json!("r5")).expect("r5");
        assert_eq!(
            r5["testo"],
            json!(messaggi_richiamo_cancello_finito("t-001 fare cose"))
        );
    }

    const ALLERTE_ADESSO: i64 = 1_797_674_400_000; // 2026-12-19T10:00:00Z

    fn messaggio_json(id: i64, da: &str, a: &str, testo: &str, ts: &str) -> String {
        json!({
            "id": id,
            "da": da,
            "a": a,
            "testo": testo,
            "inRispostaA": null,
            "ts": ts,
            "letto": false
        })
        .to_string()
    }

    #[test]
    fn guardia_integra_allerte_notifiche_bacheca_coordinatore_e_ripetizione() {
        let dir = tempfile::tempdir().expect("temp");
        let cartella = dir.path();
        let log_path = cartella.join("guardia.log");
        let allerte_path = cartella.join("allerte.jsonl");
        let notifiche_pc_path = cartella.join("notifiche-pc.jsonl");
        let bacheca_stato_path = cartella.join("bacheca/stato.md");
        let messaggi_path = cartella.join("bacheca/messaggi.jsonl");
        std::fs::create_dir_all(messaggi_path.parent().expect("parent")).expect("mkdir");
        std::fs::write(
            cartella.join("gate-rosso-run.log"),
            "GATE ROSSO test\nriga finale\n",
        )
        .expect("gate log");
        let ts_vecchio = crate::allerte::ms_iso(ALLERTE_ADESSO - 11 * 60_000);
        std::fs::write(
            &messaggi_path,
            format!(
                "{}\n{}\n",
                messaggio_json(1, "w1", "w2", "domanda in attesa?", &ts_vecchio),
                messaggio_json(2, "t3j", "t1r", "mi rispondi su questo?", &ts_vecchio)
            ),
        )
        .expect("messages");
        let inviati: std::cell::RefCell<Vec<(String, String)>> =
            std::cell::RefCell::new(Vec::new());
        let hc_send = |address: &str, testo: &str| -> Result<(), String> {
            inviati
                .borrow_mut()
                .push((address.to_string(), testo.to_string()));
            Ok(())
        };
        let terminali = vec![
            json!({"address": "t1", "nome": "w1", "state": "live"}),
            json!({"address": "t2", "nome": "w2", "state": "live"}),
            json!({"address": "tcoord", "nome": "coordinator", "state": "live"}),
            json!({"address": "t1r", "nome": "t1r", "state": "finished"}),
        ];
        let worker = base_operaio(json!({
            "attivitaMinuti": 12,
            "cwd": cartella.join("wt").to_string_lossy(),
            "compito": {"id": "t-1", "titolo": "fare cose", "stato": "preso"},
            "attesa": false,
            "esitoPresente": false
        }));
        let raccogli = || vec![worker.clone()];
        let voti_fn = |_ctx: &Value| -> Value {
            json!([{"nome": "w1", "address": "t1", "voto": 4, "stato": "votato"}])
        };
        let no_cwd = |_pid: u32| -> Option<String> { None };
        let make_runner = |adesso: i64| GuardiaRunner {
            solo_leggi: false,
            richiama: true,
            adesso_ms: adesso,
            adesso_min_giorno: (adesso / 60_000).rem_euclid(1440),
            stato_path: cartella.join("guardia-stato.json"),
            log_path: log_path.clone(),
            stato_md_path: cartella.join("stato.md"),
            chiusi_log_path: cartella.join("chiusi.log"),
            richiami_path: cartella.join("richiami.jsonl"),
            allerte_path: allerte_path.clone(),
            notifiche_pc_path: notifiche_pc_path.clone(),
            allerte_stato_path: cartella.join("allerte-stato.json"),
            bacheca_stato_path: bacheca_stato_path.clone(),
            messaggi_path: messaggi_path.clone(),
            cartella_gate: cartella.to_path_buf(),
            coordinatore: Some("tcoord".to_string()),
            operai_meta: json!({}),
            testo_ps: String::new(),
            cancello: Some(false),
            worktree_root: "/home/utente/.cache/wt".to_string(),
            radici_condivise: Vec::new(),
            terminali: terminali.clone(),
            raccogli: &raccogli,
            voti_fn: &voti_fn,
            hc_send: &hc_send,
            cwd_di: &no_cwd,
            minuti_limite: MINUTI_LIMITE_RICHIAMO,
            notifica_ogni_minuti: crate::allerte::MINUTI_NOTIFICA_PER_AGENTE,
        };
        esegui_guardia(&make_runner(ALLERTE_ADESSO)).expect("giro 1");
        let allerte: Vec<Value> = std::fs::read_to_string(&allerte_path)
            .expect("allerte")
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("json"))
            .collect();
        assert_eq!(allerte.len(), 2);
        let w1 = allerte
            .iter()
            .find(|a| a["agente"] == json!("w1"))
            .expect("w1");
        let mut chiavi: Vec<String> = w1.as_object().expect("obj").keys().cloned().collect();
        chiavi.sort();
        assert_eq!(chiavi, vec!["agente", "livello", "motivo", "ts", "voto"]);
        assert_eq!(w1["livello"], json!("rosso"));
        assert_eq!(w1["voto"], json!(4.0));
        assert!(
            w1["motivo"]
                .as_str()
                .expect("motivo")
                .contains("fermo da 12 min con compito aperto")
        );
        let gate = allerte
            .iter()
            .find(|a| a["agente"] == json!("gate"))
            .expect("gate");
        assert_eq!(gate["livello"], json!("rosso"));
        assert!(gate["voto"].is_null());
        assert!(
            gate["motivo"]
                .as_str()
                .expect("motivo")
                .contains("GATE ROSSO gate-rosso-run.log")
        );

        let eventi: Vec<Value> = std::fs::read_to_string(&notifiche_pc_path)
            .expect("notifiche")
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("json"))
            .collect();
        assert_eq!(eventi.len(), 2);
        assert_eq!(
            eventi.iter().map(|e| e["id"].clone()).collect::<Vec<_>>(),
            vec![json!(1), json!(2)]
        );
        assert_eq!(
            eventi
                .iter()
                .find(|e| e["agente"] == json!("w1"))
                .expect("w1")["livello"],
            json!("rosso")
        );
        let righe_bacheca: Vec<String> = std::fs::read_to_string(&bacheca_stato_path)
            .expect("bacheca")
            .split('\n')
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        assert!(righe_bacheca[0].starts_with("ALLERTA [rosso] "));
        assert!(
            righe_bacheca
                .iter()
                .take(2)
                .any(|l| l.starts_with("ALLERTA [rosso] w1: "))
        );
        assert!(
            righe_bacheca
                .iter()
                .take(2)
                .any(|l| l.starts_with("ALLERTA [rosso] gate: "))
        );
        let verso_coord = |lista: &[(String, String)]| -> Vec<String> {
            lista
                .iter()
                .filter(|(a, _)| a == "tcoord")
                .map(|(_, t)| t.clone())
                .collect()
        };
        let inviati_1 = inviati.borrow().clone();
        let coord_1 = verso_coord(&inviati_1);
        assert_eq!(coord_1.len(), 2);
        assert!(coord_1.iter().any(|t| t.starts_with("ALLERTA [rosso] w1:")));
        assert!(inviati_1.iter().any(|(a, t)| {
            a == "t2" && t == "[bacheca da w1 #1] (nessuna risposta dopo 10 min) domanda in attesa?"
        }));
        assert!(!inviati_1.iter().any(|(a, _)| a == "t1r"));
        assert!(
            std::fs::read_to_string(&log_path)
                .expect("log")
                .contains("ALLERTA [rosso] w1:")
        );

        let inviati_prima = inviati.borrow().len();
        esegui_guardia(&make_runner(ALLERTE_ADESSO + 60_000)).expect("giro 2");
        let allerte_2 = std::fs::read_to_string(&allerte_path)
            .expect("allerte")
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count();
        assert_eq!(allerte_2, 2);
        let eventi_2 = std::fs::read_to_string(&notifiche_pc_path)
            .expect("notifiche")
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count();
        assert_eq!(eventi_2, 2);
        let inviati_2 = inviati.borrow().clone();
        assert_eq!(verso_coord(&inviati_2).len(), 2);
        assert!(inviati_2.len() >= inviati_prima);
        assert_eq!(
            inviati_2
                .iter()
                .filter(|(_, t)| t.contains("nessuna risposta dopo 10 min"))
                .count(),
            1
        );

        esegui_guardia(&make_runner(ALLERTE_ADESSO + 11 * 60_000)).expect("giro 3");
        let allerte_3: Vec<Value> = std::fs::read_to_string(&allerte_path)
            .expect("allerte")
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("json"))
            .collect();
        assert_eq!(allerte_3.len(), 4);
        assert_eq!(
            allerte_3
                .iter()
                .filter(|a| a["motivo"]
                    .as_str()
                    .expect("motivo")
                    .contains("voto 4.0/10"))
                .count(),
            1
        );
        assert_eq!(
            allerte_3
                .iter()
                .filter(|a| {
                    a["agente"] == json!("w2")
                        && a["livello"] == json!("giallo")
                        && a["motivo"]
                            .as_str()
                            .expect("motivo")
                            .contains("messaggio #1")
                })
                .count(),
            1
        );
        let inviati_3 = inviati.borrow().clone();
        assert_eq!(verso_coord(&inviati_3).len(), 4);
    }

    #[test]
    fn guardia_solo_leggi_non_scrive_allerte_e_non_invia_avvisi() {
        let dir = tempfile::tempdir().expect("temp");
        let cartella = dir.path();
        let log_path = cartella.join("guardia.log");
        let inviati: std::cell::RefCell<Vec<(String, String)>> =
            std::cell::RefCell::new(Vec::new());
        let hc_send = |address: &str, testo: &str| -> Result<(), String> {
            inviati
                .borrow_mut()
                .push((address.to_string(), testo.to_string()));
            Ok(())
        };
        let worker = base_operaio(json!({
            "attivitaMinuti": 12,
            "compito": {"id": "t-1", "titolo": "fare cose", "stato": "preso"}
        }));
        let raccogli = || vec![worker.clone()];
        let voti_fn = |_ctx: &Value| -> Value {
            json!([{"nome": "w1", "address": "t1", "voto": 4, "stato": "votato"}])
        };
        let no_cwd = |_pid: u32| -> Option<String> { None };
        let runner = GuardiaRunner {
            solo_leggi: true,
            richiama: true,
            adesso_ms: ALLERTE_ADESSO,
            adesso_min_giorno: (ALLERTE_ADESSO / 60_000).rem_euclid(1440),
            stato_path: cartella.join("guardia-stato.json"),
            log_path: log_path.clone(),
            stato_md_path: cartella.join("stato.md"),
            chiusi_log_path: cartella.join("chiusi.log"),
            richiami_path: cartella.join("richiami.jsonl"),
            allerte_path: cartella.join("allerte.jsonl"),
            notifiche_pc_path: cartella.join("notifiche-pc.jsonl"),
            allerte_stato_path: cartella.join("allerte-stato.json"),
            bacheca_stato_path: cartella.join("bacheca/stato.md"),
            messaggi_path: cartella.join("bacheca/messaggi.jsonl"),
            cartella_gate: cartella.to_path_buf(),
            coordinatore: Some("tcoord".to_string()),
            operai_meta: json!({}),
            testo_ps: String::new(),
            cancello: Some(false),
            worktree_root: "/home/utente/.cache/wt".to_string(),
            radici_condivise: Vec::new(),
            terminali: vec![json!({"address": "tcoord", "nome": "coordinator", "state": "live"})],
            raccogli: &raccogli,
            voti_fn: &voti_fn,
            hc_send: &hc_send,
            cwd_di: &no_cwd,
            minuti_limite: MINUTI_LIMITE_RICHIAMO,
            notifica_ogni_minuti: crate::allerte::MINUTI_NOTIFICA_PER_AGENTE,
        };
        esegui_guardia(&runner).expect("giro");
        assert!(!cartella.join("allerte.jsonl").exists());
        assert!(!cartella.join("notifiche-pc.jsonl").exists());
        assert!(!cartella.join("allerte-stato.json").exists());
        assert!(!cartella.join("bacheca/stato.md").exists());
        assert!(inviati.borrow().is_empty());
        assert!(
            std::fs::read_to_string(&log_path)
                .expect("log")
                .contains("solo-leggi")
        );
    }

    #[test]
    fn guardia_senza_richiami_salta_i_richiami_automatici() {
        let dir = tempfile::tempdir().expect("temp");
        let cartella = dir.path();
        let inviati: std::cell::RefCell<Vec<(String, String)>> =
            std::cell::RefCell::new(Vec::new());
        let hc_send = |address: &str, testo: &str| -> Result<(), String> {
            inviati
                .borrow_mut()
                .push((address.to_string(), testo.to_string()));
            Ok(())
        };
        let worker = base_operaio(json!({
            "attivitaMinuti": 4,
            "compito": {"id": "t-1", "titolo": "fare cose", "stato": "preso"}
        }));
        let raccogli = || vec![worker.clone()];
        let voti_fn = |_ctx: &Value| -> Value {
            json!([{"nome": "w1", "address": "t1", "voto": 8, "stato": "votato"}])
        };
        let no_cwd = |_pid: u32| -> Option<String> { None };
        let make_runner = |adesso: i64, richiama: bool| GuardiaRunner {
            solo_leggi: false,
            richiama,
            adesso_ms: adesso,
            adesso_min_giorno: (adesso / 60_000).rem_euclid(1440),
            stato_path: cartella.join("guardia-stato.json"),
            log_path: cartella.join("guardia.log"),
            stato_md_path: cartella.join("stato.md"),
            chiusi_log_path: cartella.join("chiusi.log"),
            richiami_path: cartella.join("richiami.jsonl"),
            allerte_path: cartella.join("allerte.jsonl"),
            notifiche_pc_path: cartella.join("notifiche-pc.jsonl"),
            allerte_stato_path: cartella.join("allerte-stato.json"),
            bacheca_stato_path: cartella.join("bacheca/stato.md"),
            messaggi_path: cartella.join("bacheca/messaggi.jsonl"),
            cartella_gate: cartella.to_path_buf(),
            coordinatore: Some("tcoord".to_string()),
            operai_meta: json!({}),
            testo_ps: String::new(),
            cancello: Some(false),
            worktree_root: "/home/utente/.cache/wt".to_string(),
            radici_condivise: Vec::new(),
            terminali: vec![json!({"address": "tcoord", "nome": "coordinator", "state": "live"})],
            raccogli: &raccogli,
            voti_fn: &voti_fn,
            hc_send: &hc_send,
            cwd_di: &no_cwd,
            minuti_limite: MINUTI_LIMITE_RICHIAMO,
            notifica_ogni_minuti: crate::allerte::MINUTI_NOTIFICA_PER_AGENTE,
        };
        esegui_guardia(&make_runner(ALLERTE_ADESSO, false)).expect("giro senza richiami");
        let atteso = messaggi_richiamo_riprendi("t-1 fare cose");
        assert!(
            !inviati
                .borrow()
                .iter()
                .any(|(a, t)| a == "t1" && *t == atteso)
        );
        esegui_guardia(&make_runner(ALLERTE_ADESSO + 60_000, true)).expect("giro con richiami");
        assert!(
            inviati
                .borrow()
                .iter()
                .any(|(a, t)| a == "t1" && *t == atteso)
        );
    }
}
