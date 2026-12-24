//! Native TeamSwarm round runner.
//!
//! This is the Rust port of the TeamSwarm `teamswarm.mjs` round engine:
//! validate orders, copy the repository per worker, choose a free model,
//! write the worker profile and order, run OpenCode, run the project gate and
//! send errors back for up to two corrections, apply only the assigned files,
//! write `RAPPORTO.md`, logs, patches and resume state.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::config::{self, SwarmConfig};
use crate::model::{self, ModelChoice};
use crate::order::{
    self, Order, OrderError, build_order, expand_gate_command, profile, prompt_with_time,
    validate_worker_order,
};
use crate::paths::{self, assigned, cache_dir, git_toplevel, run_git};
use crate::round::discover_rounds;
use crate::state::{
    self, ProjectSnapshot, Worker, WorkerStatus, now_s, project_id_for, save_state,
};
use crate::worker::{self, TurnResult};

const MAX_CORREZIONI: usize = 2;
const CARICO_MASSIMO: f64 = 12.0;

#[derive(Clone, Debug)]
pub struct RunOptions {
    pub cache_dir: PathBuf,
    pub state_dir: PathBuf,
    pub opencode_config: PathBuf,
    pub opencode_bin: Option<String>,
    pub skip_probe: bool,
    pub skip_gate: bool,
    pub parallel: usize,
    pub minutes: u64,
    pub rifai: bool,
    pub prova: bool,
}

impl RunOptions {
    pub fn default_cli() -> Self {
        let cache = cache_dir();
        Self {
            state_dir: state::default_state_dir(),
            cache_dir: cache,
            opencode_config: model::opencode_config_path(),
            opencode_bin: std::env::var("TEAMSWARM_OPENCODE_BIN")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            skip_probe: std::env::var("TEAMSWARM_SENZA_SONDA").ok().as_deref() == Some("1"),
            skip_gate: std::env::var("SQUADRA_SENZA_CANCELLO").ok().as_deref() == Some("1"),
            parallel: 3,
            minutes: 30,
            rifai: false,
            prova: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub role: String,
    pub model: String,
    pub duration_min: u64,
    pub buoni: Vec<String>,
    pub fuori: Vec<String>,
    pub cancellati: Vec<String>,
    pub applied: bool,
    pub motivo: String,
    pub learned: Vec<String>,
    pub tail: String,
    pub voce: Option<String>,
}

struct CopyChanges {
    buoni: Vec<String>,
    fuori: Vec<String>,
    cancellati: Vec<String>,
    patch_path: PathBuf,
}

struct GateResult {
    ok: bool,
    passo: String,
    testo: String,
}

static GATE_LOCK: Mutex<()> = Mutex::new(());
static STATE_LOCK: Mutex<()> = Mutex::new(());

fn sha_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn error_reason(error: &str, output: &str, fallback: &str) -> String {
    let reason = if !error.trim().is_empty() {
        error.trim()
    } else if !output.trim().is_empty() {
        output.trim()
    } else {
        fallback
    };
    reason.chars().take(300).collect()
}

/// Read mandatory orders of a round folder and merge `base:` roles.
pub fn load_mandates(giro: &Path, repo: &Path) -> Result<Vec<Order>, String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(giro)
        .map_err(|error| format!("{}: {error}", giro.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().and_then(|e| e.to_str()) == Some("md")
                && path.file_name().and_then(|n| n.to_str()) != Some("RAPPORTO.md")
                && !path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.starts_with('.'))
        })
        .collect();
    entries.sort();
    if entries.is_empty() {
        return Err("no order in this folder".to_string());
    }
    let mut mandates = Vec::new();
    for path in entries {
        let text =
            fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let path_text = path.to_string_lossy().into_owned();
        let mut order = order::parse_order(&path_text, &text)?;
        if let Some(base) = order.base.clone() {
            let Some((model_base, kind_base, reads_base, files_base, persona)) =
                config::read_role(repo, &base)
            else {
                return Err(format!(
                    "{}: the base role «{base}» does not exist (looked in ~/.teamswarm/ruoli and .teamswarm/ruoli, and in the old .squadra)",
                    order.role
                ));
            };
            if (order.kind.is_empty() || order.kind == "file")
                && let Some(kind) = kind_base
                && !kind.trim().is_empty()
            {
                order.kind = kind;
            }
            if order.model == "auto"
                && let Some(model_base) = model_base
                && model_base != "auto"
            {
                order.model = model_base;
            }
            for read in reads_base {
                order::push_unique_file(&mut order.reads, read);
            }
            if order.files.is_empty() {
                order.files = files_base;
            }
            order.persona = Some(persona);
        }
        mandates.push(order);
    }
    Ok(mandates)
}

fn repo_files(repo: &Path) -> Vec<String> {
    run_git(repo, &["ls-files"])
        .map(|text| {
            text.lines()
                .filter(|line| !line.trim().is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Two mandates may not assign the same real file.
pub fn overlaps(mandates: &[Order], files: &[String]) -> Vec<String> {
    let mut candidates: Vec<String> = files.to_vec();
    for mandate in mandates {
        for file in mandate.files.iter().filter(|f| !f.contains('*')) {
            if !candidates.contains(file) {
                candidates.push(file.clone());
            }
        }
    }
    let mut doubled = Vec::new();
    for path in candidates {
        let owners: Vec<&str> = mandates
            .iter()
            .filter(|mandate| assigned(&path, &mandate.files))
            .map(|mandate| mandate.role.as_str())
            .collect();
        if owners.len() > 1 {
            doubled.push(format!("{path}: {}", owners.join(", ")));
        }
    }
    doubled
}

fn roadmap_items(repo: &Path, config: &SwarmConfig) -> Vec<String> {
    let base = repo.join(
        config
            .roadmap
            .clone()
            .unwrap_or_else(|| "docs/ROADMAP".into()),
    );
    let mut items = Vec::new();
    let mut files = Vec::new();
    if base.is_file() {
        files.push(base);
    } else if base.is_dir() {
        for name in ["ALPHA.md", "BETA.md", "RELEASE.md"] {
            let path = base.join(name);
            if path.is_file() {
                files.push(path);
            }
        }
    }
    for file in files {
        if let Ok(text) = fs::read_to_string(&file) {
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("| ") {
                    let cells: Vec<&str> = trimmed.trim_matches('|').split('|').collect();
                    if let Some(id) = cells.first() {
                        let id = id.trim();
                        if id.len() >= 2
                            && id.as_bytes()[0].is_ascii_uppercase()
                            && id[1..].bytes().all(|b| b.is_ascii_digit())
                        {
                            items.push(id.to_string());
                        }
                    }
                }
            }
        }
    }
    items
}

fn validate_mandates(mandates: &[Order], repo: &Path, config: &SwarmConfig) -> Result<(), String> {
    if std::env::var("SQUADRA_ORDINE_LIBERO").ok().as_deref() == Some("1") {
        return Ok(());
    }
    let mut difetti = Vec::new();
    for mandate in mandates {
        for defect in validate_worker_order(&mandate.body) {
            difetti.push(format!("{}: {defect}", mandate.role));
        }
    }
    if !difetti.is_empty() {
        return Err(format!(
            "this order is not ready for a worker (rewrite it, or set SQUADRA_ORDINE_LIBERO=1):\n  {}",
            difetti.join("\n  ")
        ));
    }
    let roadmap = roadmap_items(repo, config);
    for mandate in mandates {
        if let Some(voce) = &mandate.voce
            && !roadmap.contains(voce)
            && repo
                .join(
                    config
                        .roadmap
                        .clone()
                        .unwrap_or_else(|| "docs/ROADMAP".into()),
                )
                .exists()
        {
            return Err(format!(
                "{}: item {} is not in the roadmap ({})",
                mandate.role,
                voce,
                config.roadmap.clone().unwrap_or_default()
            ));
        }
    }
    Ok(())
}

fn dirty_files(repo: &Path) -> Vec<String> {
    let Ok(text) = run_git(repo, &["status", "--porcelain"]) else {
        return Vec::new();
    };
    text.lines()
        .map(|line| line.trim_end().to_string())
        .filter(|line| !line.is_empty())
        .filter(|line| {
            let path = line.get(3..).unwrap_or("");
            // The report of an earlier round is ours, in whatever folder the rounds are.
            !path.ends_with("/RAPPORTO.md")
        })
        .collect()
}

/// Check mandates, overlaps, roadmap and dirty tree; print the validation
/// report used by `--controlla` and `--prova`.
pub fn validate_round(giro: &Path, repo: &Path) -> Result<Vec<Order>, String> {
    let config = config::load_config(repo)?;
    let mandates = load_mandates(giro, repo)?;
    validate_mandates(&mandates, repo, &config)?;
    let doppi = overlaps(&mandates, &repo_files(repo));
    if !doppi.is_empty() {
        return Err(format!(
            "files given to more than one worker:\n{}",
            doppi.join("\n")
        ));
    }
    Ok(mandates)
}

fn prepare_copy(repo: &Path, copy: &Path) -> Result<(), String> {
    fs::create_dir_all(copy).map_err(|error| error.to_string())?;
    let archive = copy.with_extension("tar");
    if archive.exists() {
        let _ = fs::remove_file(&archive);
    }
    run_git(
        repo,
        &[
            "archive",
            "--output",
            archive.to_string_lossy().as_ref(),
            "HEAD",
        ],
    )?;
    let status = Command::new("tar")
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(copy)
        .status()
        .map_err(|error| format!("tar: {error}"))?;
    let _ = fs::remove_file(&archive);
    if !status.success() {
        return Err(format!("tar could not extract {}", copy.display()));
    }
    run_git(copy, &["init", "--quiet"])?;
    run_git(copy, &["add", "--all", "--force"])?;
    run_git(
        copy,
        &[
            "-c",
            "user.name=squadra",
            "-c",
            "user.email=squadra@localhost",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--message",
            "base",
        ],
    )?;
    Ok(())
}

fn collect_changes(mandate: &Order, copy: &Path, patch_path: &Path) -> Result<CopyChanges, String> {
    let raw = run_git(
        copy,
        &[
            "status",
            "--porcelain",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ],
    )?;
    let mut touched = Vec::new();
    for entry in raw.split('\0').filter(|item| !item.is_empty()) {
        if entry.len() < 4 {
            continue;
        }
        let status = &entry[..2];
        let path = &entry[3..];
        if path.starts_with(".opencode/") {
            continue;
        }
        touched.push((status.to_string(), path.to_string()));
    }
    let cancellati: Vec<String> = touched
        .iter()
        .filter(|(status, _)| status.contains('D'))
        .map(|(_, path)| path.clone())
        .collect();
    let buoni: Vec<String> = touched
        .iter()
        .filter(|(status, path)| !status.contains('D') && assigned(path, &mandate.files))
        .map(|(_, path)| path.clone())
        .collect();
    let fuori: Vec<String> = touched
        .iter()
        .map(|(_, path)| path.clone())
        .filter(|path| !buoni.contains(path))
        .collect();
    if !buoni.is_empty() {
        let mut add_args = vec!["add".to_string(), "--".to_string()];
        add_args.extend(buoni.iter().cloned());
        let refs: Vec<&str> = add_args.iter().map(String::as_str).collect();
        run_git(copy, &refs)?;
        let mut diff_args = vec![
            "diff".to_string(),
            "--no-ext-diff".to_string(),
            "--no-textconv".to_string(),
            "--cached".to_string(),
            "--binary".to_string(),
            "--".to_string(),
        ];
        diff_args.extend(buoni.iter().cloned());
        let refs: Vec<&str> = diff_args.iter().map(String::as_str).collect();
        let output = Command::new("git")
            .arg("-C")
            .arg(copy)
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(&refs)
            .output()
            .map_err(|error| format!("git diff: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "git diff: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        if let Some(parent) = patch_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(patch_path, &output.stdout).map_err(|error| error.to_string())?;
    }
    Ok(CopyChanges {
        buoni,
        fuori,
        cancellati,
        patch_path: patch_path.to_path_buf(),
    })
}

fn missing_files(copy: &Path, files: &[String]) -> Vec<String> {
    files
        .iter()
        .filter(|f| !f.contains('*') && !f.ends_with('/'))
        .filter(|f| !copy.join(f).exists())
        .cloned()
        .collect()
}

fn error_tail(output: &str, lines: usize) -> String {
    let all: Vec<&str> = output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n")
}

fn run_gate_step(copy: &Path, command: &[String], seconds: u64) -> (i32, String) {
    let Some(program) = command.first() else {
        return (0, String::new());
    };
    let timeout = seconds.max(1);
    let output = Command::new("timeout")
        .arg("--kill-after=5")
        .arg(timeout.to_string())
        .arg("nice")
        .arg(program)
        .args(&command[1..])
        .current_dir(copy)
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(output) => {
            let code = output
                .status
                .code()
                .unwrap_or(if output.status.success() { 0 } else { 1 });
            let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&output.stderr));
            (code, text)
        }
        Err(error) => (1, format!("impossibile avviare {}: {error}", program)),
    }
}

fn run_gate(
    mandate: &Order,
    copy: &Path,
    repo: &Path,
    config: &SwarmConfig,
    buoni: &[String],
) -> GateResult {
    let mancanti = missing_files(copy, &mandate.files);
    if !mancanti.is_empty() {
        let testo = format!(
            "{} {} missing: the work is incomplete. Write it now, in full, following the order.",
            if mancanti.len() == 1 { "File" } else { "Files" },
            mancanti.join(", ")
        );
        return GateResult {
            ok: false,
            passo: "completezza".to_string(),
            testo,
        };
    }
    let passi_progetto = &config.cancello;
    let mut steps: Vec<(String, Vec<String>, u64)> = Vec::new();
    let copy_text = copy.to_string_lossy().into_owned();
    let repo_text = repo.to_string_lossy().into_owned();
    if !passi_progetto.is_empty() {
        for step in passi_progetto {
            let matched: Vec<String> = buoni
                .iter()
                .filter(|path| order::quando_matches(&step.quando, path))
                .cloned()
                .collect();
            if matched.is_empty() {
                continue;
            }
            steps.push((
                step.nome.clone(),
                expand_gate_command(&step.comando, &matched, &copy_text, &repo_text),
                step.secondi.unwrap_or(300),
            ));
        }
    } else {
        let ts = buoni
            .iter()
            .any(|p| p.ends_with(".ts") || p.ends_with(".tsx"));
        let rs = buoni.iter().any(|p| p.ends_with(".rs"));
        let tests: Vec<String> = buoni
            .iter()
            .filter(|p| {
                p.ends_with(".test.ts") || p.ends_with(".test.tsx") || p.ends_with(".test.mjs")
            })
            .cloned()
            .collect();
        if ts {
            steps.push((
                "tsc".to_string(),
                vec!["./node_modules/.bin/tsc".into(), "--noEmit".into()],
                240,
            ));
        }
        if rs {
            steps.push((
                "rustfmt".to_string(),
                vec!["cargo".into(), "fmt".into(), "--check".into()],
                120,
            ));
            steps.push((
                "clippy".to_string(),
                vec![
                    "cargo".into(),
                    "clippy".into(),
                    "-D".into(),
                    "warnings".into(),
                ],
                240,
            ));
            steps.push((
                "cargo-test".to_string(),
                vec!["cargo".into(), "test".into()],
                300,
            ));
        }
        if !tests.is_empty() {
            let mut command = vec!["./node_modules/.bin/vitest".to_string(), "run".to_string()];
            command.extend(tests);
            command.push("--maxWorkers=1".to_string());
            command.push("--pool=threads".to_string());
            steps.push(("test".to_string(), command, 120));
        }
    }
    if steps.is_empty() {
        return GateResult {
            ok: true,
            passo: String::new(),
            testo: String::new(),
        };
    }
    let modules = copy.join("node_modules");
    let mut created_link = false;
    if !modules.exists()
        && repo.join("node_modules").exists()
        && std::os::unix::fs::symlink(repo.join("node_modules"), &modules).is_ok()
    {
        created_link = true;
    }
    let mut result = GateResult {
        ok: true,
        passo: String::new(),
        testo: String::new(),
    };
    for (name, command, seconds) in steps {
        let (code, output) = run_gate_step(copy, &command, seconds);
        if code != 0 {
            let timed_out = code == 124 || code == 137;
            let testo = if timed_out {
                format!(
                    "{name}: no answer in {seconds} seconds. Look for an endless loop or a simulation that runs too long."
                )
            } else {
                error_tail(&output, 40)
            };
            result = GateResult {
                ok: false,
                passo: name,
                testo,
            };
            break;
        }
    }
    if created_link {
        let _ = fs::remove_file(&modules);
    }
    result
}

fn build_error_order(
    copy: &Path,
    mandate: &Order,
    regole: &str,
    name: &str,
    attempt: usize,
    testo: &str,
) -> String {
    build_order(
        copy,
        mandate,
        regole,
        Some(OrderError {
            passo: name,
            tentativo: attempt,
            testo,
        }),
    )
}

fn write_worker_files(
    copy: &Path,
    mandate: &Order,
    descrizione: &str,
    regole: &str,
    order_text: &str,
) -> Result<(), String> {
    let opencode = copy.join(".opencode");
    fs::create_dir_all(opencode.join("agents")).map_err(|error| error.to_string())?;
    fs::write(
        opencode
            .join("agents")
            .join(format!("squadra-{}.md", mandate.role)),
        profile(mandate, descrizione, &mandate.skills),
    )
    .map_err(|error| error.to_string())?;
    fs::write(opencode.join("mandato.md"), order_text).map_err(|error| error.to_string())?;
    fs::write(
        opencode.join("opencode.json"),
        serde_json::json!({"default_agent": format!("squadra-{}", mandate.role)}).to_string(),
    )
    .map_err(|error| error.to_string())?;
    let _ = regole;
    Ok(())
}

fn state_path(options: &RunOptions) -> PathBuf {
    options.state_dir.clone()
}

fn register_ui_project(options: &RunOptions, repo: &Path) {
    let _guard = STATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let Ok(mut state) = state::load_state(&state_path(options)) else {
        return;
    };
    let Ok(config) = config::load_config(repo) else {
        return;
    };
    let rounds = discover_rounds(repo, &config.giri);
    let id = project_id_for(repo);
    let root = repo.canonicalize().unwrap_or_else(|_| repo.to_path_buf());
    let snapshot = ProjectSnapshot {
        id: id.clone(),
        name: root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project")
            .to_string(),
        root: root.to_string_lossy().into_owned(),
        config,
        rounds,
        updated_at: now_s(),
    };
    if let Some(existing) = state.projects.iter_mut().find(|project| project.id == id) {
        *existing = snapshot;
    } else {
        state.projects.push(snapshot);
    }
    state.active_project = Some(id);
    let _ = save_state(&state_path(options), &state);
}

fn upsert_ui_worker(options: &RunOptions, worker: Worker) {
    let _guard = STATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let Ok(mut state) = state::load_state(&state_path(options)) else {
        return;
    };
    if let Some(existing) = state.workers.iter_mut().find(|item| item.id == worker.id) {
        *existing = worker.clone();
    } else {
        state.workers.push(worker.clone());
    }
    state.event(
        "worker",
        Some(&worker.project),
        format!(
            "{} {} ({}) model {}",
            worker.status.label(),
            worker.id,
            worker.role,
            worker.model
        ),
    );
    let _ = save_state(&state_path(options), &state);
}

struct WorkerPlan {
    mandate: Order,
    project_id: String,
    round_id: String,
    id: String,
    log_path: PathBuf,
    started_at: u64,
    pid: Option<u32>,
}

fn ui_worker(
    plan: &WorkerPlan,
    status: WorkerStatus,
    model: &str,
    exit_code: Option<i32>,
    report: Option<String>,
    finished: Option<u64>,
) -> Worker {
    Worker {
        id: plan.id.clone(),
        project: plan.project_id.clone(),
        round: plan.round_id.clone(),
        role: plan.mandate.role.clone(),
        model: model.to_string(),
        status,
        files: plan.mandate.files.clone(),
        goal: plan.mandate.goal.clone(),
        steps: plan.mandate.steps.len(),
        checks: plan.mandate.checks.len(),
        log_path: Some(plan.log_path.to_string_lossy().into_owned()),
        pid: plan.pid,
        started_at: Some(plan.started_at),
        finished_at: finished,
        exit_code,
        report,
    }
}

fn choose_and_probe_model(
    options: &RunOptions,
    mandate: &Order,
    copy: &Path,
) -> Option<ModelChoice> {
    let mut order = mandate.clone();
    for _ in 0..4 {
        let choice = model::select_model(&order, &options.cache_dir, &options.opencode_config)?;
        if options.skip_probe || model::sonda_fresh_ok(&options.cache_dir, &choice.model) {
            return Some(choice);
        }
        let log = options.cache_dir.join("sonda-cwd").join("sonda.log");
        let _ = fs::create_dir_all(log.parent().unwrap_or(Path::new(".")));
        let started = Instant::now();
        let ok = worker::probe_model(
            copy,
            &choice.model,
            180,
            &log,
            options.opencode_bin.as_deref(),
        );
        if ok {
            model::mark_probe_ok(
                &options.cache_dir,
                &choice.model,
                started.elapsed().as_secs_f64(),
            );
            return Some(choice);
        }
        model::mark_broken(&options.cache_dir, &choice.model, "non risponde alla prova");
        if order.model != "auto" {
            order.model = "auto".to_string();
        }
    }
    model::select_model(&order, &options.cache_dir, &options.opencode_config)
}

#[allow(clippy::too_many_arguments)]
fn process_order(
    options: &RunOptions,
    repo: &Path,
    config: &SwarmConfig,
    regole: &str,
    progetto_id: &str,
    giro_name: &str,
    lavoro: &Path,
    raw: &Order,
    started_at: u64,
) -> Outcome {
    let log_path = lavoro.join(format!("{}.log", raw.role));
    let copy = lavoro.join(&raw.role);
    let plan = WorkerPlan {
        mandate: raw.clone(),
        project_id: progetto_id.to_string(),
        round_id: giro_name.to_string(),
        id: format!("{giro_name}-{}", raw.role),
        log_path: log_path.clone(),
        started_at,
        pid: None,
    };
    let mut mandate = raw.clone();
    let choice = match choose_and_probe_model(options, &mandate, repo) {
        Some(choice) => choice,
        None => {
            let text = "no free model answered. Start OpenVidia, run `openvidia-rs setup` to connect OpenCode to it, then try again".to_string();
            upsert_ui_worker(
                options,
                ui_worker(
                    &plan,
                    WorkerStatus::Failed,
                    &mandate.model,
                    None,
                    Some(text.clone()),
                    Some(now_s()),
                ),
            );
            return Outcome {
                role: mandate.role.clone(),
                model: mandate.model.clone(),
                duration_min: 0,
                buoni: Vec::new(),
                fuori: Vec::new(),
                cancellati: Vec::new(),
                applied: false,
                motivo: text.clone(),
                learned: Vec::new(),
                tail: text,
                voce: mandate.voce.clone(),
            };
        }
    };
    println!("{}: {}", mandate.role, choice.reason);
    mandate.model = choice.model.clone();
    println!("start {}", mandate.role);
    upsert_ui_worker(
        options,
        ui_worker(
            &plan,
            WorkerStatus::Queued,
            &mandate.model,
            None,
            None,
            None,
        ),
    );
    if let Err(error) = prepare_copy(repo, &copy) {
        let reason = format!("copia di lavoro: {error}");
        upsert_ui_worker(
            options,
            ui_worker(
                &plan,
                WorkerStatus::Failed,
                &mandate.model,
                None,
                Some(reason.clone()),
                Some(now_s()),
            ),
        );
        return Outcome {
            role: mandate.role.clone(),
            model: mandate.model.clone(),
            duration_min: 0,
            buoni: Vec::new(),
            fuori: Vec::new(),
            cancellati: Vec::new(),
            applied: false,
            motivo: reason.clone(),
            learned: Vec::new(),
            tail: reason,
            voce: mandate.voce.clone(),
        };
    }
    let order_text = build_order(&copy, &mandate, regole, None);
    if let Err(error) =
        write_worker_files(&copy, &mandate, &config.descrizione, regole, &order_text)
    {
        let reason = format!("worker profile: {error}");
        upsert_ui_worker(
            options,
            ui_worker(
                &plan,
                WorkerStatus::Failed,
                &mandate.model,
                None,
                Some(reason.clone()),
                Some(now_s()),
            ),
        );
        return Outcome {
            role: mandate.role.clone(),
            model: mandate.model.clone(),
            duration_min: 0,
            buoni: Vec::new(),
            fuori: Vec::new(),
            cancellati: Vec::new(),
            applied: false,
            motivo: reason.clone(),
            learned: Vec::new(),
            tail: reason,
            voce: mandate.voce.clone(),
        };
    }
    let session = format!("ses_giro_{giro_name}_{}_{}", mandate.role, started_at);
    upsert_ui_worker(
        options,
        ui_worker(
            &plan,
            WorkerStatus::Running,
            &mandate.model,
            None,
            Some(choice.reason.clone()),
            None,
        ),
    );
    let deadline_secs = options.minutes.max(1) * 60;
    let prompt = prompt_with_time(options.minutes);
    let mut turn: TurnResult = worker::run_turn_with(
        &copy,
        &mandate.role,
        &mandate.model,
        &prompt,
        &session,
        deadline_secs,
        &log_path,
        options.opencode_bin.as_deref(),
    );
    let patch_path = lavoro.join(format!("{}.patch", mandate.role));
    let mut changes = match collect_changes(&mandate, &copy, &patch_path) {
        Ok(changes) => changes,
        Err(error) => CopyChanges {
            buoni: Vec::new(),
            fuori: Vec::new(),
            cancellati: Vec::new(),
            patch_path: patch_path.clone(),
        }
        .with_error(&error),
    };
    let mut verifica: Option<GateResult> = None;
    let mut correzioni = 0usize;
    loop {
        if changes.buoni.is_empty() || options.skip_gate {
            break;
        }
        upsert_ui_worker(
            options,
            ui_worker(
                &plan,
                WorkerStatus::Gate,
                &mandate.model,
                None,
                Some(format!("gate on {}", changes.buoni.join(", "))),
                None,
            ),
        );
        let gate = {
            let _guard = GATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            run_gate(&mandate, &copy, repo, config, &changes.buoni)
        };
        if gate.ok {
            verifica = Some(gate);
            break;
        }
        println!(
            "gate {}: {} red{}",
            mandate.role,
            gate.passo,
            if correzioni < MAX_CORREZIONI {
                ", sending the errors back to the worker"
            } else {
                ""
            }
        );
        if correzioni >= MAX_CORREZIONI {
            verifica = Some(gate);
            break;
        }
        correzioni += 1;
        let request = build_error_order(
            &copy,
            &mandate,
            regole,
            &gate.passo,
            correzioni,
            &gate.testo,
        );
        if let Err(error) =
            write_worker_files(&copy, &mandate, &config.descrizione, regole, &request)
        {
            verifica = Some(gate);
            let _ = error;
            break;
        }
        upsert_ui_worker(
            options,
            ui_worker(
                &plan,
                WorkerStatus::Running,
                &mandate.model,
                None,
                Some(format!("correction {correzioni} after gate {}", gate.passo)),
                None,
            ),
        );
        turn = worker::run_turn_with(
            &copy,
            &mandate.role,
            &mandate.model,
            &prompt,
            &session,
            deadline_secs,
            &log_path,
            options.opencode_bin.as_deref(),
        );
        changes = match collect_changes(&mandate, &copy, &patch_path) {
            Ok(changes) => changes,
            Err(_) => CopyChanges {
                buoni: Vec::new(),
                fuori: Vec::new(),
                cancellati: Vec::new(),
                patch_path: patch_path.clone(),
            },
        };
    }
    let mut applied = false;
    let mut motivo = String::new();
    let gate_ok = verifica.as_ref().map(|gate| gate.ok).unwrap_or(true);
    let can_apply = !changes.buoni.is_empty() && gate_ok && (verifica.is_some() || turn.ok);
    if can_apply && changes.patch_path.exists() {
        let patch_text = patch_path.to_string_lossy().into_owned();
        match run_git(repo, &["apply", &patch_text]) {
            Ok(_) => applied = true,
            Err(error) => motivo = error,
        }
    }
    if !applied {
        if let Some(gate) = &verifica
            && !gate.ok
        {
            motivo = format!(
                "gate: {} still red after {} corrections",
                gate.passo, correzioni
            );
        } else if changes.buoni.is_empty() {
            motivo = if turn.ok {
                "no file of the order was changed".to_string()
            } else {
                turn.reason.clone()
            };
        } else if !turn.ok {
            motivo = turn.reason.clone();
        } else if motivo.is_empty() {
            motivo = "work not applied".to_string();
        }
    }
    let duration_min = now_s().saturating_sub(started_at) / 60;
    let readable = worker::readable_text(&turn.log);
    let learned = extract_learned(&readable);
    let tail = paths::tail_lines(&readable, 40);
    if !applied && turn.exit_code.is_some() && turn.seconds < 60 && changes.buoni.is_empty() {
        model::mark_broken(
            &options.cache_dir,
            &mandate.model,
            &error_reason(&turn.reason, &tail, "left at once without working"),
        );
    }
    model::register_provider_outcome(
        &options.cache_dir,
        &mandate.model,
        !applied,
        &error_reason(&motivo, "", if applied { "ok" } else { "not applied" }),
    );
    println!(
        "done {}: {}, {} min",
        mandate.role,
        if applied { "applied" } else { "NOT applied" },
        duration_min
    );
    let report = if applied {
        "applied".to_string()
    } else {
        format!("not applied: {motivo}")
    };
    upsert_ui_worker(
        options,
        ui_worker(
            &plan,
            if applied {
                WorkerStatus::Done
            } else {
                WorkerStatus::Failed
            },
            &mandate.model,
            turn.exit_code,
            Some(report),
            Some(now_s()),
        ),
    );
    let outcome_dir = options.cache_dir.join("esiti");
    let _ = fs::create_dir_all(&outcome_dir);
    let outcome_json = serde_json::json!({
        "id": plan.id,
        "giro": giro_name,
        "role": mandate.role,
        "model": mandate.model,
        "applied": applied,
        "gate_ok": gate_ok,
        "correzioni": correzioni,
        "buoni": changes.buoni,
        "fuori": changes.fuori,
        "cancellati": changes.cancellati,
        "motivo": motivo,
        "learned": learned,
        "duration_min": duration_min,
        "copy": copy.to_string_lossy(),
        "log": log_path.to_string_lossy(),
        "completed_at": now_iso_for_outcome(),
    });
    if let Ok(text) = serde_json::to_string_pretty(&outcome_json) {
        let _ = fs::write(outcome_dir.join(format!("{}.json", plan.id)), text);
    }
    if applied {
        let _ = fs::remove_dir_all(&copy);
        // Keep the worker log but remove the per-round copy after it entered the repo.
        if copy.exists() {
            let _ = fs::remove_dir_all(&copy);
        }
        let _ = &copy;
    }
    Outcome {
        role: mandate.role.clone(),
        model: mandate.model.clone(),
        duration_min,
        buoni: changes.buoni,
        fuori: changes.fuori,
        cancellati: changes.cancellati,
        applied,
        motivo,
        learned,
        tail,
        voce: mandate.voce.clone(),
    }
}

trait WithError {
    fn with_error(self, error: &str) -> Self;
}

impl WithError for CopyChanges {
    fn with_error(self, _error: &str) -> Self {
        self
    }
}

fn now_iso_for_outcome() -> String {
    model::now_iso()
}

fn extract_learned(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_learned = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("LEARNED:") {
            in_learned = true;
            continue;
        }
        if in_learned {
            if let Some(value) = trimmed.strip_prefix("- ") {
                let value = value.trim();
                if !value.eq_ignore_ascii_case("none") && !value.is_empty() {
                    out.push(value.to_string());
                }
            } else if !trimmed.is_empty()
                && !trimmed.starts_with("```")
                && out.is_empty()
                && !trimmed.starts_with("STEP")
            {
                in_learned = false;
            }
        }
    }
    out
}

fn resume_path(cache: &Path, repo: &Path, giro_name: &str) -> PathBuf {
    let key = sha_hex(format!("{}\n{giro_name}", repo.display()).as_bytes());
    cache.join("ripresa").join(format!("{}.json", &key[..16]))
}

fn read_resume(path: &Path) -> HashMap<String, String> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_resume(path: &Path, map: &HashMap<String, String>) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(map) {
        let _ = fs::write(path, format!("{text}\n"));
    }
}

fn write_report(giro: &Path, lavoro: &Path, outcomes: &[Outcome]) {
    let mut lines = vec![
        "# Round report".to_string(),
        String::new(),
        format!(
            "Working folder: `{}`. Still to check by a person: diff, tests, build.",
            lavoro.display()
        ),
    ];
    for outcome in outcomes {
        lines.push(String::new());
        lines.push(format!("## {}", outcome.role));
        lines.push(String::new());
        lines.push(format!(
            "- Model: {}. Time: {} min.",
            outcome.model, outcome.duration_min
        ));
        lines.push(format!(
            "- Roadmap item: {}.",
            outcome.voce.clone().unwrap_or_else(|| "none".to_string())
        ));
        lines.push(format!(
            "- Files taken: {}{}.",
            if outcome.buoni.is_empty() {
                "none".to_string()
            } else {
                outcome.buoni.join(", ")
            },
            if outcome.applied {
                " (applied)"
            } else {
                " (NOT applied)"
            }
        ));
        lines.push(format!(
            "- Dropped, outside the order: {}.",
            if outcome.fuori.is_empty() {
                "none".to_string()
            } else {
                outcome.fuori.join(", ")
            }
        ));
        lines.push(format!(
            "- Deletions refused: {}.",
            if outcome.cancellati.is_empty() {
                "none".to_string()
            } else {
                outcome.cancellati.join(", ")
            }
        ));
        if !outcome.motivo.is_empty() {
            lines.push(format!("- Stopped: {}", outcome.motivo));
        }
        if outcome.learned.is_empty() {
            lines.push("- LEARNED: none".to_string());
        } else {
            lines.push("- LEARNED:".to_string());
            for item in &outcome.learned {
                lines.push(format!("  - {item}"));
            }
        }
        lines.push(String::new());
        lines.push("```text".to_string());
        lines.push(outcome.tail.replace("```", "'''"));
        lines.push("```".to_string());
    }
    let report = format!("{}\n", lines.join("\n"));
    let _ = fs::write(giro.join("RAPPORTO.md"), report);
}

/// Run one TeamSwarm round end-to-end. Returns the process exit code
/// (0 when every order was applied, 1 otherwise).
pub fn run_round(giro: &Path, options: &RunOptions) -> Result<i32, String> {
    let giro = giro
        .canonicalize()
        .map_err(|error| format!("{}: {error}", giro.display()))?;
    let repo = git_toplevel(&giro)?;
    let config = config::load_config(&repo)?;
    let mut mandates = load_mandates(&giro, &repo)?;
    validate_mandates(&mandates, &repo, &config)?;
    let doppi = overlaps(&mandates, &repo_files(&repo));
    if !doppi.is_empty() {
        return Err(format!(
            "files given to more than one worker:\n{}",
            doppi.join("\n")
        ));
    }
    let roadmap = roadmap_items(&repo, &config);
    for mandate in &mandates {
        let voce = mandate
            .voce
            .as_ref()
            .map(|v| format!("[{v}]"))
            .unwrap_or_else(|| "[no roadmap item]".to_string());
        println!(
            "{}: {}: {} {}",
            mandate.role,
            mandate.model,
            mandate.files.join(", "),
            voce
        );
        if let Some(v) = &mandate.voce
            && !roadmap.contains(v)
            && repo
                .join(
                    config
                        .roadmap
                        .clone()
                        .unwrap_or_else(|| "docs/ROADMAP".into()),
                )
                .exists()
        {
            return Err(format!(
                "{}: item {} is not in the roadmap ({})",
                mandate.role,
                v,
                config.roadmap.clone().unwrap_or_default()
            ));
        }
    }
    if options.prova {
        return Ok(0);
    }
    let sporchi = dirty_files(&repo);
    if !sporchi.is_empty() {
        return Err(format!(
            "there are changes not committed yet: commit first ({})",
            sporchi
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let lock_path = options.cache_dir.join("giro.pid");
    if let Some(parent) = lock_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(existing) = fs::read_to_string(&lock_path)
        && let Ok(pid) = existing.trim().parse::<u32>()
        && pid != std::process::id()
        && Path::new(&format!("/proc/{pid}")).exists()
    {
        return Err(format!(
            "a round is already running (PID {pid}): wait for it, or stop it with kill {pid}"
        ));
    }
    let _ = fs::write(&lock_path, std::process::id().to_string());
    struct LockGuard(PathBuf);
    impl Drop for LockGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let _lock_guard = LockGuard(lock_path);

    let giro_name = giro
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("giro")
        .to_string();
    let lavoro = options.cache_dir.join(format!("{giro_name}-{}", now_s()));
    fs::create_dir_all(&lavoro).map_err(|error| error.to_string())?;
    let ripresa = resume_path(&options.cache_dir, &repo, &giro_name);
    let fatti = if options.rifai {
        HashMap::new()
    } else {
        read_resume(&ripresa)
    };
    let mut queue: VecDeque<Order> = VecDeque::new();
    for mut mandate in mandates.drain(..) {
        let path = giro.join(format!("{}.md", mandate.role));
        let impronta = fs::read_to_string(&path)
            .map(|text| sha_hex(text.as_bytes()))
            .unwrap_or_default();
        if fatti.get(&mandate.role) == Some(&impronta) {
            println!(
                "{}: already applied in an earlier run, skipped (--redo does it again)",
                mandate.role
            );
            continue;
        }
        mandate.model = mandate.model.clone();
        queue.push_back(mandate);
    }
    if queue.is_empty() {
        println!("everything is already applied: nothing to do");
        return Ok(0);
    }
    let regole = config::read_rules(&repo);
    let progetto_id = project_id_for(&repo);
    register_ui_project(options, &repo);
    let parallels = options.parallel.clamp(1, 10).min(queue.len());
    let queue = Arc::new(Mutex::new(queue));
    let outcomes: Arc<Mutex<Vec<Outcome>>> = Arc::new(Mutex::new(Vec::new()));
    let started_at = now_s();
    std::thread::scope(|scope| {
        for _ in 0..parallels {
            let queue = Arc::clone(&queue);
            let outcomes = Arc::clone(&outcomes);
            let repo = &repo;
            let giro = &giro;
            let lavoro = &lavoro;
            let config = &config;
            let regole = &regole;
            let progetto_id = &progetto_id;
            let giro_name = &giro_name;
            let ripresa = ripresa.clone();
            let options = options.clone();
            scope.spawn(move || {
                loop {
                    if load_average() > CARICO_MASSIMO {
                        std::thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                    let next = queue.lock().unwrap_or_else(|p| p.into_inner()).pop_front();
                    let Some(mandate) = next else {
                        break;
                    };
                    let outcome = process_order(
                        &options,
                        repo,
                        config,
                        regole,
                        progetto_id,
                        giro_name,
                        lavoro,
                        &mandate,
                        started_at,
                    );
                    if outcome.applied {
                        let path = giro.join(format!("{}.md", mandate.role));
                        if let Ok(text) = fs::read_to_string(&path) {
                            let mut map = read_resume(&ripresa);
                            map.insert(mandate.role.clone(), sha_hex(text.as_bytes()));
                            write_resume(&ripresa, &map);
                        }
                    }
                    outcomes
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push(outcome);
                }
            });
        }
    });
    let mut final_outcomes = outcomes.lock().unwrap_or_else(|p| p.into_inner()).clone();
    final_outcomes.sort_by(|a, b| a.role.cmp(&b.role));
    write_report(&giro, &lavoro, &final_outcomes);
    println!("report: {}", giro.join("RAPPORTO.md").display());
    Ok(if final_outcomes.iter().any(|item| !item.applied) {
        1
    } else {
        0
    })
}

/// How busy the machine is. A test never waits for it: a build machine reports the load of its
/// whole host, and a round would sit there for ever.
fn load_average() -> f64 {
    if cfg!(test) {
        return 0.0;
    }
    fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|text| text.split_whitespace().next()?.parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// Format the validation report for `--controlla`.
pub fn format_controlla(giro: &Path) -> Result<bool, String> {
    let repo = git_toplevel(giro)?;
    let config = config::load_config(&repo)?;
    let mandates = load_mandates(giro, &repo)?;
    let mut ok = true;
    for mandate in &mandates {
        let mut defects = validate_worker_order(&mandate.body);
        if let Some(voce) = &mandate.voce {
            let roadmap = roadmap_items(&repo, &config);
            if !roadmap.contains(voce) {
                defects.push(format!("item {voce} is not in the roadmap"));
            }
        }
        if defects.is_empty() {
            println!("ok           {}", mandate.role);
        } else {
            ok = false;
            println!("REWRITE {}: {}", mandate.role, defects.join("; "));
        }
    }
    Ok(ok)
}

/// List rounds in a repository and validate them (used by the Rune API too).
pub fn scan_project(root: &Path) -> Result<(SwarmConfig, Vec<crate::round::Round>), String> {
    let config = config::load_config(root)?;
    let rounds = discover_rounds(root, &config.giri);
    Ok((config, rounds))
}

// The UI state is stored in the shared HarnessState by `upsert_ui_worker`.

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn init_repo(dir: &Path) {
        run_git(dir, &["init", "--quiet"]).unwrap();
        run_git(dir, &["config", "user.name", "test"]).unwrap();
        run_git(dir, &["config", "user.email", "test@example.com"]).unwrap();
        run_git(dir, &["config", "commit.gpgsign", "false"]).unwrap();
    }

    fn commit_all(dir: &Path, message: &str) {
        run_git(dir, &["add", "--all"]).unwrap();
        run_git(dir, &["commit", "--quiet", "-m", message]).unwrap();
    }

    fn fixture_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        std::fs::create_dir_all(dir.path().join(".teamswarm")).unwrap();
        std::fs::write(
            dir.path().join(".teamswarm/config.json"),
            r#"{
              "descrizione": "demo repo",
              "giri": "docs/squadra",
              "cancello": [
                {"nome":"check","quando":"\\.txt$","comando":["sh","-c","test -f said.txt && grep -q fixed said.txt"],"secondi":10}
              ]
            }"#,
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("docs/squadra/giro-1")).unwrap();
        std::fs::write(dir.path().join("README.md"), "demo\n").unwrap();
        commit_all(dir.path(), "base");
        dir
    }

    fn fake_opencode(dir: &Path, content: &str) -> PathBuf {
        let path = dir.join("fake-opencode");
        std::fs::write(&path, content).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn full_round_applies_assigned_file_then_gate_correction() {
        let repo = fixture_repo();
        let fake = fake_opencode(
            repo.path(),
            r#"#!/bin/sh
if grep -q "ERRORS FOUND BY THE GATE" .opencode/mandato.md; then
  echo fixed > said.txt
else
  echo wrong > said.txt
fi
echo '{"type":"text","text":"STEP 1: DONE\nLEARNED:\n- ok | prova: check"}'
"#,
        );
        // A gate that only accepts `fixed` forces one correction turn.
        std::fs::write(
            repo.path().join(".teamswarm/config.json"),
            r#"{"descrizione":"demo","giri":"docs/squadra","cancello":[{"nome":"check","quando":"\\.txt$","comando":["sh","-c","grep -q fixed said.txt"],"secondi":10}]}"#,
        )
        .unwrap();
        commit_all(repo.path(), "gate accepts fixed only");
        std::fs::write(
            repo.path().join("docs/squadra/giro-1/alpha.md"),
            "---\nmodello: opencode/deepseek-v4.1-flash-free\ntipo: file\nfile:\n  - said.txt\n---\nGOAL: write said.txt\n\n1. Write `said.txt` with the word fixed.\n\nCHECK:\n- said.txt contains fixed\n",
        )
        .unwrap();
        commit_all(repo.path(), "order");
        let cache = repo.path().join("cache");
        let options = RunOptions {
            cache_dir: cache.clone(),
            state_dir: cache.join("harness"),
            opencode_config: repo.path().join("opencode.json"),
            opencode_bin: Some(fake.to_string_lossy().into_owned()),
            skip_probe: true,
            skip_gate: false,
            parallel: 1,
            minutes: 1,
            rifai: true,
            prova: false,
        };
        let code = run_round(&repo.path().join("docs/squadra/giro-1"), &options).unwrap();
        assert_eq!(code, 0);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("said.txt"))
                .unwrap()
                .trim(),
            "fixed"
        );
        let report =
            std::fs::read_to_string(repo.path().join("docs/squadra/giro-1/RAPPORTO.md")).unwrap();
        assert!(report.contains("## alpha"));
        assert!(report.contains("(applied)"));
        let state = state::load_state(&cache.join("harness")).unwrap();
        assert_eq!(state.workers.len(), 1);
    }

    #[test]
    fn assigned_perimeter_rejects_outside_files_and_tracks_outside() {
        let repo = fixture_repo();
        let fake = fake_opencode(
            repo.path(),
            r#"#!/bin/sh
echo wanted > said.txt
echo stray > other.txt
echo '{"type":"text","text":"STEP 1: DONE"}'
"#,
        );
        std::fs::write(
            repo.path().join(".teamswarm/config.json"),
            r#"{"descrizione":"demo","giri":"docs/squadra","cancello":[{"nome":"check","quando":"\\.txt$","comando":["sh","-c","grep -q wanted said.txt"],"secondi":10}]}"#,
        )
        .unwrap();
        commit_all(repo.path(), "gate");
        std::fs::write(
            repo.path().join("docs/squadra/giro-1/alpha.md"),
            "---\nmodello: opencode/deepseek-v4.1-flash-free\ntipo: file\nfile:\n  - said.txt\n---\nGOAL: write said.txt\n\n1. Write said.txt.\n\nCHECK:\n- said.txt exists\n",
        )
        .unwrap();
        commit_all(repo.path(), "order");
        let cache = repo.path().join("cache");
        let options = RunOptions {
            cache_dir: cache.clone(),
            state_dir: cache.join("harness"),
            opencode_config: repo.path().join("opencode.json"),
            opencode_bin: Some(fake.to_string_lossy().into_owned()),
            skip_probe: true,
            skip_gate: false,
            parallel: 1,
            minutes: 1,
            rifai: true,
            prova: false,
        };
        let code = run_round(&repo.path().join("docs/squadra/giro-1"), &options).unwrap();
        assert_eq!(code, 0);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("said.txt"))
                .unwrap()
                .trim(),
            "wanted"
        );
        assert!(!repo.path().join("other.txt").exists());
        let report =
            std::fs::read_to_string(repo.path().join("docs/squadra/giro-1/RAPPORTO.md")).unwrap();
        assert!(report.contains("other.txt"));
    }

    #[test]
    fn the_report_of_a_round_does_not_stop_the_next_one() {
        let repo = fixture_repo();
        let round = repo.path().join("rounds/one");
        std::fs::create_dir_all(&round).unwrap();
        std::fs::write(round.join("prices.md"), "order").unwrap();
        run_git(repo.path(), &["add", "rounds"]).unwrap();
        std::fs::write(round.join("RAPPORTO.md"), "report").unwrap();
        let listed = dirty_files(repo.path());
        assert!(
            listed.iter().any(|line| line.ends_with("prices.md")),
            "{listed:?}"
        );
        assert!(
            !listed.iter().any(|line| line.contains("RAPPORTO")),
            "{listed:?}"
        );
    }

    #[test]
    fn vague_order_is_refused_before_running() {
        let repo = fixture_repo();
        std::fs::write(
            repo.path().join("docs/squadra/giro-1/bad.md"),
            "---\nmodello: auto\ntipo: file\nfile:\n  - a.txt\n---\nGOAL: x\n\n1. If you want, do it.\n\nCHECK:\n- exists\n",
        )
        .unwrap();
        commit_all(repo.path(), "bad order");
        let err = run_round(
            &repo.path().join("docs/squadra/giro-1"),
            &RunOptions {
                cache_dir: repo.path().join("cache"),
                state_dir: repo.path().join("cache/harness"),
                opencode_config: repo.path().join("opencode.json"),
                opencode_bin: None,
                skip_probe: true,
                skip_gate: false,
                parallel: 1,
                minutes: 1,
                rifai: true,
                prova: false,
            },
        )
        .unwrap_err();
        assert!(err.contains("not ready for a worker"));
    }

    #[test]
    fn overview_glob_overlap_and_import_tests() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/a.rs"), "").unwrap();
        let a = order::parse_order(
            "docs/a.md",
            "---\nmodello: auto\ntipo: file\nfile:\n  - src/*.rs\n---\nGOAL: x\n\n1. y\n\nCHECK:\n- z\n",
        )
        .unwrap();
        let b = order::parse_order(
            "docs/b.md",
            "---\nmodello: auto\ntipo: file\nfile:\n  - src/a.rs\n---\nGOAL: x\n\n1. y\n\nCHECK:\n- z\n",
        )
        .unwrap();
        let doubled = overlaps(&[a, b], &["src/a.rs".to_string()]);
        assert_eq!(doubled.len(), 1);
    }
}
