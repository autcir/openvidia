//! A round: every order of one folder, run side by side.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{self, Config};
use crate::copy::{self, Copy};
use crate::order::Order;
use crate::process::{self, End};
use crate::worker;

pub const REPORT: &str = "REPORT.md";
const ATTEMPTS: u32 = 3;
const FEEDBACK_LINES: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Applied,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outcome {
    pub status: Status,
    pub detail: String,
    #[serde(default)]
    pub files: Vec<String>,
    /// Changes outside the order, thrown away.
    #[serde(default)]
    pub outside: Vec<String>,
    /// Names of the checks that passed. Empty means nobody checked the change.
    #[serde(default)]
    pub checks: Vec<String>,
    pub attempts: u32,
    pub seconds: u64,
    /// The order and the configuration this result belongs to.
    pub fingerprint: String,
}

pub struct Round {
    pub repo: PathBuf,
    pub folder: PathBuf,
    pub orders: Vec<Order>,
    pub config: Config,
    /// Logs, patches, results and copies. Outside the project.
    pub state: PathBuf,
    fingerprint_base: String,
}

pub struct Options {
    pub program: String,
    pub parallel: usize,
    pub limit: Duration,
    /// Run also the orders that are already applied.
    pub again: bool,
}

fn hash(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.len().to_le_bytes());
        hasher.update(part.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .take(8)
        .fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

fn cache_dir() -> Result<PathBuf, String> {
    let from = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(dir) = from("OPENVIDIA_TEAM_DIR") {
        return Ok(PathBuf::from(dir));
    }
    from("XDG_CACHE_HOME")
        .or_else(|| from("LOCALAPPDATA"))
        .map(PathBuf::from)
        .or_else(|| from("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .map(|dir| dir.join("openvidia/team"))
        .ok_or_else(|| "set OPENVIDIA_TEAM_DIR to a folder for copies and logs".to_string())
}

fn fail(path: &Path) -> impl Fn(std::io::Error) -> String {
    let path = path.display().to_string();
    move |error| format!("{path}: {error}")
}

impl Round {
    /// Reads and checks everything. Nothing is started and nothing is written.
    pub fn load(folder: &Path) -> Result<Self, String> {
        Self::load_in(folder, &cache_dir()?)
    }

    fn load_in(folder: &Path, cache: &Path) -> Result<Self, String> {
        let folder = fs::canonicalize(folder).map_err(fail(folder))?;
        let repo = copy::top_level(&folder)?;
        let config = config::load(&repo)?;
        let mut paths: Vec<PathBuf> = fs::read_dir(&folder)
            .map_err(fail(&folder))?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
            .filter(|path| path.file_name().is_some_and(|name| name != REPORT))
            .collect();
        paths.sort();
        if paths.is_empty() {
            return Err(format!("{}: no orders (`.md` files)", folder.display()));
        }
        let mut orders = Vec::new();
        let mut problems = Vec::new();
        for path in &paths {
            match Order::load(path) {
                Ok(order) => orders.push(order),
                Err(problem) => problems.push(problem),
            }
        }
        for (index, a) in orders.iter().enumerate() {
            for b in &orders[index + 1..] {
                if a.overlaps(b) {
                    problems.push(format!(
                        "{} and {} can change the same file",
                        a.role, b.role
                    ));
                }
            }
        }
        if !problems.is_empty() {
            return Err(problems.join("\n"));
        }
        let fingerprint_base = fs::read_to_string(repo.join(config::FILE)).unwrap_or_default();
        let id = hash(&[&repo.to_string_lossy(), &folder.to_string_lossy()]);
        Ok(Self {
            state: cache.join(id),
            repo,
            folder,
            orders,
            config,
            fingerprint_base,
        })
    }

    fn fingerprint(&self, order: &Order) -> String {
        hash(&[&self.fingerprint_base, &order.source])
    }

    fn file(&self, order: &Order, extension: &str) -> PathBuf {
        self.state.join(format!("{}.{extension}", order.role))
    }

    /// The saved result of an order, when neither it nor the checks changed.
    pub fn saved(&self, order: &Order) -> Option<Outcome> {
        let text = fs::read_to_string(self.file(order, "json")).ok()?;
        let outcome: Outcome = serde_json::from_str(&text).ok()?;
        (outcome.fingerprint == self.fingerprint(order)).then_some(outcome)
    }

    /// Runs the round and returns one result for each order.
    pub fn run(&self, options: &Options) -> Result<BTreeMap<String, Outcome>, String> {
        fs::create_dir_all(&self.state).map_err(fail(&self.state))?;
        // Two rounds would mix their changes in one working tree. The system
        // releases the lock when the process ends, however it ends.
        let path = self
            .state
            .with_file_name(format!("{}.lock", hash(&[&self.repo.to_string_lossy()])));
        let lock = File::create(&path).map_err(fail(&path))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err("another round is running on this project".to_string());
            }
            Err(TryLockError::Error(error)) => return Err(fail(&path)(error)),
        }

        let mut results = BTreeMap::new();
        let mut todo = Vec::new();
        for order in &self.orders {
            match self.saved(order) {
                Some(outcome) if outcome.status == Status::Applied && !options.again => {
                    eprintln!("{}: already applied", order.role);
                    results.insert(order.role.clone(), outcome);
                }
                _ => todo.push(order),
            }
        }
        let busy: Vec<String> = copy::uncommitted(&self.repo)?
            .into_iter()
            .filter(|file| todo.iter().any(|order| order.owns(file)))
            .collect();
        if !busy.is_empty() {
            return Err(format!(
                "commit or drop these changes first, the orders touch them: {}",
                busy.join(", ")
            ));
        }

        todo.reverse();
        let queue = Mutex::new(todo);
        let done = Mutex::new(&mut results);
        let tree = Mutex::new(());
        std::thread::scope(|scope| {
            for _ in 0..options.parallel.max(1) {
                scope.spawn(|| {
                    while !process::stopped() {
                        let Some(order) = queue.lock().ok().and_then(|mut queue| queue.pop())
                        else {
                            break;
                        };
                        eprintln!("{}: started with {}", order.role, order.model);
                        let outcome = self.work(order, options, &tree);
                        eprintln!("{}: {}", order.role, line(&outcome));
                        if let Ok(mut done) = done.lock() {
                            done.insert(order.role.clone(), outcome);
                        }
                    }
                });
            }
        });
        let report = self.folder.join(REPORT);
        fs::write(&report, self.report(&results)).map_err(fail(&report))?;
        Ok(results)
    }

    fn work(&self, order: &Order, options: &Options, tree: &Mutex<()>) -> Outcome {
        let start = Instant::now();
        let mut outcome = Outcome {
            status: Status::Failed,
            detail: String::new(),
            files: Vec::new(),
            outside: Vec::new(),
            checks: Vec::new(),
            attempts: 0,
            seconds: 0,
            fingerprint: self.fingerprint(order),
        };
        match self.attempts(order, options, tree, &mut outcome) {
            Ok(()) => outcome.status = Status::Applied,
            Err(_) if process::stopped() => {
                outcome.status = Status::Stopped;
                outcome.detail = "stopped before the end".to_string();
            }
            Err(problem) => outcome.detail = problem,
        }
        outcome.seconds = start.elapsed().as_secs();
        let path = self.file(order, "json");
        if let Err(problem) = serde_json::to_string_pretty(&outcome)
            .map_err(|error| error.to_string())
            .and_then(|text| fs::write(&path, text).map_err(fail(&path)))
        {
            eprintln!("{}: result not saved: {problem}", order.role);
        }
        outcome
    }

    fn attempts(
        &self,
        order: &Order,
        options: &Options,
        tree: &Mutex<()>,
        outcome: &mut Outcome,
    ) -> Result<(), String> {
        let log = self.file(order, "log");
        fs::write(&log, "").map_err(fail(&log))?;
        let copy = Copy::create(&self.repo, self.state.join("copies").join(&order.role))?;
        worker::write_agent(&copy.dir, order)?;
        let session = session_id(&self.state, order);
        let minutes = options.limit.as_secs().div_ceil(60);
        let mut prompt = format!(
            "Carry out your order now. You have {minutes} minutes. Then say in two lines what you changed."
        );
        loop {
            outcome.attempts += 1;
            let before = fs::metadata(&log).map_or(0, |meta| meta.len());
            let end = worker::run(
                &options.program,
                &copy.dir,
                order,
                &session,
                &prompt,
                &log,
                options.limit,
            )?;
            let said = worker::said(&text_from(&log, before));
            match end {
                End::Exit(_) => {}
                End::TimeLimit => return Err(format!("no answer within {minutes} minutes")),
                End::Stopped => return Err("stopped".to_string()),
            }
            let change = copy.collect(order)?;
            for file in change.outside {
                if !outcome.outside.contains(&file) {
                    outcome.outside.push(file);
                }
            }
            outcome.files = change.files;
            if outcome.files.is_empty()
                && let Some(error) = said.error
            {
                // The proxy has already rotated keys and models: asking again
                // right away would meet the same error.
                return Err(format!("the model did not answer: {error}"));
            }
            let patch = self.file(order, "patch");
            fs::write(&patch, &change.patch).map_err(fail(&patch))?;

            let problem = match self.verify(&copy, order, &outcome.files) {
                Ok(checks) => {
                    outcome.checks = checks;
                    let _one_at_a_time = tree.lock().map_err(|error| error.to_string())?;
                    copy::apply(&self.repo, &change.patch)?;
                    outcome.detail = said.text.unwrap_or_default();
                    return Ok(());
                }
                Err(problem) => problem,
            };
            if process::stopped() || outcome.attempts >= ATTEMPTS {
                return Err(problem);
            }
            copy.reset_to_staged()?;
            prompt = format!(
                "Your change was not accepted:\n\n{problem}\n\nCorrect it. Your files are still: {}.",
                order.files.join(", ")
            );
        }
    }

    /// Runs the checks that cover the change. An error is the text the worker gets.
    fn verify(&self, copy: &Copy, order: &Order, files: &[String]) -> Result<Vec<String>, String> {
        if files.is_empty() {
            return Err("No file of the order was changed.".to_string());
        }
        for file in order
            .files
            .iter()
            .filter(|file| !crate::glob::is_pattern(file))
        {
            if !copy.dir.join(file).is_file() {
                return Err(format!("`{file}` does not exist."));
            }
        }
        let _links = Links::create(&self.repo, &copy.dir, &self.config.link)?;
        let mut passed = Vec::new();
        for check in self.config.check.iter().filter(|check| check.covers(files)) {
            let log = self.file(order, "check.log");
            fs::write(&log, "").map_err(fail(&log))?;
            let Some((program, args)) = check.command.split_first() else {
                continue;
            };
            let mut command = Command::new(program);
            command
                .args(args)
                .current_dir(&copy.dir)
                .env("PWD", &copy.dir);
            let end = process::run(&mut command, &log, Duration::from_secs(check.seconds))?;
            let verdict = match end {
                End::Exit(0) => {
                    passed.push(check.name.clone());
                    continue;
                }
                End::Exit(code) => format!("ended with code {code}"),
                End::TimeLimit => format!("took more than {} seconds", check.seconds),
                End::Stopped => "was stopped".to_string(),
            };
            return Err(format!(
                "The check `{}` {verdict}:\n{}",
                check.name,
                tail(&text_from(&log, 0), FEEDBACK_LINES)
            ));
        }
        Ok(passed)
    }

    fn report(&self, results: &BTreeMap<String, Outcome>) -> String {
        let mut text = "# Team report\n\nNothing is committed. Read `git diff`, then run the whole test suite.\n".to_string();
        for order in &self.orders {
            let Some(outcome) = results.get(&order.role) else {
                let _ = write!(text, "\n## {}: not started\n", order.role);
                continue;
            };
            let _ = write!(text, "\n## {}: {}\n\n", order.role, line(outcome));
            if !outcome.detail.is_empty() {
                let _ = writeln!(
                    text,
                    "```text\n{}\n```\n",
                    outcome.detail.replace("```", "'''")
                );
            }
            if outcome.status == Status::Failed && !outcome.files.is_empty() {
                let _ = writeln!(
                    text,
                    "Patch, not applied: `{}`\n",
                    self.file(order, "patch").display()
                );
            }
            let _ = writeln!(text, "Log: `{}`", self.file(order, "log").display());
        }
        text
    }
}

/// One line about a result, for the terminal and the report.
pub fn line(outcome: &Outcome) -> String {
    let mut text = match outcome.status {
        Status::Applied if outcome.checks.is_empty() => {
            format!("applied, NO CHECK covers {}", outcome.files.join(", "))
        }
        Status::Applied => format!(
            "applied {} (passed: {})",
            outcome.files.join(", "),
            outcome.checks.join(", ")
        ),
        Status::Failed => format!(
            "failed: {}",
            outcome.detail.lines().next().unwrap_or("no reason given")
        ),
        Status::Stopped => "stopped".to_string(),
    };
    if !outcome.outside.is_empty() {
        let _ = write!(text, "; thrown away: {}", outcome.outside.join(", "));
    }
    let _ = write!(
        text,
        " [{} s, attempt {}]",
        outcome.seconds, outcome.attempts
    );
    text
}

/// A new session for each run, kept for its corrections.
fn session_id(state: &Path, order: &Order) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    let id = hash(&[&state.to_string_lossy(), &order.role, &now.to_string()]);
    format!("ses_team{id}")
}

fn text_from(path: &Path, start: u64) -> String {
    let bytes = fs::read(path).unwrap_or_default();
    let start = usize::try_from(start).unwrap_or(0).min(bytes.len());
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// Ignored folders lent to the checks. They are gone before the next attempt,
/// so a worker never sees them as its own change.
struct Links(Vec<PathBuf>);

impl Links {
    fn create(repo: &Path, copy: &Path, names: &[String]) -> Result<Self, String> {
        let mut links = Self(Vec::new());
        for name in names {
            let (from, to) = (repo.join(name), copy.join(name));
            if !from.is_dir() || to.exists() {
                continue;
            }
            #[cfg(unix)]
            let made = std::os::unix::fs::symlink(&from, &to);
            #[cfg(windows)]
            let made = std::os::windows::fs::symlink_dir(&from, &to);
            made.map_err(fail(&to))?;
            links.0.push(to);
        }
        Ok(links)
    }
}

impl Drop for Links {
    fn drop(&mut self) {
        for link in &self.0 {
            // Removes the link, never what it points at.
            #[cfg(unix)]
            let _ = fs::remove_file(link);
            #[cfg(windows)]
            let _ = fs::remove_dir(link);
        }
    }
}

#[cfg(all(test, unix))]
#[path = "round_tests.rs"]
mod tests;
