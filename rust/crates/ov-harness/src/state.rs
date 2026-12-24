//! Persisted harness state: projects, discovered rounds, workers, events and
//! the embedded OpenVidia bridge snapshot. Pure data; runtime owns mutations.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::SwarmConfig;
use crate::round::Round;
use crate::select::ModelCandidate;

pub const STATE_FILE: &str = "harness-state.json";
pub const STATE_VERSION: u32 = 1;
const MAX_EVENTS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerStatus {
    Queued,
    Running,
    Gate,
    Blocked,
    Done,
    Failed,
}

impl WorkerStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Gate => "gate",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self, Self::Running | Self::Gate)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Worker {
    pub id: String,
    pub project: String,
    pub round: String,
    pub role: String,
    pub model: String,
    pub status: WorkerStatus,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub steps: usize,
    #[serde(default)]
    pub checks: usize,
    #[serde(default)]
    pub log_path: Option<String>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub started_at: Option<u64>,
    #[serde(default)]
    pub finished_at: Option<u64>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub report: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectSnapshot {
    pub id: String,
    pub name: String,
    pub root: String,
    pub config: SwarmConfig,
    pub rounds: Vec<Round>,
    pub updated_at: u64,
}

impl ProjectSnapshot {
    pub fn order_count(&self) -> usize {
        self.rounds.iter().map(|round| round.orders.len()).sum()
    }

    pub fn valid_order_count(&self) -> usize {
        self.rounds.iter().map(Round::valid_count).sum()
    }

    pub fn error_count(&self) -> usize {
        self.rounds.iter().map(Round::error_count).sum()
    }

    pub fn find_round(&self, round_id: &str) -> Option<&Round> {
        self.rounds.iter().find(|round| round.id == round_id)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProviderRow {
    pub id: String,
    pub prefix: String,
    pub label: String,
    pub keys: usize,
    pub live_keys: usize,
    pub catalog_models: usize,
    pub healthy_endpoints: usize,
    pub total_endpoints: usize,
    #[serde(default)]
    pub catalog_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BridgeInfo {
    pub url: String,
    pub proxy_port: u16,
    pub api_port: u16,
    pub providers: Vec<ProviderRow>,
    pub models: Vec<ModelCandidate>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub ts: u64,
    pub kind: String,
    #[serde(default)]
    pub project: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HarnessState {
    pub version: u32,
    #[serde(default)]
    pub active_project: Option<String>,
    #[serde(default)]
    pub projects: Vec<ProjectSnapshot>,
    #[serde(default)]
    pub workers: Vec<Worker>,
    #[serde(default)]
    pub events: Vec<Event>,
    #[serde(default)]
    pub bridge: Option<BridgeInfo>,
}

impl Default for HarnessState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            active_project: None,
            projects: Vec::new(),
            workers: Vec::new(),
            events: Vec::new(),
            bridge: None,
        }
    }
}

impl HarnessState {
    pub fn active_project(&self) -> Option<&ProjectSnapshot> {
        if let Some(id) = &self.active_project
            && let Some(project) = self.projects.iter().find(|project| &project.id == id)
        {
            return Some(project);
        }
        self.projects.first()
    }

    pub fn project(&self, id: &str) -> Option<&ProjectSnapshot> {
        self.projects.iter().find(|project| project.id == id)
    }

    pub fn event(&mut self, kind: &str, project: Option<&str>, message: impl Into<String>) {
        self.events.push(Event {
            ts: now_s(),
            kind: kind.to_string(),
            project: project.map(str::to_string),
            message: message.into(),
        });
        if self.events.len() > MAX_EVENTS {
            let drain = self.events.len() - MAX_EVENTS;
            self.events.drain(..drain);
        }
    }

    pub fn worker(&self, id: &str) -> Option<&Worker> {
        self.workers.iter().find(|worker| worker.id == id)
    }

    pub fn active_workers(&self) -> usize {
        self.workers
            .iter()
            .filter(|worker| worker.status.is_active())
            .count()
    }

    pub fn worker_for(&self, project: &str, round: &str, role: &str) -> Option<&Worker> {
        self.workers.iter().rev().find(|worker| {
            worker.project == project && worker.round == round && worker.role == role
        })
    }
}

pub fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

/// One folder for the window, the server and the `teamswarm` command: a round started from the
/// terminal is only visible in the window when both read the same place.
pub fn default_state_dir() -> PathBuf {
    state_dir_from(
        std::env::var_os("OPENVIDIA_HARNESS_STATE_DIR"),
        &crate::paths::cache_dir(),
    )
}

fn state_dir_from(chosen: Option<std::ffi::OsString>, cache: &Path) -> PathBuf {
    chosen
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| cache.join("harness"), PathBuf::from)
}

pub fn state_path(state_dir: &Path) -> PathBuf {
    state_dir.join(STATE_FILE)
}

pub fn load_state(state_dir: &Path) -> Result<HarnessState, String> {
    let path = state_path(state_dir);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(HarnessState::default());
    };
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn save_state(state_dir: &Path, state: &HarnessState) -> Result<(), String> {
    let text = serde_json::to_string_pretty(state)
        .map_err(|error| format!("harness state serialization: {error}"))?;
    ov_config_core::atomic_write::atomic_write(&state_path(state_dir), &text, 0o600)
        .map_err(|error| error.to_string())
}

/// Stable project id from the directory name (`/work/foo` -> `foo`).
pub fn project_id_for(root: &Path) -> String {
    let raw = root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("project");
    let mut id = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            id.push(ch.to_ascii_lowercase());
        } else if !id.ends_with('-') {
            id.push('-');
        }
    }
    let id = id.trim_matches('-').to_string();
    if id.is_empty() {
        "project".to_string()
    } else {
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_state_folder_wins_over_the_cache() {
        let cache = Path::new("/cache");
        assert_eq!(state_dir_from(None, cache), cache.join("harness"));
        assert_eq!(
            state_dir_from(Some("".into()), cache),
            cache.join("harness")
        );
        assert_eq!(
            state_dir_from(Some("/chosen".into()), cache),
            PathBuf::from("/chosen")
        );
    }

    #[test]
    fn state_round_trips_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = HarnessState::default();
        state.event("info", Some("demo"), "started");
        save_state(dir.path(), &state).unwrap();
        let loaded = load_state(dir.path()).unwrap();
        assert_eq!(loaded.version, STATE_VERSION);
        assert_eq!(loaded.events.len(), 1);
        assert_eq!(loaded.events[0].message, "started");
    }

    #[test]
    fn events_are_bounded() {
        let mut state = HarnessState::default();
        for i in 0..600 {
            state.event("log", None, format!("line {i}"));
        }
        assert_eq!(state.events.len(), MAX_EVENTS);
        assert!(state.events[0].message.ends_with("100"));
    }

    #[test]
    fn project_ids_are_slugified() {
        assert_eq!(
            project_id_for(Path::new("/home/u/My Project")),
            "my-project"
        );
        assert_eq!(project_id_for(Path::new("/")), "project");
    }

    #[test]
    fn worker_status_active_flags() {
        assert!(WorkerStatus::Running.is_active());
        assert!(WorkerStatus::Gate.is_active());
        assert!(!WorkerStatus::Done.is_active());
        assert_eq!(WorkerStatus::Blocked.label(), "blocked");
    }
}
