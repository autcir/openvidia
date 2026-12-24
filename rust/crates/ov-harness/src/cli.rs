//! Native `teamswarm` command line, drop-in for the Node entry point for the
//! first delivery slice: rounds, status, vote, guard, messages, check and
//! single-worker start.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::json;

use crate::bacheca;
use crate::extras;
use crate::guard::{self, GuardOptions};
use crate::model;
use crate::order;
use crate::paths::{cache_dir, git_toplevel};
use crate::state::{self, ProjectSnapshot, Worker, WorkerStatus, now_s, project_id_for};
use crate::status;
use crate::swarm::{self, RunOptions};
use crate::vote;

pub fn default_paths() -> (PathBuf, PathBuf) {
    let cache = cache_dir();
    (cache, state::default_state_dir())
}

fn option_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == name)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

fn option_u64(args: &[String], name: &str, default: u64) -> u64 {
    option_value(args, name)
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(default)
}

fn resolve_model_text(cache: &Path, config: &Path, text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.contains('/') {
        return trimmed.to_string();
    }
    let lower = trimmed.to_lowercase();
    if lower.contains("deepseek") && lower.contains("v4.1") && lower.contains("flash") {
        return "opencode/deepseek-v4.1-flash-free".to_string();
    }
    if lower == "auto" {
        let fake = order::Order {
            role: "avvia".into(),
            model: "auto".into(),
            kind: "file".into(),
            files: vec!["work".into()],
            ..Default::default()
        };
        if let Some(choice) = model::select_model(&fake, cache, config) {
            return choice.model;
        }
    }
    let configured = model::configured_models(config);
    if configured.iter().any(|m| m == trimmed) {
        return trimmed.to_string();
    }
    configured
        .first()
        .cloned()
        .unwrap_or_else(|| "opencode/deepseek-v4.1-flash-free".to_string())
}

fn read_order_text(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn parse_avvia_order(name: &str, text: &str, model: &str) -> order::Order {
    let base = text
        .split_once("\n---")
        .map(|(_, rest)| rest.trim_start_matches("---").trim().to_string())
        .unwrap_or_else(|| text.trim().to_string());
    if text.starts_with("---") {
        let virt = format!("{name}.md");
        if let Ok(mut order) = order::parse_order(&virt, text) {
            order.role = name.to_string();
            order.model = model.to_string();
            order.body = base;
            return order;
        }
    }
    order::Order {
        role: name.to_string(),
        model: model.to_string(),
        kind: "file".into(),
        body: base,
        goal: text.lines().next().unwrap_or_default().trim().to_string(),
        source_path: String::new(),
        ..Default::default()
    }
}

fn avvia_worker(args: &[String]) -> Result<(), String> {
    let name = args
        .iter()
        .find(|arg| !arg.starts_with("--"))
        .cloned()
        .ok_or_else(|| {
            "usage: teamswarm --start <name> --cwd <dir> --order <file> [--model <text>]"
                .to_string()
        })?;
    let cwd = option_value(args, "--cwd").ok_or_else(|| "--cwd is missing".to_string())?;
    let order_file =
        option_value(args, "--ordine").ok_or_else(|| "--order is missing".to_string())?;
    let cwd_text = cwd.clone();
    let cwd = PathBuf::from(cwd)
        .canonicalize()
        .map_err(|error| format!("cwd {cwd_text}: {error}"))?;
    let order_path = PathBuf::from(&order_file);
    let text = read_order_text(&order_path)?;
    let (cache, state_dir) = default_paths();
    let config = model::opencode_config_path();
    let requested =
        option_value(args, "--modello").unwrap_or_else(|| "deepseek v4.1 flash free".to_string());
    let model_id = resolve_model_text(&cache, &config, &requested);
    let mandate = parse_avvia_order(&name, &text, &model_id);
    let session = format!("ses_avvia_{name}_{}", now_s());
    let log_path = cache.join("avvia").join(format!("{name}.log"));
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|error| error.to_string())?;
    let stderr_file = log_file.try_clone().map_err(|error| error.to_string())?;
    let message = format!(
        "Leggi la skill operaio-free-10 UNA volta; poi cerca per titolo, non rileggere\nMai indovinare un nome: copialo dal codice o dall'errore\nOra: {} — nessuna scadenza nell'ordine\n\n{}",
        Command::new("date")
            .arg("+%H:%M")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default(),
        text.trim_end()
    );
    let program = crate::worker::opencode_bin();
    let mut command = Command::new(&program);
    command
        .current_dir(&cwd)
        .arg("run")
        .arg("--standalone")
        .arg("--auto")
        .arg("--format")
        .arg("json")
        .arg("--session")
        .arg(&session)
        .arg("--model")
        .arg(&model_id)
        .arg(&message)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(stderr_file));
    let child = command
        .spawn()
        .map_err(|error| format!("cannot start {program}: {error}"))?;
    let pid = child.id();
    let deadline = mandate
        .body
        .lines()
        .find_map(|line| line.trim().strip_prefix("FINE ENTRO ").map(str::to_string));
    let mut operai = fs::read_to_string(cache.join("operai.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .unwrap_or_else(|| json!({}));
    if let Some(map) = operai.as_object_mut() {
        map.insert(
            name.clone(),
            json!({
                "nome": name,
                "address": format!("{pid}"),
                "cwd": cwd.to_string_lossy(),
                "scadenza": deadline,
                "modello": model_id,
                "atteso": null,
                "oraAvvio": now_s(),
                "pid": pid,
                "session": session,
                "log": log_path.to_string_lossy(),
                "ordineFile": order_file,
            }),
        );
    }
    if let Some(parent) = cache.join("operai.json").parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(
        cache.join("operai.json"),
        serde_json::to_string_pretty(&operai).unwrap_or_else(|_| "{}".to_string()),
    );
    // Register the worker in the native harness state for Rune and status/voto.
    let repo = git_toplevel(&cwd).unwrap_or_else(|_| cwd.clone());
    let mut harness = state::load_state(&state_dir).unwrap_or_default();
    let project_id = project_id_for(&repo);
    if !harness.projects.iter().any(|p| p.id == project_id) {
        let root = repo.canonicalize().unwrap_or_else(|_| repo.clone());
        let (config, rounds) = swarm::scan_project(&root).unwrap_or_default();
        harness.projects.push(ProjectSnapshot {
            id: project_id.clone(),
            name: root
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("project")
                .to_string(),
            root: root.to_string_lossy().into_owned(),
            config,
            rounds,
            updated_at: now_s(),
        });
    }
    harness.active_project = Some(project_id.clone());
    harness.workers.push(Worker {
        id: format!("avvia-{name}"),
        project: project_id,
        round: "avvia".into(),
        role: name.clone(),
        model: model_id.clone(),
        status: WorkerStatus::Running,
        files: mandate.files.clone(),
        goal: mandate.goal.clone(),
        steps: mandate.steps.len(),
        checks: mandate.checks.len(),
        log_path: Some(log_path.to_string_lossy().into_owned()),
        pid: Some(pid),
        started_at: Some(now_s()),
        finished_at: None,
        exit_code: None,
        report: Some("avviato con --avvia".into()),
    });
    let _ = state::save_state(&state_dir, &harness);
    println!("{pid} {name}");
    Ok(())
}

fn status_output(json_mode: bool) -> Result<(), String> {
    let (cache, state_dir) = default_paths();
    let value = status::status_json(&cache, &state_dir);
    if json_mode {
        println!(
            "{}",
            serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
        );
    } else {
        println!("{}", status::format_status(&value));
    }
    Ok(())
}

fn vote_command(args: &[String]) -> Result<i32, String> {
    let (cache, state_dir) = default_paths();
    if args.iter().any(|a| a != "--notte" && a != "--json") {
        let positional: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
        if positional.len() >= 3 {
            let giro = positional[0];
            let lavoro = positional[1];
            let verdetto = positional[2];
            if !["ok", "ritoccato", "rifatto"].contains(&verdetto.as_str()) {
                return Err(format!(
                    "verdict «{verdetto}» is not valid: use ok, ritoccato (touched up) or rifatto (redone)"
                ));
            }
            let path = cache.join("provider-storico.json");
            let mut root = fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .unwrap_or_else(|| json!({"versione": 1, "lavori": []}));
            let mut found = false;
            if let Some(lavori) = root
                .get_mut("lavori")
                .and_then(serde_json::Value::as_array_mut)
            {
                for voce in lavori.iter_mut().rev() {
                    if voce.get("giro").and_then(serde_json::Value::as_str) == Some(giro.as_str())
                        && voce.get("lavoro").and_then(serde_json::Value::as_str)
                            == Some(lavoro.as_str())
                    {
                        voce["verdetto"] = json!(verdetto);
                        found = true;
                        break;
                    }
                }
            }
            if !found {
                return Err(format!("no job named «{lavoro}» in round «{giro}»"));
            }
            fs::write(
                &path,
                serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            println!("verdict «{verdetto}» recorded for {giro}/{lavoro}");
            return Ok(0);
        }
    }
    let value = status::status_json(&cache, &state_dir);
    let operai = value
        .get("operai")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let results = vote::votes_json(&operai, &cache);
    if args.iter().any(|a| a == "--notte") {
        vote::record_history(&results, &cache)?;
    }
    if args.iter().any(|a| a == "--json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&results).map_err(|error| error.to_string())?
        );
    } else {
        println!("{}", vote::format_vote(&results));
    }
    Ok(0)
}

fn guard_command(args: &[String]) -> Result<i32, String> {
    let (cache, state_dir) = default_paths();
    let options = GuardOptions {
        cache_dir: cache,
        state_dir,
        solo_leggi: args.iter().any(|a| a == "--solo-leggi"),
        richiama: !args.iter().any(|a| a == "--senza-richiami"),
    };
    let una_volta = args.iter().any(|a| a == "--una-volta");
    let mut first = true;
    loop {
        if first {
            guard::deadline_reminders(&options.cache_dir, &options);
            first = false;
        }
        let lines = guard::guard_once(&options)?;
        for line in lines {
            println!("{line}");
        }
        if una_volta {
            return Ok(0);
        }
        std::thread::sleep(Duration::from_secs(120));
    }
}

fn check_command(args: &[String]) -> Result<i32, String> {
    let Some(giro) = args.iter().find(|arg| !arg.starts_with("--")) else {
        return Err("usage: teamswarm --check <rounds>/<round>".to_string());
    };
    let ok = swarm::format_controlla(Path::new(giro))?;
    Ok(if ok { 0 } else { 1 })
}

fn round_command(args: &[String]) -> Result<i32, String> {
    let giro = args
        .iter()
        .find(|arg| !arg.starts_with("--"))
        .ok_or_else(|| "usage: teamswarm <rounds>/<round>, or teamswarm --help".to_string())?;
    let mut options = RunOptions::default_cli();
    options.parallel = option_u64(args, "--parallelo", 3).clamp(1, 10) as usize;
    options.minutes = option_u64(args, "--minuti", 30);
    options.rifai = args.iter().any(|a| a == "--rifai");
    options.prova = args.iter().any(|a| a == "--prova");
    swarm::run_round(Path::new(giro), &options)
}

fn choose_command(args: &[String]) -> Result<i32, String> {
    let (cache, _) = default_paths();
    let config = model::opencode_config_path();
    let kind = args
        .iter()
        .skip(1)
        .find(|arg| !arg.starts_with("--"))
        .cloned()
        .unwrap_or_else(|| "file".to_string());
    let files: Vec<String> = args
        .iter()
        .skip(1)
        .filter(|arg| !arg.starts_with("--"))
        .skip(1)
        .cloned()
        .collect();
    let fake = order::Order {
        role: "scegli".into(),
        model: "auto".into(),
        kind,
        files: if files.is_empty() {
            vec!["lavoro".into()]
        } else {
            files
        },
        ..Default::default()
    };
    match model::select_model(&fake, &cache, &config) {
        Some(choice) => {
            eprintln!("{}", choice.reason);
            println!("{}", choice.model);
            Ok(0)
        }
        None => {
            eprintln!("auto: no free model is available");
            Ok(1)
        }
    }
}

/// English names of the options. The Italian ones came first and still work.
const ENGLISH: [(&str, &str); 28] = [
    ("--parallel", "--parallelo"),
    ("--minutes", "--minuti"),
    ("--dry-run", "--prova"),
    ("--redo", "--rifai"),
    ("--status", "--stato"),
    ("--status-json", "--stato-json"),
    ("--vote", "--voto"),
    ("--night", "--notte"),
    ("--guard", "--guardia"),
    ("--once", "--una-volta"),
    ("--read-only", "--solo-leggi"),
    ("--no-reminders", "--senza-richiami"),
    ("--check", "--controlla"),
    ("--start", "--avvia"),
    ("--order", "--ordine"),
    ("--model", "--modello"),
    ("--write-to", "--scrivi-a"),
    ("--reply-to", "--rispondi-a"),
    ("--as", "--come"),
    ("--inbox", "--posta"),
    ("--board", "--bacheca"),
    ("--close", "--chiudi"),
    ("--all-finished", "--tutti-finiti"),
    ("--choose", "--scegli"),
    ("--providers", "--provider"),
    ("--draft", "--bozza"),
    ("--probe", "--sonda"),
    ("--limits", "--limiti"),
];

fn known_names(args: &[String]) -> Vec<String> {
    args.iter()
        .map(|arg| {
            ENGLISH
                .iter()
                .find(|(english, _)| english == arg)
                .map_or_else(|| arg.clone(), |(_, name)| (*name).to_string())
        })
        .collect()
}

pub fn run(args: &[String]) -> Result<i32, String> {
    let args = &known_names(args)[..];
    let Some(first) = args.first() else {
        return Err("usage: teamswarm <rounds>/<round>, or teamswarm --help".to_string());
    };
    match first.as_str() {
        "--help" | "-h" => {
            println!("{}", help());
            Ok(0)
        }
        "--version" | "-V" => {
            println!("teamswarm {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        "--stato" => {
            status_output(args.iter().any(|a| a == "--json"))?;
            Ok(0)
        }
        "--stato-json" => {
            let (cache, state_dir) = default_paths();
            let value = status::status_json(&cache, &state_dir);
            println!(
                "{}",
                serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
            );
            Ok(0)
        }
        "--voto" => vote_command(&args[1..]),
        "--guardia" => guard_command(&args[1..]),
        "--controlla" => check_command(&args[1..]),
        "--scrivi-a" => {
            let (cache, _) = default_paths();
            bacheca::cli_scrivi_a(&cache, &args[1..])?;
            Ok(0)
        }
        "--posta" => {
            let (cache, _) = default_paths();
            bacheca::cli_posta(&cache, &args[1..])?;
            Ok(0)
        }
        "--bacheca" => {
            let (cache, _) = default_paths();
            extras::bacheca_stato(&cache)?;
            Ok(0)
        }
        "--compito-nuovo" | "--prendi" | "--lascia" | "--fatto" | "--blocco" => {
            extras::bacheca_task(first, &args[1..])?;
            Ok(0)
        }
        "--registro" => {
            extras::registro(&args[1..])?;
            Ok(0)
        }
        "--pulisci" => {
            extras::pulisci()?;
            Ok(0)
        }
        "--bozza" => {
            extras::bozza(&args[1..])?;
            Ok(0)
        }
        "--lezione" => {
            extras::lezione(args)?;
            Ok(0)
        }
        "--sincronizza" | "--verifica" => extras::sincronizza(&args[1..]),
        "--installa-timer" => {
            extras::installa_timer()?;
            Ok(0)
        }
        "--roadmap" | "--spunta" | "--full" => {
            extras::roadmap(args)?;
            Ok(0)
        }
        "--grafo" => {
            extras::grafo(&args[1..])?;
            Ok(0)
        }
        "--sonda" => {
            extras::sonda(&args[1..])?;
            Ok(0)
        }
        "--limiti" => {
            extras::limiti(&args[1..])?;
            Ok(0)
        }
        "--benchmark-pubblici" => {
            extras::benchmark_pubblici(&args[1..])?;
            Ok(0)
        }
        "--ottimizza" => {
            extras::ottimizza(&args[1..])?;
            Ok(0)
        }
        "--prova-guardia" => extras::prova_guardia(&args[1..]),
        "--installa-timer-check" => Ok(0),
        "--avvia" => {
            avvia_worker(&args[1..])?;
            Ok(0)
        }
        "--chiudi" => {
            let (cache, state_dir) = default_paths();
            let name = args.iter().skip(1).find(|a| !a.starts_with("--")).cloned();
            let tutti = args.iter().any(|a| a == "--tutti-finiti");
            println!(
                "{}",
                guard::chiudi_finiti(&cache, &state_dir, name.as_deref(), tutti)?
            );
            Ok(0)
        }
        "--scegli" => choose_command(args),
        "--provider" => {
            let (cache, _) = default_paths();
            let sonda = std::fs::read_to_string(cache.join("sonda.json"))
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .unwrap_or(serde_json::Value::Null);
            if let Some(models) = sonda.get("modelli").and_then(serde_json::Value::as_object) {
                println!("MODEL                                                      PROBE");
                let mut rows: Vec<(&String, &serde_json::Value)> = models.iter().collect();
                rows.sort_by_key(|(name, _)| name.as_str());
                for (name, value) in rows {
                    let ok = value
                        .get("ok")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    let quando = value
                        .get("quando")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    println!("{name:<58} {:<5} {quando}", if ok { "ok" } else { "down" });
                }
            } else {
                println!("no data in {}", cache.join("sonda.json").display());
            }
            Ok(0)
        }
        // The round runner is the default for any positional path.
        value if value.starts_with("--") => Err(format!("unknown option: {value}")),
        _ => round_command(args),
    }
}

pub fn help() -> &'static str {
    "teamswarm: native Rust TeamSwarm harness for OpenVidia

USAGE:
    teamswarm <rounds>/<round> [--parallel N] [--minutes N] [--dry-run] [--redo]
    teamswarm --check <rounds>/<round>
    teamswarm --status [--json] | --status-json
    teamswarm --vote [--night] [--json]
    teamswarm --guard --once [--read-only] [--no-reminders]
    teamswarm --start <name> --cwd <dir> --order <file> [--model <text>]
    teamswarm --write-to <agent|tutti> \"text\" [--reply-to <id>] [--as <name>]
    teamswarm --inbox [<agent>] | --board | --close [<name>|--all-finished]
    teamswarm --choose [type] [file...] | --providers | --probe [model...]

The Italian names of the options (--parallelo, --controlla, ...) still work.
"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_lists_first_slice_commands() {
        let text = help();
        assert!(text.contains("--guard"));
        assert!(text.contains("--vote"));
        assert!(text.contains("--start"));
    }

    #[test]
    fn every_english_option_in_the_help_is_known() {
        let (usage, _) = help().split_once("The Italian names").unwrap();
        for word in usage.split(|c: char| c.is_whitespace() || "[]|".contains(c)) {
            if word.starts_with("--") && !["--json", "--cwd"].contains(&word) {
                assert!(ENGLISH.iter().any(|(name, _)| *name == word), "{word}");
            }
        }
        let args = ["rounds/one", "--parallel", "2", "--minuti", "5"].map(String::from);
        assert_eq!(
            known_names(&args),
            ["rounds/one", "--parallelo", "2", "--minuti", "5"]
        );
    }

    #[test]
    fn avvia_order_keeps_body_without_front_matter() {
        let parsed = parse_avvia_order(
            "w1",
            "---\nmodello: auto\ntipo: file\nfile:\n  - a.txt\n---\nGOAL: x\n\n1. y\n\nCHECK:\n- z\n",
            "opencode/x",
        );
        assert_eq!(parsed.role, "w1");
        assert_eq!(parsed.model, "opencode/x");
        assert!(parsed.body.contains("GOAL: x"));
        assert!(!parsed.body.contains("modello: auto"));
    }
}
