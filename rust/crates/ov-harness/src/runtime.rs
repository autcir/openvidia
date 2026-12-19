//! Harness runtime: persistent state, project discovery, worker planning,
//! child-process supervision and native gate execution. Pure state lives in
//! `state.rs`; this module owns the side effects (files, processes, logs).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::load_config;
use crate::order::{expand_gate_command, matching_gate_steps};
use crate::round::discover_rounds;
use crate::select::{ModelCandidate, complexity_for_order, pick_model, role_for_order};
use crate::state::{
    BridgeInfo, HarnessState, ProjectSnapshot, Worker, WorkerStatus, now_s, project_id_for,
    save_state,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GateStepReport {
    pub name: String,
    pub command: Vec<String>,
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub output: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GateReport {
    pub ok: bool,
    pub steps: Vec<GateStepReport>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ValidationError {
    pub path: String,
    pub error: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ValidationReport {
    pub ok: bool,
    pub project: String,
    pub rounds: usize,
    pub orders: usize,
    pub invalid: usize,
    pub errors: Vec<ValidationError>,
}

pub struct HarnessRuntime {
    state_dir: PathBuf,
    state: Arc<Mutex<HarnessState>>,
}

impl HarnessRuntime {
    pub fn open(state_dir: &Path) -> Result<Self, String> {
        let state = crate::state::load_state(state_dir)?;
        Ok(Self {
            state_dir: state_dir.to_path_buf(),
            state: Arc::new(Mutex::new(state)),
        })
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    pub fn snapshot(&self) -> HarnessState {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn save(&self) -> Result<(), String> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        save_state(&self.state_dir, &state)
    }

    /// Register or refresh one project. The root is canonicalized exact; the
    /// id comes from the directory name and is stable across rescans.
    pub fn register_project(&self, root: &Path) -> Result<ProjectSnapshot, String> {
        let root = root
            .canonicalize()
            .map_err(|error| format!("cannot resolve {}: {error}", root.display()))?;
        let config = load_config(&root)?;
        let rounds = discover_rounds(&root, &config.giri);
        let id = project_id_for(&root);
        let name = root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("project")
            .to_string();
        let snapshot = ProjectSnapshot {
            id: id.clone(),
            name,
            root: root.to_string_lossy().into_owned(),
            config,
            rounds,
            updated_at: now_s(),
        };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = state.projects.iter_mut().find(|p| p.id == id) {
            *existing = snapshot.clone();
        } else {
            state.projects.push(snapshot.clone());
        }
        state.active_project = Some(id.clone());
        state.event(
            "project",
            Some(&id),
            format!(
                "scanned {} rounds, {} orders ({} invalid)",
                snapshot.rounds.len(),
                snapshot.order_count(),
                snapshot.error_count()
            ),
        );
        save_state(&self.state_dir, &state)?;
        Ok(snapshot)
    }

    /// Refresh every known project from disk.
    pub fn rescan(&self) -> Result<Vec<ProjectSnapshot>, String> {
        let roots: Vec<(String, PathBuf)> = {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state
                .projects
                .iter()
                .map(|project| (project.id.clone(), PathBuf::from(&project.root)))
                .collect()
        };
        let mut out = Vec::new();
        for (id, root) in roots {
            let config = load_config(&root)?;
            let rounds = discover_rounds(&root, &config.giri);
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(project) = state.projects.iter_mut().find(|project| project.id == id) {
                project.config = config;
                project.rounds = rounds;
                project.updated_at = now_s();
                out.push(project.clone());
            }
            state.event("project", Some(&id), "rescanned");
            save_state(&self.state_dir, &state)?;
        }
        Ok(out)
    }

    pub fn set_bridge(
        &self,
        url: &str,
        proxy_port: u16,
        api_port: u16,
        providers: Vec<crate::state::ProviderRow>,
        models: Vec<ModelCandidate>,
    ) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.bridge = Some(BridgeInfo {
            url: url.to_string(),
            proxy_port,
            api_port,
            providers,
            models,
        });
        state.event(
            "bridge",
            None,
            format!("bridge snapshot refreshed at {url}"),
        );
        save_state(&self.state_dir, &state)
    }

    /// Plan one order as a queued worker. An explicit model wins; otherwise the
    /// native selector picks a free healthy model from the bridge catalog.
    pub fn plan_worker(
        &self,
        project_id: Option<&str>,
        round_id: &str,
        role: &str,
        model: Option<&str>,
    ) -> Result<Worker, String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let project = match project_id {
            Some(id) => state
                .project(id)
                .ok_or_else(|| format!("unknown project: {id}"))?
                .clone(),
            None => state
                .active_project()
                .ok_or_else(|| "no project registered".to_string())?
                .clone(),
        };
        let round = project
            .find_round(round_id)
            .ok_or_else(|| format!("unknown round: {round_id}"))?;
        let loaded = round
            .find(role)
            .ok_or_else(|| format!("unknown order: {round_id}/{role}"))?;
        let order = loaded.order.as_ref().ok_or_else(|| {
            loaded
                .error
                .clone()
                .unwrap_or_else(|| "invalid order".into())
        })?;
        let chosen = match model.filter(|value| !value.trim().is_empty()) {
            Some(value) => value.trim().to_string(),
            None => {
                let candidates = state
                    .bridge
                    .as_ref()
                    .map(|bridge| bridge.models.as_slice())
                    .unwrap_or(&[]);
                pick_model(
                    candidates,
                    role_for_order(order),
                    complexity_for_order(order),
                )
                .map(|candidate| candidate.id)
                .unwrap_or_else(|| "auto".to_string())
            }
        };
        let base_id = format!("{round_id}-{role}");
        let mut id = base_id.clone();
        let mut suffix = 2usize;
        while state.workers.iter().any(|worker| worker.id == id) {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }
        let worker = Worker {
            id: id.clone(),
            project: project.id.clone(),
            round: round_id.to_string(),
            role: role.to_string(),
            model: chosen,
            status: WorkerStatus::Queued,
            files: order.files.clone(),
            goal: order.goal.clone(),
            steps: order.steps.len(),
            checks: order.checks.len(),
            log_path: None,
            pid: None,
            started_at: None,
            finished_at: None,
            exit_code: None,
            report: None,
        };
        state.workers.push(worker.clone());
        state.event(
            "worker",
            Some(&project.id),
            format!("queued {id} ({role}) with model {}", worker.model),
        );
        save_state(&self.state_dir, &state)?;
        Ok(worker)
    }

    /// Spawn a worker command with stdout/stderr captured to a log file. The
    /// process is supervised on a thread that records the exit status.
    pub fn start_worker(
        &self,
        worker_id: &str,
        program: &str,
        args: &[String],
        cwd: Option<&Path>,
    ) -> Result<Worker, String> {
        if program.trim().is_empty() {
            return Err("program must not be empty".to_string());
        }
        let logs_dir = self.state_dir.join("logs");
        std::fs::create_dir_all(&logs_dir).map_err(|error| error.to_string())?;
        let log_path = logs_dir.join(format!("{worker_id}.log"));
        let stdout = std::fs::File::create(&log_path).map_err(|error| error.to_string())?;
        let stderr = stdout.try_clone().map_err(|error| error.to_string())?;
        let mut command = Command::new(program);
        command
            .args(args)
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .stdin(Stdio::null());
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("cannot start {program}: {error}"))?;
        let pid = child.id();
        let started_at = now_s();
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let worker = state
                .workers
                .iter_mut()
                .find(|worker| worker.id == worker_id)
                .ok_or_else(|| format!("unknown worker: {worker_id}"))?;
            if worker.status.is_active() {
                return Err(format!("worker {worker_id} is already running"));
            }
            worker.status = WorkerStatus::Running;
            worker.pid = Some(pid);
            worker.started_at = Some(started_at);
            worker.finished_at = None;
            worker.exit_code = None;
            worker.log_path = Some(log_path.to_string_lossy().into_owned());
            let project = worker.project.clone();
            state.event(
                "worker",
                Some(&project),
                format!("started {worker_id} pid {pid}: {program}"),
            );
            save_state(&self.state_dir, &state)?;
        }
        let state = self.state.clone();
        let state_dir = self.state_dir.clone();
        let id = worker_id.to_string();
        std::thread::spawn(move || {
            let result = child.wait();
            let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(worker) = guard.workers.iter_mut().find(|worker| worker.id == id) {
                worker.finished_at = Some(now_s());
                if worker.status == WorkerStatus::Running {
                    match result {
                        Ok(status) => {
                            worker.exit_code = status.code();
                            worker.status = if status.success() {
                                WorkerStatus::Done
                            } else {
                                WorkerStatus::Failed
                            };
                        }
                        Err(error) => {
                            worker.report = Some(format!("wait failed: {error}"));
                            worker.status = WorkerStatus::Failed;
                        }
                    }
                }
                let project = worker.project.clone();
                let label = worker.status.label();
                let message = format!("worker {id} {label}");
                guard.event("worker", Some(&project), message);
            }
            let _ = save_state(&state_dir, &guard);
        });
        let state = self.snapshot();
        state
            .worker(worker_id)
            .cloned()
            .ok_or_else(|| format!("worker disappeared: {worker_id}"))
    }

    pub fn stop_worker(&self, worker_id: &str) -> Result<Worker, String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let worker = state
            .workers
            .iter_mut()
            .find(|worker| worker.id == worker_id)
            .ok_or_else(|| format!("unknown worker: {worker_id}"))?;
        if let Some(pid) = worker.pid {
            let _ = Command::new("kill")
                .arg("-TERM")
                .arg(pid.to_string())
                .status();
        }
        worker.status = WorkerStatus::Blocked;
        worker.finished_at = Some(now_s());
        let project = worker.project.clone();
        let copy = worker.clone();
        state.event("worker", Some(&project), format!("stopped {worker_id}"));
        save_state(&self.state_dir, &state)?;
        Ok(copy)
    }

    /// Run the project's declared gate steps for one worker's files.
    pub fn run_gate(
        &self,
        worker_id: &str,
        copy: &Path,
        repo: &Path,
    ) -> Result<GateReport, String> {
        let worker = self
            .snapshot()
            .worker(worker_id)
            .cloned()
            .ok_or_else(|| format!("unknown worker: {worker_id}"))?;
        let project = self
            .snapshot()
            .project(&worker.project)
            .cloned()
            .ok_or_else(|| format!("unknown project: {}", worker.project))?;
        let steps = matching_gate_steps(&project.config, &worker.files);
        let copy_text = copy.to_string_lossy().into_owned();
        let repo_text = repo.to_string_lossy().into_owned();
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(entry) = state.workers.iter_mut().find(|entry| entry.id == worker_id) {
                entry.status = WorkerStatus::Gate;
            }
            save_state(&self.state_dir, &state)?;
        }
        let mut reports = Vec::new();
        let mut all_ok = true;
        for step in steps {
            let command = expand_gate_command(&step.comando, &worker.files, &copy_text, &repo_text);
            let Some(program) = command.first() else {
                continue;
            };
            let output = Command::new(program)
                .args(&command[1..])
                .current_dir(copy)
                .output();
            let (ok, exit_code, text) = match output {
                Ok(out) => (
                    out.status.success(),
                    out.status.code(),
                    format!(
                        "{}{}",
                        String::from_utf8_lossy(&out.stdout),
                        String::from_utf8_lossy(&out.stderr)
                    ),
                ),
                Err(error) => (false, None, format!("spawn failed: {error}")),
            };
            if !ok {
                all_ok = false;
            }
            reports.push(GateStepReport {
                name: step.nome.clone(),
                command,
                ok,
                exit_code,
                output: text.chars().take(4000).collect(),
            });
            if !ok {
                break;
            }
        }
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(entry) = state.workers.iter_mut().find(|entry| entry.id == worker_id) {
                entry.status = if all_ok {
                    WorkerStatus::Done
                } else {
                    WorkerStatus::Failed
                };
                entry.finished_at = Some(now_s());
                entry.report = Some(
                    reports
                        .iter()
                        .map(|r| {
                            format!(
                                "[{}] {} exit={:?}\n{}",
                                if r.ok { "ok" } else { "fail" },
                                r.name,
                                r.exit_code,
                                r.output
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
            let project = worker.project.clone();
            state.event(
                "gate",
                Some(&project),
                format!(
                    "gate {worker_id}: {} ({} steps)",
                    if all_ok { "passed" } else { "failed" },
                    reports.len()
                ),
            );
            save_state(&self.state_dir, &state)?;
        }
        Ok(GateReport {
            ok: all_ok,
            steps: reports,
        })
    }

    /// Last bytes of a worker's log, bounded for the UI and HTTP API.
    pub fn read_log(&self, worker_id: &str, max_bytes: u64) -> Result<String, String> {
        let worker = self
            .snapshot()
            .worker(worker_id)
            .cloned()
            .ok_or_else(|| format!("unknown worker: {worker_id}"))?;
        let Some(path) = worker.log_path else {
            return Ok(String::new());
        };
        let mut file = std::fs::File::open(&path).map_err(|error| error.to_string())?;
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let start = len.saturating_sub(max_bytes);
        if start > 0 {
            let _ = file.seek(SeekFrom::Start(start));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Wait until a worker leaves Running/Gate, or until the timeout expires.
    pub fn wait_for_worker(&self, worker_id: &str, timeout: Duration) -> Result<Worker, String> {
        let started = Instant::now();
        loop {
            let worker = self
                .snapshot()
                .worker(worker_id)
                .cloned()
                .ok_or_else(|| format!("unknown worker: {worker_id}"))?;
            if !worker.status.is_active() || started.elapsed() >= timeout {
                return Ok(worker);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

/// Validate every order under a project without mutating harness state.
pub fn validate_project(root: &Path) -> Result<ValidationReport, String> {
    let config = load_config(root)?;
    let rounds = discover_rounds(root, &config.giri);
    let mut orders = 0;
    let mut errors = Vec::new();
    for round in &rounds {
        for loaded in &round.orders {
            orders += 1;
            if let Some(error) = &loaded.error {
                errors.push(ValidationError {
                    path: loaded.path.clone(),
                    error: error.clone(),
                });
            }
        }
    }
    Ok(ValidationReport {
        ok: errors.is_empty(),
        project: root.to_string_lossy().into_owned(),
        rounds: rounds.len(),
        orders,
        invalid: errors.len(),
        errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_with_gate(_gate: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".teamswarm")).unwrap();
        std::fs::write(
            dir.path().join(".teamswarm/config.json"),
            r#"{"giri":"docs/squadra","cancello":[{"nome":"fmt","quando":"\\.rs$","comando":["sh","-c","echo gate-ok"],"secondi":10}]}"#,
        )
        .unwrap();
        let round = dir.path().join("docs/squadra/giro-1");
        std::fs::create_dir_all(&round).unwrap();
        std::fs::write(
            round.join("alpha.md"),
            "---\nmodello: auto\ntipo: file\nfile:\n  - src/a.rs\n---\nGOAL: do it\n\n1. Do exactly this.\n\nCHECK:\n- it exists\n",
        )
        .unwrap();
        dir
    }

    #[test]
    fn register_scan_plan_and_save_round_trip() {
        let project = project_with_gate("");
        let state_dir = tempfile::tempdir().unwrap();
        let runtime = HarnessRuntime::open(state_dir.path()).unwrap();
        let snapshot = runtime.register_project(project.path()).unwrap();
        assert_eq!(snapshot.rounds.len(), 1);
        assert_eq!(snapshot.valid_order_count(), 1);
        runtime
            .set_bridge(
                "http://127.0.0.1:1919",
                1919,
                1918,
                vec![],
                vec![ModelCandidate {
                    id: "on-tkr/free/one".into(),
                    provider: "tokenrouter".into(),
                    free: true,
                    healthy: true,
                    quality: Some(0.9),
                    ..ModelCandidate::default()
                }],
            )
            .unwrap();
        let worker = runtime
            .plan_worker(Some(&snapshot.id), "giro-1", "alpha", None)
            .unwrap();
        assert_eq!(worker.model, "on-tkr/free/one");
        assert_eq!(worker.status, WorkerStatus::Queued);
        let reopened = HarnessRuntime::open(state_dir.path()).unwrap();
        assert_eq!(reopened.snapshot().workers.len(), 1);
        assert_eq!(reopened.snapshot().projects.len(), 1);
    }

    #[test]
    fn worker_process_writes_log_and_records_exit() {
        let project = project_with_gate("");
        let state_dir = tempfile::tempdir().unwrap();
        let runtime = HarnessRuntime::open(state_dir.path()).unwrap();
        let snapshot = runtime.register_project(project.path()).unwrap();
        let worker = runtime
            .plan_worker(Some(&snapshot.id), "giro-1", "alpha", Some("on-nim/test"))
            .unwrap();
        runtime
            .start_worker(
                &worker.id,
                "sh",
                &["-c".into(), "echo worker-line".into()],
                Some(project.path()),
            )
            .unwrap();
        let done = runtime
            .wait_for_worker(&worker.id, Duration::from_secs(5))
            .unwrap();
        assert_eq!(done.status, WorkerStatus::Done);
        assert_eq!(done.exit_code, Some(0));
        let log = runtime.read_log(&worker.id, 4096).unwrap();
        assert!(log.contains("worker-line"));
    }

    #[test]
    fn gate_runs_project_steps_and_records_output() {
        let project = project_with_gate("");
        let state_dir = tempfile::tempdir().unwrap();
        let runtime = HarnessRuntime::open(state_dir.path()).unwrap();
        let snapshot = runtime.register_project(project.path()).unwrap();
        let worker = runtime
            .plan_worker(Some(&snapshot.id), "giro-1", "alpha", Some("on-nim/test"))
            .unwrap();
        let report = runtime
            .run_gate(&worker.id, project.path(), project.path())
            .unwrap();
        assert!(report.ok);
        assert_eq!(report.steps.len(), 1);
        assert!(report.steps[0].output.contains("gate-ok"));
        assert_eq!(
            runtime.snapshot().worker(&worker.id).unwrap().status,
            WorkerStatus::Done
        );
    }

    #[test]
    fn validate_project_reports_invalid_orders() {
        let project = project_with_gate("");
        let report = validate_project(project.path()).unwrap();
        assert!(report.ok);
        assert_eq!(report.orders, 1);
        std::fs::write(
            project.path().join("docs/squadra/giro-1/bad.md"),
            "not an order",
        )
        .unwrap();
        let report = validate_project(project.path()).unwrap();
        assert!(!report.ok);
        assert_eq!(report.invalid, 1);
    }
}
