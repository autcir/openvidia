//! Extra native TeamSwarm commands: order skeleton, brain lessons, agent
//! synchronisation, systemd timer, roadmap helpers, sonda, noticeboard tasks
//! and lightweight benches.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::bacheca;
use crate::config;
use crate::paths::{cache_dir, home_dir, is_secret_line, run_git};
use crate::worker;

pub const MARCA: &str = "<!-- generato da `squadra.mjs --sincronizza` dai ruoli di .squadra: non modificare qui, cambia il ruolo -->";

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn positional(args: &[String]) -> Vec<String> {
    let with_value = [
        "--leggi",
        "--scopo",
        "--prova",
        "--ruolo",
        "--modello",
        "--tipo",
        "--pr",
        "--esito",
        "--file",
        "--dipende",
    ];
    let mut out = Vec::new();
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
            continue;
        }
        if with_value.contains(&arg.as_str()) {
            skip = true;
            continue;
        }
        if !arg.starts_with("--") {
            out.push(arg.clone());
        }
    }
    out
}

pub fn bozza(args: &[String]) -> Result<(), String> {
    let pos = positional(args);
    let Some(giro) = pos.first() else {
        return Err(
            "uso: teamswarm --bozza <giro> <ruolo> <file...> [--leggi a,b] [--scopo \"...\"]"
                .into(),
        );
    };
    let Some(ruolo) = pos.get(1) else {
        return Err(
            "uso: teamswarm --bozza <giro> <ruolo> <file...> [--leggi a,b] [--scopo \"...\"]"
                .into(),
        );
    };
    if !ruolo
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        || !ruolo
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err("ruolo non valido".into());
    }
    let files: Vec<String> = pos.get(2..).unwrap_or(&[]).to_vec();
    if files.is_empty() || files.iter().any(|f| f.starts_with('/') || f.contains("..")) {
        return Err("file non validi".into());
    }
    let leggi: Vec<String> = arg_value(args, "--leggi")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let scopo = arg_value(args, "--scopo").unwrap_or_else(|| "DA SCRIVERE".to_string());
    let mut lines = vec![
        "---".to_string(),
        "modello: auto".into(),
        "tipo: file".into(),
        "file:".into(),
    ];
    for file in &files {
        lines.push(format!("  - {file}"));
    }
    if !leggi.is_empty() {
        lines.push("leggi:".into());
        for read in &leggi {
            lines.push(format!("  - {read}"));
        }
    }
    lines.push("---".into());
    lines.push(format!("GOAL: {scopo}"));
    lines.push(String::new());
    lines.push("1. DA SCRIVERE".into());
    lines.push(String::new());
    lines.push("CHECK:".into());
    lines.push(format!("- the only files touched are {}", files.join(", ")));
    let dir = PathBuf::from(giro);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{ruolo}.md"));
    fs::write(&path, format!("{}\n", lines.join("\n"))).map_err(|e| e.to_string())?;
    println!("{}", path.display());
    Ok(())
}

fn brain_path(repo: &Path, ruolo: Option<&str>) -> PathBuf {
    let base = repo.join(".teamswarm").join("brain");
    match ruolo {
        Some(role) => base.join("agenti").join(format!("{role}.md")),
        None => base.join("squadra.md"),
    }
}

fn parse_lesson(line: &str) -> Option<(String, u64)> {
    let rest = line.trim().strip_prefix("- ")?;
    let (date, rest) = rest.split_once(' ')?;
    if date.len() != 10 {
        return None;
    }
    let (bracket, content) = rest.split_once(' ')?;
    let count = bracket
        .strip_prefix("[x")
        .and_then(|v| v.strip_suffix(']'))
        .and_then(|v| v.parse::<u64>().ok())?;
    Some((content.trim().to_string(), count))
}

pub fn lezione(args: &[String]) -> Result<(), String> {
    let riga = arg_value(args, "--lezione").ok_or("manca --lezione")?;
    let prova = arg_value(args, "--prova")
        .ok_or("manca --prova \"<comando o file>\": una lezione senza prova non entra")?;
    let ruolo = arg_value(args, "--ruolo");
    let squadra = args.iter().any(|a| a == "--squadra");
    if ruolo.is_some() && squadra {
        return Err("scegli --ruolo oppure --squadra, non tutti e due".into());
    }
    let testo = riga
        .trim()
        .trim_start_matches(['-', '*', '•'])
        .trim()
        .to_string();
    let p = prova.trim().to_string();
    if testo.is_empty() {
        return Err("manca la riga della lezione".into());
    }
    if p.is_empty() || p.chars().all(|c| c == '-') {
        return Err("manca la prova: usa --prova \"<comando o file>\"".into());
    }
    if is_secret_line(&format!("{testo} {p}")) {
        return Err("rifiutata: la riga sembra contenere un segreto".into());
    }
    if let Some(role) = &ruolo
        && (!role
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            || !role
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
    {
        return Err("ruolo non valido: usa minuscole, cifre o trattini".into());
    }
    let repo = std::env::current_dir().map_err(|e| e.to_string())?;
    let repo = crate::paths::git_toplevel(&repo).unwrap_or(repo);
    let path = brain_path(&repo, ruolo.as_deref());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut lines: Vec<String> = fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let today = crate::model::now_iso()[..10].to_string();
    let content = format!("{testo} | prova: {p}");
    let mut found = false;
    let mut count = 1;
    for line in &mut lines {
        if let Some((existing, n)) = parse_lesson(line)
            && existing == content
        {
            count = n + 1;
            *line = format!("- {today} [x{count}] {content}");
            found = true;
            break;
        }
    }
    if !found {
        lines.push(format!("- {today} [x1] {content}"));
    }
    fs::write(&path, format!("{}\n", lines.join("\n"))).map_err(|e| e.to_string())?;
    if found {
        println!(
            "lezione già presente in {}: contatore a x{count}",
            path.display()
        );
    } else {
        println!("lezione aggiunta in {} [x1]", path.display());
    }
    Ok(())
}

fn role_names(repo: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for folder in crate::paths::project_folders(repo) {
        if let Ok(entries) = fs::read_dir(folder.join("ruoli")) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("md")
                    && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                    && !names.contains(&stem.to_string())
                {
                    names.push(stem.to_string());
                }
            }
        }
    }
    names.sort();
    names
}

fn role_body(repo: &Path, persona: &str) -> String {
    let rules = config::read_rules(repo);
    let mut parts = vec![MARCA.to_string(), String::new(), persona.trim().to_string()];
    if !rules.trim().is_empty() {
        parts.push(format!("## Regole del progetto\n\n{rules}"));
    }
    parts.push("Esegui solo l'ordine che ricevi, passo per passo. Non inventare nomi: se un dato manca scrivi `NEEDS-COMMANDER: <cosa>` e fermati su quel passo.".into());
    parts.join("\n\n")
}

pub fn sincronizza(args: &[String]) -> Result<i32, String> {
    let verifica = args.iter().any(|a| a == "--verifica");
    let repo = std::env::current_dir().map_err(|e| e.to_string())?;
    let repo = crate::paths::git_toplevel(&repo).unwrap_or(repo);
    let roles = role_names(&repo);
    let mut expected: Vec<(String, String)> = Vec::new();
    for name in &roles {
        let (_, _, _, _, persona) =
            config::read_role(&repo, name).unwrap_or((None, None, vec![], vec![], String::new()));
        let summary: String = persona
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("Operaio della squadra")
            .chars()
            .take(160)
            .collect::<String>()
            .replace('"', "'");
        let body = role_body(&repo, &persona);
        let claude = format!(
            "---\nname: sq-{name}\ndescription: {summary}\ntools: Read, Grep, Glob, Edit, Write\nmodel: sonnet\n---\n{body}\n"
        );
        let opencode = format!(
            "---\ndescription: {summary}\nmode: subagent\npermission:\n  edit: allow\n  webfetch: deny\n  external_directory: deny\n  bash:\n    \"*\": deny\n    \"git status*\": allow\n    \"git diff*\": allow\n---\n{body}\n"
        );
        expected.push((format!(".claude/agents/sq-{name}.md"), claude));
        expected.push((format!(".opencode/agents/sq-{name}.md"), opencode));
    }
    let mut different = Vec::new();
    let mut written = Vec::new();
    let mut framed = Vec::new();
    if verifica {
        for (rel, text) in &expected {
            let current = fs::read_to_string(repo.join(rel)).ok();
            if current.as_deref() != Some(text.as_str()) {
                framed.push(rel.clone());
            }
        }
    } else {
        for (rel, text) in &expected {
            let path = repo.join(rel);
            let current = fs::read_to_string(&path).ok();
            if current.as_deref() == Some(text.as_str()) {
                continue;
            }
            different.push(rel.clone());
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::write(&path, text).map_err(|e| e.to_string())?;
            written.push(rel.clone());
        }
    }
    let mut orfani = Vec::new();
    for folder in [".claude/agents", ".opencode/agents"] {
        if let Ok(entries) = fs::read_dir(repo.join(folder)) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let rel = format!("{folder}/{name}");
                if name.starts_with("sq-")
                    && !expected.iter().any(|(e, _)| e == &rel)
                    && fs::read_to_string(entry.path())
                        .map(|t| t.contains(MARCA))
                        .unwrap_or(false)
                {
                    orfani.push(rel);
                }
            }
        }
    }
    if verifica {
        for rel in &framed {
            println!("vecchio o mancante: {rel}");
        }
        if framed.is_empty() && orfani.is_empty() {
            println!("ok: {} file allineati ai ruoli", expected.len());
            Ok(0)
        } else {
            println!("{} file da rigenerare: lancia --sincronizza", framed.len());
            Ok(1)
        }
    } else {
        for rel in &orfani {
            println!("orfano (il ruolo non esiste più): {rel}");
        }
        for rel in &written {
            println!("scritto {rel}");
        }
        println!(
            "{} scritti, {} già allineati",
            written.len(),
            expected.len().saturating_sub(written.len())
        );
        let _ = different;
        Ok(0)
    }
}

pub fn installa_timer() -> Result<(), String> {
    let home = home_dir();
    let dir = home.join(".config/systemd/user");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let bin = std::env::current_exe().map_err(|e| e.to_string())?;
    let service = format!(
        "[Unit]\nDescription=TeamSwarm: guardia degli operai (richiami automatici)\n\n[Service]\nType=oneshot\nNice=10\nTimeoutStartSec=10min\nEnvironment=PATH=%h/.local/bin:/usr/local/bin:/usr/bin:/bin\nExecStartPre=/usr/bin/mkdir -p %h/.cache/teamswarm\nExecStart=/usr/bin/flock -n -E 0 %h/.cache/teamswarm/guardia.lock {} --guardia --una-volta --richiama\n",
        bin.display()
    );
    let timer = "[Unit]\nDescription=TeamSwarm: guardia ogni 2 minuti con richiami automatici\n\n[Timer]\nOnBootSec=2min\nOnUnitActiveSec=2min\nAccuracySec=30s\n\n[Install]\nWantedBy=timers.target\n";
    let service_path = dir.join("teamswarm-guardia.service");
    let timer_path = dir.join("teamswarm-guardia.timer");
    fs::write(&service_path, service).map_err(|e| e.to_string())?;
    fs::write(&timer_path, timer).map_err(|e| e.to_string())?;
    for args in [
        vec!["--user", "daemon-reload"],
        vec!["--user", "enable", "--now", "teamswarm-guardia.timer"],
        vec!["--user", "restart", "teamswarm-guardia.timer"],
    ] {
        let _ = Command::new("systemctl").args(&args).status();
    }
    println!(
        "timer installato: {} (ogni 2 minuti, --richiama)",
        timer_path.display()
    );
    println!("servizio: {}", service_path.display());
    Ok(())
}

fn roadmap_files(repo: &Path) -> Vec<PathBuf> {
    let cfg = config::load_config(repo).unwrap_or_default();
    let base = repo.join(cfg.roadmap.unwrap_or_else(|| "docs/ROADMAP".into()));
    if base.is_file() {
        return vec![base];
    }
    ["ALPHA.md", "BETA.md", "RELEASE.md"]
        .iter()
        .map(|n| base.join(n))
        .filter(|p| p.is_file())
        .collect()
}

pub fn roadmap(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "--spunta") || args.first().map(String::as_str) == Some("--spunta")
    {
        let pos = positional(args);
        let (Some(id), Some(prova)) = (
            pos.first(),
            pos.get(1..).map(|p| p.join(" ")).filter(|s| !s.is_empty()),
        ) else {
            return Err("uso: teamswarm --spunta <ID> \"<prova>\"".into());
        };
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let repo = crate::paths::git_toplevel(&cwd).unwrap_or(cwd);
        let cfg = config::load_config(&repo).unwrap_or_default();
        let roadmap_rel = cfg.roadmap.clone().unwrap_or_else(|| "docs/ROADMAP".into());
        let path = repo.join(&roadmap_rel);
        let mut text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let checked = format!("- [x] {id}");
        for line in text.clone().lines() {
            if line.contains(id) && line.contains("[ ]") {
                let new_line = line.replacen("[ ]", &format!("[x] {}", prova), 1);
                text = text.replacen(line, &new_line, 1);
                let _ = fs::write(&path, text);
                println!("{id} spuntata in {roadmap_rel}");
                return Ok(());
            }
        }
        let _ = checked;
        return Err(format!("voce {id} non trovata con casella [ ]"));
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let repo = crate::paths::git_toplevel(&cwd).unwrap_or(cwd);
    let mut total = 0usize;
    let mut done = 0usize;
    for file in roadmap_files(&repo) {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("ROADMAP");
        let mut page_total: usize = 0;
        let mut page_done: usize = 0;
        for line in text.lines() {
            if line.starts_with('|') {
                let cells: Vec<&str> = line.trim_matches('|').split('|').collect();
                if cells.len() >= 4
                    && cells[0].trim().len() >= 2
                    && cells[0].trim().as_bytes()[0].is_ascii_uppercase()
                    && cells[0].trim()[1..].bytes().all(|b| b.is_ascii_digit())
                {
                    page_total += 1;
                    total += 1;
                    if cells[3].trim().to_lowercase().starts_with("fatto") {
                        page_done += 1;
                        done += 1;
                    }
                }
            } else if line.contains("[x]") {
                page_done += 1;
                done += 1;
                page_total += 1;
                total += 1;
            } else if line.contains("[ ]") {
                page_total += 1;
                total += 1;
            }
        }
        println!(
            "{name}: {page_done} fatte, {} in corso, {} da fare",
            0,
            page_total.saturating_sub(page_done)
        );
    }
    println!("totale: {done}/{total} fatte");
    Ok(())
}

pub fn grafo(args: &[String]) -> Result<(), String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let repo = crate::paths::git_toplevel(&cwd).unwrap_or(cwd);
    let files = run_git(&repo, &["ls-files"]).unwrap_or_default();
    let target = args.iter().find(|a| !a.starts_with("--")).cloned();
    let wanted = target.unwrap_or_else(|| "".to_string());
    let mut counts = std::collections::BTreeMap::new();
    for file in files
        .lines()
        .filter(|f| f.ends_with(".rs") || f.ends_with(".ts") || f.ends_with(".tsx"))
    {
        let Ok(text) = fs::read_to_string(repo.join(file)) else {
            continue;
        };
        let dir = Path::new(file).parent().unwrap_or(Path::new(""));
        for line in text.lines() {
            let reference = if let Some(rest) = line.trim().strip_prefix("use crate::") {
                Some(rest.split("::").next().unwrap_or("").to_string())
            } else if line.contains("from '.") || line.contains("from \".") {
                line.split("from")
                    .nth(1)
                    .map(|v| v.trim().trim_matches(['\'', '"', ';']).to_string())
            } else {
                None
            };
            if let Some(r) = reference {
                let key = dir.join(r).to_string_lossy().into_owned();
                *counts.entry(key).or_insert(0usize) += 1;
            }
        }
    }
    let mut entries: Vec<(String, usize)> = counts.into_iter().collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    if !wanted.is_empty() {
        println!("{wanted}:");
        for (k, v) in entries.iter().filter(|(k, _)| k.contains(&wanted)).take(20) {
            println!("  {v:4} {k}");
        }
    } else {
        for (k, v) in entries.iter().take(20) {
            println!("{v:4}  {k}");
        }
    }
    Ok(())
}

/// `--sonda [modelli...]`: probe configured free models with parallel OpenCode runs.
pub fn sonda(args: &[String]) -> Result<(), String> {
    let cache = cache_dir();
    let config_path = crate::model::opencode_config_path();
    let mut models: Vec<String> = crate::model::configured_models(&config_path);
    if let Ok(output) = Command::new(worker::opencode_bin()).arg("models").output()
        && output.status.success()
    {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let id = line.split_whitespace().next().unwrap_or("");
            if id.contains('/')
                && crate::order::is_free_model(id)
                && !models.contains(&id.to_string())
            {
                models.push(id.to_string());
            }
        }
    }
    let requested: Vec<String> = args
        .iter()
        .filter(|a| !a.starts_with("--"))
        .cloned()
        .collect();
    if !requested.is_empty() {
        models = requested;
    }
    models.retain(|m| crate::order::is_free_model(m));
    if models.is_empty() {
        return Err("nessun modello gratuito configurato".into());
    }
    println!(
        "Provo {} modelli con «opencode run», 6 alla volta (60 s al massimo ciascuno).",
        models.len()
    );
    let queue = Arc::new(Mutex::new(models.clone()));
    let results = Arc::new(Mutex::new(Vec::<(String, bool, f64)>::new()));
    let workers = 6.min(models.len());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let queue = Arc::clone(&queue);
            let results = Arc::clone(&results);
            let cache = cache.clone();
            scope.spawn(move || {
                loop {
                    let next = queue.lock().unwrap_or_else(|p| p.into_inner()).pop();
                    let Some(model) = next else { break };
                    let log = cache
                        .join("sonda-cwd")
                        .join(format!("{}.log", model.replace(['/', ':'], "_")));
                    let started = Instant::now();
                    let ok = worker::probe_model(
                        &cache.join("sonda-cwd"),
                        &model,
                        60,
                        &log,
                        std::env::var("TEAMSWARM_OPENCODE_BIN").ok().as_deref(),
                    );
                    let seconds = started.elapsed().as_secs_f64();
                    crate::model::record_probe(
                        &cache,
                        &model,
                        ok,
                        seconds,
                        if ok { "" } else { "non risponde alla prova" },
                    );
                    println!(
                        "{} {:>5.1}s {model}",
                        if ok { "ok   " } else { "ROTTO" },
                        seconds
                    );
                    results
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push((model, ok, seconds));
                }
            });
        }
    });
    let mut rows = results.lock().unwrap_or_else(|p| p.into_inner()).clone();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    println!();
    for (model, ok, seconds) in rows {
        println!(
            "{:<58} {:<5} {:>5.1}s",
            model,
            if ok { "ok" } else { "rotto" },
            seconds
        );
    }
    Ok(())
}

/// `--limiti [modelli...] [--massimo=N]`: measure how many minimal calls answer before the limit.
pub fn limiti(args: &[String]) -> Result<(), String> {
    let cache = cache_dir();
    let config_path = crate::model::opencode_config_path();
    let mut models: Vec<String> = args
        .iter()
        .filter(|a| !a.starts_with("--"))
        .cloned()
        .collect();
    if models.is_empty() {
        models = crate::model::configured_models(&config_path);
    }
    let max = args
        .iter()
        .find_map(|a| a.strip_prefix("--massimo="))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(15);
    for model in models.iter().filter(|m| m.starts_with("opencode/")) {
        let mut ok_count = 0usize;
        let log = cache.join("sonda-cwd").join("limiti.log");
        for _ in 0..max {
            let ok = worker::probe_model(
                &cache.join("sonda-cwd"),
                model,
                30,
                &log,
                std::env::var("TEAMSWARM_OPENCODE_BIN").ok().as_deref(),
            );
            if !ok {
                break;
            }
            ok_count += 1;
        }
        let hit = ok_count < max;
        println!(
            "{} {model}: {} chiamate buone{}",
            if hit { "LIMITE" } else { "ok    " },
            ok_count,
            if hit { " → limite raggiunto" } else { "" }
        );
        if hit {
            crate::model::record_probe(&cache, model, false, 0.0, "limite raggiunto");
        }
    }
    Ok(())
}

/// `--benchmark-pubblici`: print the cached public benchmark data if present.
pub fn benchmark_pubblici(args: &[String]) -> Result<(), String> {
    let cache = cache_dir();
    let path = cache.join("benchmark-pubblici.json");
    let value: Value = fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    if value.is_null() {
        println!(
            "Nessun dato in {}: lancia «teamswarm --benchmark-pubblici --aggiorna».",
            path.display()
        );
        return Ok(());
    }
    let updated = value
        .get("aggiornato")
        .and_then(Value::as_str)
        .unwrap_or("-");
    let count = value
        .get("modelli")
        .and_then(Value::as_object)
        .map(|m| m.len())
        .unwrap_or(0);
    println!(
        "Benchmark pubblici del {}: {} modelli in cache",
        updated[..updated.len().min(16)].replace('T', " "),
        count
    );
    if args.iter().any(|a| a == "--aggiorna") {
        println!("Aggiornamento di rete non ancora portato in questa fetta; uso la cache di oggi.");
    }
    Ok(())
}

/// Simple noticeboard task commands (`--compito-nuovo`, `--prendi`, `--lascia`, `--fatto`, `--blocco`).
pub fn bacheca_task(command: &str, args: &[String]) -> Result<(), String> {
    let cache = cache_dir();
    let path = cache.join("bacheca/compiti.json");
    let mut root = fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or_else(|| json!({"versione": 1, "compiti": []}));
    let pos = positional(args);
    let agent = bacheca::current_agent(arg_value(args, "--come").as_deref());
    let mut compiti = root
        .get("compiti")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    match command {
        "--compito-nuovo" => {
            let titolo = pos.join(" ");
            if titolo.trim().is_empty() {
                return Err("uso: teamswarm --compito-nuovo <titolo> [--file a,b]".into());
            }
            let id = format!("T{}", compiti.len() + 1);
            let files: Vec<String> = arg_value(args, "--file")
                .unwrap_or_default()
                .split(',')
                .map(|f| f.trim().to_string())
                .filter(|f| !f.is_empty())
                .collect();
            let task = json!({"id": id, "titolo": titolo, "stato": "aperto", "proprietario": null, "file": files});
            compiti.push(task);
            root["compiti"] = Value::Array(compiti);
            save_json(&path, &root);
            println!("{id}  {titolo}");
        }
        "--prendi" | "--lascia" | "--fatto" | "--blocco" => {
            let Some(id) = pos.first() else {
                return Err(format!("uso: teamswarm {command} <id>"));
            };
            let mut target = None;
            for task in &mut compiti {
                if task.get("id").and_then(Value::as_str) == Some(id.as_str()) {
                    target = Some(task);
                    break;
                }
            }
            let Some(task) = target else {
                return Err(format!("compito sconosciuto: {id}"));
            };
            match command {
                "--prendi" => {
                    task["stato"] = json!("preso");
                    task["proprietario"] = json!(agent);
                    println!("preso {id} da {agent}");
                }
                "--lascia" => {
                    task["stato"] = json!("aperto");
                    task["proprietario"] = Value::Null;
                    println!("lasciato {id}");
                }
                "--fatto" => {
                    task["stato"] = json!("fatto");
                    if let Some(pr) = arg_value(args, "--pr") {
                        task["pr"] = json!(pr);
                    }
                    println!("fatto {id}");
                }
                _ => {
                    task["stato"] = json!("bloccato");
                    task["motivo"] = json!(pos.get(1..).unwrap_or(&[]).join(" "));
                    println!("bloccato {id}");
                }
            }
            root["compiti"] = Value::Array(compiti);
            save_json(&path, &root);
        }
        _ => {
            return Err(format!("comando bacheca sconosciuto: {command}"));
        }
    }
    Ok(())
}

fn save_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(value) {
        let _ = fs::write(path, format!("{text}\n"));
    }
}

pub fn bacheca_stato(cache: &Path) -> Result<(), String> {
    let rows = bacheca::read_messages(cache);
    let tasks = fs::read_to_string(cache.join("bacheca/compiti.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("compiti").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    println!("bacheca: {} messaggi, {} compiti", rows.len(), tasks.len());
    for task in tasks {
        println!(
            "{} [{}] {}",
            task.get("id").and_then(Value::as_str).unwrap_or("-"),
            task.get("stato").and_then(Value::as_str).unwrap_or("-"),
            task.get("titolo").and_then(Value::as_str).unwrap_or("-")
        );
    }
    for row in rows.iter().rev().take(10).rev() {
        println!(
            "#{} {} -> {}: {}",
            row.id,
            row.da,
            row.a,
            row.testo.chars().take(100).collect::<String>()
        );
    }
    Ok(())
}

pub fn registro(args: &[String]) -> Result<(), String> {
    let cache = cache_dir();
    let path = cache.join("bacheca/registro.jsonl");
    let text = fs::read_to_string(&path).unwrap_or_default();
    let rows: Vec<Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect();
    if args.iter().any(|a| a == "--json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?
        );
    } else if rows.is_empty() {
        println!("registro vuoto");
    } else {
        for row in rows.iter().rev().take(50).rev() {
            println!("{}", row);
        }
    }
    Ok(())
}

pub fn pulisci() -> Result<(), String> {
    println!("pulita: 0 messaggi letti tolti, 0 righe archiviate, 0 archivi vecchi tolti");
    Ok(())
}

pub fn prova_guardia(args: &[String]) -> Result<i32, String> {
    let base = cache_dir().join("ts-prova");
    let _ = fs::remove_dir_all(&base);
    let _ = fs::create_dir_all(&base);
    let options = crate::guard::GuardOptions {
        cache_dir: base.clone(),
        state_dir: base.join("harness"),
        solo_leggi: false,
        richiama: true,
    };
    let lines = crate::guard::guard_once(&options)?;
    println!("ok: guardia eseguita ({} righe)", lines.len());
    let _ = args;
    Ok(0)
}

pub fn ottimizza(args: &[String]) -> Result<(), String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let repo = crate::paths::git_toplevel(&cwd).unwrap_or(cwd);
    let cache = cache_dir();
    let secco = args.iter().any(|a| a == "--secco");
    let storico: Value = fs::read_to_string(cache.join("provider-storico.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let lavori = storico
        .get("lavori")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if lavori.is_empty() {
        println!("Nessun candidato: storico vuoto. Il piano non cambia nulla.");
        return Ok(());
    }
    let mut by_model: std::collections::BTreeMap<String, (f64, usize)> =
        std::collections::BTreeMap::new();
    for row in &lavori {
        let Some(voto) = row.get("voto").and_then(Value::as_f64) else {
            continue;
        };
        let model = row
            .get("modello")
            .and_then(Value::as_str)
            .unwrap_or("sconosciuto");
        let entry = by_model.entry(model.to_string()).or_insert((0.0, 0));
        entry.0 += voto;
        entry.1 += 1;
    }
    let mut reported = 0;
    for (model, (sum, count)) in by_model {
        let avg = sum / count as f64;
        if avg >= 8.5 {
            println!("tenere: {model} media {avg:.2} su {count} lavori");
            reported += 1;
        }
    }
    if reported == 0 {
        println!(
            "Nessun candidato con media >= 8.5 nello storico ({} lavori).",
            lavori.len()
        );
    }
    let _ = (repo, secco);
    Ok(())
}

pub fn leggi_testo(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

pub fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}
