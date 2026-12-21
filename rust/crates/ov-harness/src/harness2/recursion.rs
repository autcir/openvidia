// SPDX-License-Identifier: Apache-2.0
// Ported from Harness² (Google Research), https://github.com/google-research/harness2
// commit 6868817518876de8fd170c6a8354daca273b6191, Copyright Google LLC, Apache-2.0.
//! Parallel (`agg`) and sequential (`seq`) task-level recursion: Propose–Probe–Compose.
//! Each mode schedules 4k rollouts and 3k improvement stages, including shared base
//! executions. Invalid proposals receive one retry before inheriting the current harness.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::harness2::context::{self, EvidenzaInput};
use crate::harness2::ledger::Ledger;
use crate::harness2::prompts::{self, BenchPrompts};
use crate::harness2::selection::parse_tag;
use crate::harness2::tree::{self, SurfaceSpec, Tree};

pub const STAGE_ATTEMPTS: usize = 2;

#[derive(Clone, Debug)]
pub struct RunView {
    pub label: String,
    pub run_id: String,
    pub run_dir: PathBuf,
    pub ok: bool,
    pub delivered: bool,
    pub cost_usd: f64,
    pub wall_s: f64,
    pub error: String,
}

#[derive(Clone, Debug)]
pub struct Stage {
    pub label: String,
    pub dim: String,
    pub tree: Tree,
    pub kept_base: bool,
    pub fell_back: bool,
    pub error: String,
    pub usd: f64,
    pub attempts: usize,
    pub cached: bool,
    pub notes: String,
    pub execution_failed: bool,
}

#[derive(Clone, Debug)]
pub struct ModeResult {
    pub mode: String,
    pub task_id: String,
    pub k: usize,
    pub stages: Vec<Stage>,
    pub trees: BTreeMap<String, Tree>,
    pub rollouts: BTreeMap<String, RunView>,
    pub finals: Vec<String>,
    pub ledger: Option<Ledger>,
    pub similarity: Option<Value>,
    pub errors: Vec<String>,
}

impl ModeResult {
    pub fn ok(&self) -> bool {
        !self.finals.is_empty()
            && self.errors.is_empty()
            && !self.stages.iter().any(|s| s.execution_failed)
    }

    pub fn fell_back(&self) -> Vec<String> {
        self.stages
            .iter()
            .filter(|s| s.fell_back)
            .map(|s| s.label.clone())
            .collect()
    }

    pub fn to_value(&self) -> Value {
        json!({
            "mode": self.mode,
            "task_id": self.task_id,
            "k": self.k,
            "finals": self.finals,
            "ok": self.ok(),
            "fell_back": self.fell_back(),
            "kept_base": self.stages.iter().filter(|s| s.kept_base).map(|s| s.label.clone()).collect::<Vec<_>>(),
            "stages": self.stages.iter().map(|s| json!({
                "label": s.label,
                "dim": s.dim,
                "fell_back": s.fell_back,
                "kept_base": s.kept_base,
                "execution_failed": s.execution_failed,
                "attempts": s.attempts,
                "usd": s.usd,
                "cached": s.cached,
                "notes": s.notes,
                "error": s.error.chars().take(400).collect::<String>(),
            })).collect::<Vec<_>>(),
            "similarity": self.similarity,
            "ledger": self.ledger.as_ref().map(|l| l.to_value()),
            "errors": self.errors,
        })
    }
}

/// What the core needs of a benchmark: task text, rollout execution, and evidence readers.
pub trait Adapter {
    fn surface(&self) -> SurfaceSpec;
    fn task_prompt(&self, task_id: &str) -> String;
    fn validate_tree(&self, _tree: &Tree) -> Result<(), String> {
        Ok(())
    }
    fn execute(
        &mut self,
        task_id: &str,
        harness_dir: Option<&Path>,
        run_id: &str,
    ) -> Result<RunView, String>;
    fn trajectory(&self, run_dir: &Path) -> Result<String, String>;
    fn deliverable_text(&self, run_dir: &Path) -> Result<String, String>;
    fn deliverable_files(&self, _run_dir: &Path) -> Option<BTreeMap<String, String>> {
        None
    }
    fn task_files(&self, _task_id: &str) -> Option<PathBuf> {
        None
    }
    fn leak_globs(&self) -> Vec<String> {
        Vec::new()
    }
    fn proposer_deliverables_names(&self) -> bool {
        false
    }
    fn allow_subagents(&self) -> bool {
        false
    }
    fn reserved_scripts(&self) -> Vec<String> {
        Vec::new()
    }
}

pub struct Proposta<'a> {
    pub mission: &'a str,
    pub workspace: &'a Path,
    pub label: &'a str,
}

#[derive(Clone, Debug, Default)]
pub struct Risposta {
    pub text: String,
    pub cost_usd: f64,
    pub attempts: usize,
    pub cached: bool,
    pub workspace_modificato: Option<PathBuf>,
}

impl Risposta {
    pub fn semplice(testo: &str) -> Self {
        Risposta {
            text: testo.to_string(),
            cost_usd: 0.0,
            attempts: 1,
            cached: false,
            workspace_modificato: None,
        }
    }
}

pub trait Proposer {
    fn call(&mut self, richiesta: &Proposta) -> Result<Risposta, String>;
}

pub fn run_id(mode: &str, k: usize, task_id: &str, label: &str) -> String {
    format!("{mode}{k}/{}/{}", task_id.replace('/', "__"), label)
}

fn tronca(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

type Evidenze = (Vec<(String, String)>, Vec<(String, String)>);

fn evidenza_roller(adapter: &dyn Adapter, rollouts: &[RunView]) -> Evidenze {
    let mut roll_ev = Vec::new();
    let mut del_ev = Vec::new();
    for r in rollouts {
        let traj = adapter
            .trajectory(&r.run_dir)
            .unwrap_or_else(|e| format!("(trajectory unavailable: {e})"));
        roll_ev.push((r.label.clone(), traj));
        let del = if adapter.proposer_deliverables_names() {
            adapter
                .deliverable_files(&r.run_dir)
                .map(|m| m.keys().cloned().collect::<Vec<_>>().join("\n"))
                .unwrap_or_default()
        } else {
            adapter
                .deliverable_text(&r.run_dir)
                .unwrap_or_else(|_| "(no deliverable produced)".to_string())
        };
        del_ev.push((r.label.clone(), del));
    }
    (roll_ev, del_ev)
}

struct StageArgs<'a> {
    label: &'a str,
    dim: &'a str,
    job: String,
    fallback: &'a Tree,
    task_id: &'a str,
    rollouts: &'a [RunView],
    harness_dir: &'a Path,
    ctx_dir: &'a Path,
    library_dir: Option<&'a Path>,
    pool: &'a [(String, PathBuf, Option<RunView>)],
    decisions: &'a BTreeMap<String, String>,
}

fn esegui_stage(
    adapter: &mut dyn Adapter,
    prop: &mut dyn Proposer,
    surface: &SurfaceSpec,
    args: StageArgs<'_>,
) -> Stage {
    let StageArgs {
        label,
        dim,
        job,
        fallback,
        task_id,
        rollouts,
        harness_dir,
        ctx_dir,
        library_dir,
        pool,
        decisions,
    } = args;
    let ctx_root = ctx_dir.join(label);

    let (roll_ev, del_ev) = evidenza_roller(adapter, rollouts);
    let mut pool_ev: Vec<(String, PathBuf, Option<String>, Option<String>)> = Vec::new();
    for (plabel, pdir, roll) in pool {
        match roll {
            Some(rv) => {
                let traj = adapter.trajectory(&rv.run_dir).ok();
                let produced = if adapter.proposer_deliverables_names() {
                    adapter
                        .deliverable_files(&rv.run_dir)
                        .map(|m| m.keys().cloned().collect::<Vec<_>>().join("\n"))
                } else {
                    Some(
                        adapter
                            .deliverable_text(&rv.run_dir)
                            .unwrap_or_else(|_| "(nothing produced)".to_string()),
                    )
                };
                pool_ev.push((plabel.clone(), pdir.clone(), traj, produced));
            }
            None => pool_ev.push((plabel.clone(), pdir.clone(), None, None)),
        }
    }
    let leak = adapter.leak_globs();
    let source_dir = adapter.task_files(task_id);
    let prompt_task = adapter.task_prompt(task_id);
    let ev = EvidenzaInput {
        task_id,
        task_prompt: &prompt_task,
        rollouts: &roll_ev,
        deliverables: &del_ev,
        harness_dir: Some(harness_dir),
        library_dir,
        pool: &pool_ev,
        decisions,
        leak_globs: &leak,
        deliverables_names_only: adapter.proposer_deliverables_names(),
        surface,
        source_dir: source_dir.as_deref(),
    };
    let ctx_tree = match context::build(&ctx_root, &ev) {
        Ok(c) => c,
        Err(e) => {
            return Stage {
                label: label.to_string(),
                dim: dim.to_string(),
                tree: fallback.clone(),
                kept_base: false,
                fell_back: true,
                error: tronca(&format!("could not build evidence: {e}"), 400),
                usd: 0.0,
                attempts: 0,
                cached: false,
                notes: String::new(),
                execution_failed: false,
            };
        }
    };
    let mission = context::mission(&ctx_tree, &job);

    let mut err = String::new();
    let mut spent_usd = 0.0f64;
    let mut spent_calls = 0usize;
    let mut all_cached = true;
    let mut execution_failed = false;
    let mut reserved: Vec<String> = tree::RESERVED_SCRIPTS
        .iter()
        .map(|s| s.to_string())
        .collect();
    reserved.extend(adapter.reserved_scripts());

    for _attempt in 1..=STAGE_ATTEMPTS {
        let mission_full = if err.is_empty() {
            mission.clone()
        } else {
            format!(
                "{mission}\n\n# YOUR PREVIOUS ATTEMPT WAS REJECTED\n\n{err}\n\nFix it in `context/harness/` and reply again."
            )
        };
        let richiesta = Proposta {
            mission: &mission_full,
            workspace: &ctx_root,
            label,
        };
        let risposta = match prop.call(&richiesta) {
            Ok(r) => r,
            Err(e) => {
                err = tronca(&e, 400);
                execution_failed = true;
                spent_calls += 1;
                all_cached = false;
                break;
            }
        };
        spent_usd += risposta.cost_usd;
        spent_calls += if risposta.cached {
            0
        } else {
            risposta.attempts.max(1)
        };
        all_cached = all_cached && risposta.cached;

        let harness_path = risposta
            .workspace_modificato
            .clone()
            .unwrap_or_else(|| ctx_root.join("harness"));
        let mut rejected: Vec<String> = Vec::new();
        let mut new_tree = tree::read_tree(surface, &harness_path, &mut rejected);
        if new_tree.is_empty() {
            err = "`context/harness/` came back empty -- edit the files, do not delete them all"
                .to_string();
            continue;
        }
        if !rejected.is_empty() {
            rejected.sort();
            err = format!(
                "these files are off the editable surface and were not applied: {}. Component names must be lowercase letters, digits, `_` or `-`.",
                rejected
                    .iter()
                    .take(6)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            let _ = tree::write_tree(surface, &new_tree, &harness_path, true);
            continue;
        }
        let _triggered = tree::autotrigger(surface, &mut new_tree);
        let changed = tree::diff_summary(surface, fallback, &new_tree);
        let is_empty = |k: &str| {
            changed
                .get(k)
                .and_then(Value::as_array)
                .map(|a| a.is_empty())
                .unwrap_or(true)
        };
        let kept = is_empty("added") && is_empty("removed") && is_empty("modified");
        let validation = tree::validate(surface, &new_tree, adapter.allow_subagents(), &reserved)
            .and_then(|_| adapter.validate_tree(&new_tree))
            .and_then(|_| context::assert_tree_has_no_grader_verdicts(&new_tree));
        if let Err(e) = validation {
            err = e;
            let _ = tree::write_tree(surface, &new_tree, &harness_path, true);
            continue;
        }
        let notes = parse_tag(&risposta.text, "notes")
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| risposta.text.trim().to_string());
        return Stage {
            label: label.to_string(),
            dim: dim.to_string(),
            tree: new_tree,
            kept_base: kept,
            fell_back: false,
            error: String::new(),
            usd: spent_usd,
            attempts: spent_calls,
            cached: all_cached,
            notes,
            execution_failed: false,
        };
    }

    Stage {
        label: label.to_string(),
        dim: dim.to_string(),
        tree: fallback.clone(),
        kept_base: false,
        fell_back: true,
        error: tronca(&err, 400),
        usd: spent_usd,
        attempts: spent_calls,
        cached: all_cached,
        notes: String::new(),
        execution_failed,
    }
}

#[allow(clippy::too_many_arguments)]
fn roll(
    adapter: &mut dyn Adapter,
    ledger: &mut Ledger,
    surface: &SurfaceSpec,
    task_id: &str,
    mode: &str,
    k: usize,
    label: &str,
    tree_opt: Option<&Tree>,
    work_dir: &Path,
) -> RunView {
    let harness_dir = tree_opt.map(|t| {
        let d = work_dir.join("harnesses").join(label);
        let _ = tree::write_tree(surface, t, &d, true);
        d
    });
    let rid = run_id(mode, k, task_id, label);
    let mut rv = match adapter.execute(task_id, harness_dir.as_deref(), &rid) {
        Ok(mut v) => {
            v.label = label.to_string();
            v.run_id = rid.clone();
            v
        }
        Err(e) => RunView {
            label: label.to_string(),
            run_id: rid.clone(),
            run_dir: work_dir.join("missing"),
            ok: false,
            delivered: false,
            cost_usd: 0.0,
            wall_s: 0.0,
            error: e,
        },
    };
    if rv.ok && !rv.run_dir.exists() {
        rv.ok = false;
        rv.delivered = false;
        if rv.error.is_empty() {
            rv.error = "adapter returned a missing run directory".into();
        }
    }
    ledger.rollout(label, 0.0, false);
    rv
}

/// Execute the k shared base rollouts under the unmodified harness.
pub fn esegui_basi(
    adapter: &mut dyn Adapter,
    surface: &SurfaceSpec,
    task_id: &str,
    k: usize,
    base_tree: &Tree,
    work_dir: &Path,
) -> Vec<RunView> {
    let base_dir = work_dir.join("harnesses").join("base");
    let _ = tree::write_tree(surface, base_tree, &base_dir, true);
    let mut out = Vec::new();
    for i in 1..=k {
        let label = format!("base{i}");
        let rid = run_id("agg", k, task_id, &label);
        let mut rv = match adapter.execute(task_id, Some(&base_dir), &rid) {
            Ok(mut v) => {
                v.label = label.clone();
                v.run_id = rid.clone();
                v
            }
            Err(e) => RunView {
                label: label.clone(),
                run_id: rid.clone(),
                run_dir: work_dir.join("missing"),
                ok: false,
                delivered: false,
                cost_usd: 0.0,
                wall_s: 0.0,
                error: e,
            },
        };
        if rv.ok && !rv.run_dir.exists() {
            rv.ok = false;
            rv.delivered = false;
            if rv.error.is_empty() {
                rv.error = "adapter returned a missing run directory".into();
            }
        }
        out.push(rv);
    }
    out
}

fn decisions_of(stages: &[Stage]) -> BTreeMap<String, String> {
    stages
        .iter()
        .map(|s| {
            (
                s.label.clone(),
                if !s.notes.is_empty() {
                    s.notes.clone()
                } else {
                    s.error.clone()
                },
            )
        })
        .collect()
}

pub struct Motore<'a> {
    pub adapter: &'a mut dyn Adapter,
    pub proposer: &'a mut dyn Proposer,
    pub work_dir: &'a Path,
    pub library_dir: Option<&'a Path>,
    pub prompts: BenchPrompts,
}

impl<'a> Motore<'a> {
    pub fn parallelo(
        &mut self,
        task_id: &str,
        k: usize,
        base: &[RunView],
        base_tree: &Tree,
    ) -> Result<ModeResult, String> {
        let surface = self.adapter.surface();
        let mut ledger = Ledger::new("agg", task_id, k);
        for b in base {
            ledger.rollout(&b.label, 0.0, false);
        }
        let mut result = ModeResult {
            mode: "agg".into(),
            task_id: task_id.to_string(),
            k,
            stages: Vec::new(),
            trees: BTreeMap::new(),
            rollouts: base.iter().map(|b| (b.label.clone(), b.clone())).collect(),
            finals: Vec::new(),
            ledger: None,
            similarity: None,
            errors: Vec::new(),
        };
        let ctx_dir = self.work_dir.join("context");
        let base_dir = self.work_dir.join("harnesses").join("base");
        let _ = tree::write_tree(&surface, base_tree, &base_dir, true);
        let empty_decisions = BTreeMap::new();
        let no_pool: Vec<(String, PathBuf, Option<RunView>)> = Vec::new();

        let mut specs: Vec<(String, String, usize)> = Vec::new();
        for i in 1..=k {
            specs.push((format!("inv{i}"), "INV".into(), i));
            specs.push((format!("dom{i}"), "DOM".into(), i));
        }
        let mut stages: Vec<Stage> = Vec::new();
        for (label, dim, index) in &specs {
            let job = prompts::propose(&self.prompts, dim, &surface, k, *index, None)?;
            let st = esegui_stage(
                self.adapter,
                self.proposer,
                &surface,
                StageArgs {
                    label,
                    dim,
                    job,
                    fallback: base_tree,
                    task_id,
                    rollouts: base,
                    harness_dir: &base_dir,
                    ctx_dir: &ctx_dir,
                    library_dir: self.library_dir,
                    pool: &no_pool,
                    decisions: &empty_decisions,
                },
            );
            stages.push(st);
        }
        for st in &stages {
            ledger.session(&st.label, st.usd, st.cached, st.attempts);
        }
        for st in stages {
            result.trees.insert(st.label.clone(), st.tree.clone());
            result.stages.push(st);
        }
        for st in result.stages.clone() {
            let rv = roll(
                self.adapter,
                &mut ledger,
                &surface,
                task_id,
                "agg",
                k,
                &st.label,
                Some(&st.tree),
                self.work_dir,
            );
            result.rollouts.insert(st.label.clone(), rv);
        }

        let pool_ev: Vec<(String, PathBuf, Option<RunView>)> = result
            .stages
            .iter()
            .map(|s| {
                (
                    s.label.clone(),
                    self.work_dir.join("harnesses").join(&s.label),
                    result.rollouts.get(&s.label).cloned(),
                )
            })
            .collect();
        let decisions = decisions_of(&result.stages);

        let mut aggs: Vec<Stage> = Vec::new();
        for i in 1..=k {
            let label = format!("agg{i}");
            let job = prompts::aggregate(&self.prompts, &surface, k, i);
            let st = esegui_stage(
                self.adapter,
                self.proposer,
                &surface,
                StageArgs {
                    label: &label,
                    dim: "AGG",
                    job,
                    fallback: base_tree,
                    task_id,
                    rollouts: base,
                    harness_dir: &base_dir,
                    ctx_dir: &ctx_dir,
                    library_dir: self.library_dir,
                    pool: &pool_ev,
                    decisions: &decisions,
                },
            );
            aggs.push(st);
        }
        for st in &aggs {
            ledger.session(&st.label, st.usd, st.cached, st.attempts);
        }
        for st in aggs {
            result.trees.insert(st.label.clone(), st.tree.clone());
            result.finals.push(st.label.clone());
            result.stages.push(st);
        }
        for i in 1..=k {
            let label = format!("agg{i}");
            let tree_opt = result.trees.get(&label).cloned();
            let rv = roll(
                self.adapter,
                &mut ledger,
                &surface,
                task_id,
                "agg",
                k,
                &label,
                tree_opt.as_ref(),
                self.work_dir,
            );
            result.rollouts.insert(label, rv);
        }

        let agg_trees: BTreeMap<String, Tree> = (1..=k)
            .filter_map(|i| {
                let l = format!("agg{i}");
                result.trees.get(&l).map(|t| (l, t.clone()))
            })
            .collect();
        result.similarity = Some(tree::diversity(&agg_trees));
        ledger.assert_identity()?;
        result.ledger = Some(ledger);
        Ok(result)
    }

    pub fn sequenziale(
        &mut self,
        task_id: &str,
        k: usize,
        base: &[RunView],
        base_tree: &Tree,
    ) -> Result<ModeResult, String> {
        let surface = self.adapter.surface();
        let mut ledger = Ledger::new("seq", task_id, k);
        for b in base {
            ledger.rollout(&b.label, 0.0, false);
        }
        let mut result = ModeResult {
            mode: "seq".into(),
            task_id: task_id.to_string(),
            k,
            stages: Vec::new(),
            trees: BTreeMap::new(),
            rollouts: base.iter().map(|b| (b.label.clone(), b.clone())).collect(),
            finals: Vec::new(),
            ledger: None,
            similarity: None,
            errors: Vec::new(),
        };
        let ctx_dir = self.work_dir.join("context");
        let mut current_harness = base_tree.clone();
        let mut history: Vec<(String, PathBuf, Option<RunView>)> = Vec::new();

        for t in 1..=k {
            let current_label = if t > 1 {
                format!("c{}", t - 1)
            } else {
                "base".to_string()
            };
            let current_dir = self.work_dir.join("harnesses").join(&current_label);
            let _ = tree::write_tree(&surface, &current_harness, &current_dir, true);
            let decisions_pre = decisions_of(&result.stages);
            let round_t = if k > 1 { Some(t) } else { None };
            let mut specs = vec![
                (format!("inv{t}"), "INV".to_string()),
                (format!("dom{t}"), "DOM".to_string()),
            ];
            let mut round_stages: Vec<Stage> = Vec::new();
            for (label, dim) in specs.drain(..) {
                let job = prompts::propose(&self.prompts, &dim, &surface, k, t, round_t)?;
                let st = esegui_stage(
                    self.adapter,
                    self.proposer,
                    &surface,
                    StageArgs {
                        label: &label,
                        dim: &dim,
                        job,
                        fallback: &current_harness,
                        task_id,
                        rollouts: base,
                        harness_dir: &current_dir,
                        ctx_dir: &ctx_dir,
                        library_dir: self.library_dir,
                        pool: &history,
                        decisions: &decisions_pre,
                    },
                );
                round_stages.push(st);
            }
            for st in &round_stages {
                ledger.session(&st.label, st.usd, st.cached, st.attempts);
            }
            for st in round_stages {
                result.trees.insert(st.label.clone(), st.tree.clone());
                result.stages.push(st);
            }
            let n_stages_now = result.stages.len();
            let da_rigiocare = n_stages_now.saturating_sub(2);
            for idx in da_rigiocare..result.stages.len() {
                let label = result.stages[idx].label.clone();
                let tree = result.stages[idx].tree.clone();
                let rv = roll(
                    self.adapter,
                    &mut ledger,
                    &surface,
                    task_id,
                    "seq",
                    k,
                    &label,
                    Some(&tree),
                    self.work_dir,
                );
                result.rollouts.insert(label, rv);
            }
            let mut round_pool = history.clone();
            for st in &result.stages[n_stages_now.saturating_sub(2)..] {
                round_pool.push((
                    st.label.clone(),
                    self.work_dir.join("harnesses").join(&st.label),
                    result.rollouts.get(&st.label).cloned(),
                ));
            }
            let ck = format!("c{t}");
            let comp_job = if k == 1 {
                prompts::aggregate(&self.prompts, &surface, 1, 1)
            } else {
                prompts::compose_round(&self.prompts, &surface, t, k)
            };
            let decisions_all = decisions_of(&result.stages);
            let comp = esegui_stage(
                self.adapter,
                self.proposer,
                &surface,
                StageArgs {
                    label: &ck,
                    dim: "COMPOSE",
                    job: comp_job,
                    fallback: &current_harness,
                    task_id,
                    rollouts: base,
                    harness_dir: &current_dir,
                    ctx_dir: &ctx_dir,
                    library_dir: self.library_dir,
                    pool: &round_pool,
                    decisions: &decisions_all,
                },
            );
            ledger.session(&comp.label, comp.usd, comp.cached, comp.attempts);
            result.trees.insert(ck.clone(), comp.tree.clone());
            let comp_tree = comp.tree.clone();
            result.stages.push(comp);
            let rv = roll(
                self.adapter,
                &mut ledger,
                &surface,
                task_id,
                "seq",
                k,
                &ck,
                Some(&comp_tree),
                self.work_dir,
            );
            result.rollouts.insert(ck.clone(), rv.clone());
            round_pool.push((
                ck.clone(),
                self.work_dir.join("harnesses").join(&ck),
                Some(rv),
            ));
            history = round_pool;
            current_harness = comp_tree;
        }
        result.finals = (1..=k).map(|t| format!("c{t}")).collect();
        ledger.assert_identity()?;
        result.ledger = Some(ledger);
        Ok(result)
    }

    pub fn esegui(
        &mut self,
        mode: &str,
        task_id: &str,
        k: usize,
        base: &[RunView],
        base_tree: &Tree,
    ) -> Result<ModeResult, String> {
        match mode {
            "agg" => self.parallelo(task_id, k, base, base_tree),
            "seq" => self.sequenziale(task_id, k, base, base_tree),
            other => Err(format!(
                "unknown mode {other:?}; the method has exactly two: 'agg' (parallel) and 'seq' (sequential)"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness2::tree::SurfaceSpec;
    use std::sync::{Arc, Mutex};

    struct FakeAdapter {
        #[allow(dead_code)]
        base_tree: Tree,
        executions: Arc<Mutex<Vec<String>>>,
    }

    impl Adapter for FakeAdapter {
        fn surface(&self) -> SurfaceSpec {
            SurfaceSpec::opencode()
        }
        fn task_prompt(&self, _task_id: &str) -> String {
            "Sum every signed amount in ledger.csv. Return Total: with two decimal places.".into()
        }
        fn validate_tree(&self, tree: &Tree) -> Result<(), String> {
            if !tree.contains_key("scripts/summarize.py") {
                return Err("The local executor requires scripts/summarize.py".into());
            }
            Ok(())
        }
        fn execute(
            &mut self,
            _task_id: &str,
            harness_dir: Option<&Path>,
            run_id: &str,
        ) -> Result<RunView, String> {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let dir = std::env::temp_dir().join("h2-test-exec").join(format!(
                "{}-{}-{}",
                std::process::id(),
                run_id.replace('/', "_"),
                n
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let script = harness_dir
                .map(|h| h.join("scripts/summarize.py"))
                .filter(|p| p.is_file())
                .unwrap_or_else(|| PathBuf::from("/nonexistent"));
            let body = std::fs::read_to_string(&script).unwrap_or_default();
            let out = if body.contains("if amount > 0") {
                "Total: 100.00"
            } else {
                "Total: 80.15"
            };
            std::fs::write(dir.join("answer.txt"), out).map_err(|e| e.to_string())?;
            std::fs::write(
                dir.join("trajectory.md"),
                format!("[ACTION] Run scripts/summarize.py\n[OBSERVATION]\n{out}\n"),
            )
            .map_err(|e| e.to_string())?;
            self.executions
                .lock()
                .map(|mut v| v.push(run_id.to_string()))
                .ok();
            Ok(RunView {
                label: String::new(),
                run_id: String::new(),
                run_dir: dir,
                ok: true,
                delivered: true,
                cost_usd: 0.0,
                wall_s: 0.0,
                error: String::new(),
            })
        }
        fn trajectory(&self, run_dir: &Path) -> Result<String, String> {
            std::fs::read_to_string(run_dir.join("trajectory.md")).map_err(|e| e.to_string())
        }
        fn deliverable_text(&self, run_dir: &Path) -> Result<String, String> {
            std::fs::read_to_string(run_dir.join("answer.txt")).map_err(|e| e.to_string())
        }
    }

    struct FakeProposer {
        mode: String,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl Proposer for FakeProposer {
        fn call(&mut self, r: &Proposta) -> Result<Risposta, String> {
            self.calls
                .lock()
                .map(|mut v| v.push(r.label.to_string()))
                .ok();
            match self.mode.as_str() {
                "edit" => {
                    let p = r.workspace.join("harness/scripts/summarize.py");
                    let body = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
                    std::fs::write(&p, body.replace(" if amount > 0", ""))
                        .map_err(|e| e.to_string())?;
                    Ok(Risposta::semplice(
                        "<notes>Keep signed amounts: base omitted credits.</notes>",
                    ))
                }
                "keep" => Ok(Risposta::semplice("kept")),
                "reject_once" => {
                    let p = r.workspace.join("harness/scripts/summarize.py");
                    let _ = std::fs::remove_file(&p);
                    Ok(Risposta::semplice("removed the script"))
                }
                "offsurface" => {
                    std::fs::write(r.workspace.join("harness/README.md"), "nope")
                        .map_err(|e| e.to_string())?;
                    Ok(Risposta::semplice("added readme"))
                }
                "error" => Err("proposer down".into()),
                _ => Ok(Risposta::semplice("kept")),
            }
        }
    }

    fn base_tree() -> Tree {
        let mut t = Tree::new();
        t.insert("systemprompt.md".into(), "Reconcile.\n".into());
        t.insert("guardrails.md".into(), String::new());
        t.insert("LongTermMEMORY.md".into(), String::new());
        t.insert("tool_descriptions/tool_guidance.md".into(), String::new());
        t.insert(
            "scripts/summarize.py".into(),
            "with open('ledger.csv') as source:\n    amounts = [l for l in source]\ntotal = sum((a for a in amounts if amount > 0), 0)\nprint(total)\n".into(),
        );
        t
    }

    fn prepare() -> (tempfile::TempDir, SurfaceSpec, Tree, Vec<RunView>) {
        let dir = tempfile::tempdir().unwrap();
        let surface = SurfaceSpec::opencode();
        let base = base_tree();
        let mut adapter = FakeAdapter {
            base_tree: base.clone(),
            executions: Arc::new(Mutex::new(Vec::new())),
        };
        let base_runs = esegui_basi(&mut adapter, &surface, "ledger-1", 1, &base, dir.path());
        (dir, surface, base, base_runs)
    }

    #[test]
    fn parallel_k1_runs_four_rollouts_and_three_stages() {
        let (dir, surface, base, base_runs) = prepare();
        assert_eq!(base_runs.len(), 1);
        let mut adapter = FakeAdapter {
            base_tree: base.clone(),
            executions: Arc::new(Mutex::new(Vec::new())),
        };
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut prop = FakeProposer {
            mode: "edit".into(),
            calls: calls.clone(),
        };
        let mut motore = Motore {
            adapter: &mut adapter,
            proposer: &mut prop,
            work_dir: dir.path(),
            library_dir: None,
            prompts: BenchPrompts::new("reconcile signed amounts in a transaction ledger"),
        };
        let res = motore.parallelo("ledger-1", 1, &base_runs, &base).unwrap();
        assert!(res.ok());
        assert_eq!(res.finals, vec!["agg1"]);
        let labels: Vec<&str> = res.stages.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels, vec!["inv1", "dom1", "agg1"]);
        let ledger = res.ledger.as_ref().unwrap();
        assert_eq!(ledger.r(), 4);
        assert_eq!(ledger.p(), 3);
        assert_eq!(
            ledger.labels("rollout"),
            vec!["base1", "inv1", "dom1", "agg1"]
        );
        assert_eq!(ledger.labels("session"), vec!["inv1", "dom1", "agg1"]);
        assert_eq!(res.rollouts.len(), 4);
        assert_eq!(res.rollouts["agg1"].run_id, "agg1/ledger-1/agg1");
        let inv = &res.stages[0];
        assert!(!inv.fell_back);
        assert!(!inv.kept_base);
        assert!(res.similarity.is_some());
        assert!(calls.lock().unwrap().contains(&"inv1".to_string()));
        // the evidence tree exists for each stage and includes the harness/rollout layout
        let ctx = dir.path().join("context/inv1");
        assert!(ctx.join("task.md").is_file());
        assert!(ctx.join("rollouts/base1.md").is_file());
        assert!(ctx.join("harness/scripts/summarize.py").is_file());
        assert!(
            dir.path()
                .join("context/agg1/pool/inv1/harness.diff")
                .is_file()
        );
        assert!(surface.name == "opencode");
        let v = res.to_value();
        assert_eq!(v["ok"], json!(true));
        assert_eq!(v["ledger"]["R"], json!(4));
        assert_eq!(v["ledger"]["P"], json!(3));
    }

    #[test]
    fn invalid_proposal_retries_once_then_falls_back() {
        let (dir, _surface, base, base_runs) = prepare();
        let mut adapter = FakeAdapter {
            base_tree: base.clone(),
            executions: Arc::new(Mutex::new(Vec::new())),
        };
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut prop = FakeProposer {
            mode: "reject_once".into(),
            calls: calls.clone(),
        };
        let mut motore = Motore {
            adapter: &mut adapter,
            proposer: &mut prop,
            work_dir: dir.path(),
            library_dir: None,
            prompts: BenchPrompts::new("sum a ledger"),
        };
        let res = motore.parallelo("ledger-1", 1, &base_runs, &base).unwrap();
        let inv = &res.stages[0];
        assert!(inv.fell_back);
        assert!(inv.error.contains("scripts/summarize.py"), "{}", inv.error);
        assert_eq!(inv.attempts, 2);
        assert_eq!(inv.tree, base);
        assert!(res.fell_back().contains(&"inv1".to_string()));
        assert_eq!(
            calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| *c == "inv1")
                .count(),
            2
        );
        let ledger = res.ledger.as_ref().unwrap();
        assert_eq!(ledger.r(), 4);
        assert_eq!(ledger.p(), 3);
    }

    #[test]
    fn offsurface_file_is_rejected_and_retry_sees_rejection() {
        let (dir, _surface, base, base_runs) = prepare();
        let mut adapter = FakeAdapter {
            base_tree: base.clone(),
            executions: Arc::new(Mutex::new(Vec::new())),
        };
        struct RejectThenKeep {
            tried: BTreeMap<String, usize>,
        }
        impl Proposer for RejectThenKeep {
            fn call(&mut self, r: &Proposta) -> Result<Risposta, String> {
                let n = self.tried.entry(r.label.to_string()).or_insert(0);
                *n += 1;
                let readme = r.workspace.join("harness/README.md");
                if *n == 1 {
                    std::fs::write(&readme, "nope").map_err(|e| e.to_string())?;
                } else {
                    let _ = std::fs::remove_file(&readme);
                }
                Ok(Risposta::semplice("ok"))
            }
        }
        let mut prop = RejectThenKeep {
            tried: BTreeMap::new(),
        };
        let mut motore = Motore {
            adapter: &mut adapter,
            proposer: &mut prop,
            work_dir: dir.path(),
            library_dir: None,
            prompts: BenchPrompts::new("sum a ledger"),
        };
        let res = motore.parallelo("ledger-1", 1, &base_runs, &base).unwrap();
        let inv = &res.stages[0];
        assert!(!inv.fell_back);
        assert!(inv.kept_base);
        assert_eq!(inv.attempts, 2);
    }

    #[test]
    fn proposer_error_is_recorded_and_execution_failed() {
        let (dir, _surface, base, base_runs) = prepare();
        let mut adapter = FakeAdapter {
            base_tree: base.clone(),
            executions: Arc::new(Mutex::new(Vec::new())),
        };
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut prop = FakeProposer {
            mode: "error".into(),
            calls,
        };
        let mut motore = Motore {
            adapter: &mut adapter,
            proposer: &mut prop,
            work_dir: dir.path(),
            library_dir: None,
            prompts: BenchPrompts::new("sum a ledger"),
        };
        let res = motore.parallelo("ledger-1", 1, &base_runs, &base).unwrap();
        assert!(res.stages[0].execution_failed);
        assert!(res.stages[0].error.contains("proposer down"));
        assert!(!res.ok());
        assert_eq!(res.to_value()["errors"], json!([]));
    }

    #[test]
    fn sequential_k2_records_8_rollouts_and_6_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let surface = SurfaceSpec::opencode();
        let base = base_tree();
        let k = 2;
        let mut adapter = FakeAdapter {
            base_tree: base.clone(),
            executions: Arc::new(Mutex::new(Vec::new())),
        };
        let base_runs = esegui_basi(&mut adapter, &surface, "ledger-2", k, &base, dir.path());
        let mut adapter = FakeAdapter {
            base_tree: base.clone(),
            executions: Arc::new(Mutex::new(Vec::new())),
        };
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut prop = FakeProposer {
            mode: "edit".into(),
            calls,
        };
        let mut motore = Motore {
            adapter: &mut adapter,
            proposer: &mut prop,
            work_dir: dir.path(),
            library_dir: None,
            prompts: BenchPrompts::new("sum a ledger"),
        };
        let res = motore
            .sequenziale("ledger-2", k, &base_runs, &base)
            .unwrap();
        assert!(res.ok());
        assert_eq!(res.finals, vec!["c1", "c2"]);
        let labels: Vec<&str> = res.stages.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels, vec!["inv1", "dom1", "c1", "inv2", "dom2", "c2"]);
        let ledger = res.ledger.as_ref().unwrap();
        assert_eq!(ledger.r(), 8);
        assert_eq!(ledger.p(), 6);
        assert_eq!(res.rollouts.len(), 8);
        assert_eq!(
            ledger.labels("rollout"),
            vec!["base1", "base2", "inv1", "dom1", "c1", "inv2", "dom2", "c2"]
        );
        // round 2 evidence includes the earlier pool entries
        assert!(dir.path().join("context/inv2/pool/c1/harness").is_dir());
        // final checkpoint carries the edit from round 1
        let c2 = res.trees.get("c2").unwrap();
        assert!(!c2["scripts/summarize.py"].contains("if amount > 0"));
        assert!(motore.esegui("other", "t", 1, &base_runs, &base).is_err());
    }

    #[test]
    fn malformed_mode_and_empty_evidence_stage() {
        let (dir, _surface, base, base_runs) = prepare();
        struct BrokenAdapter {
            #[allow(dead_code)]
            base: Tree,
        }
        impl Adapter for BrokenAdapter {
            fn surface(&self) -> SurfaceSpec {
                SurfaceSpec::opencode()
            }
            fn task_prompt(&self, _t: &str) -> String {
                "p".into()
            }
            fn execute(
                &mut self,
                _t: &str,
                _h: Option<&Path>,
                _r: &str,
            ) -> Result<RunView, String> {
                Err("unreachable".into())
            }
            fn trajectory(&self, _run_dir: &Path) -> Result<String, String> {
                Err("no trajectory".into())
            }
            fn deliverable_text(&self, _run_dir: &Path) -> Result<String, String> {
                Err("no deliverable".into())
            }
        }
        let mut adapter = BrokenAdapter { base: base.clone() };
        let mut prop = FakeProposer {
            mode: "keep".into(),
            calls: Arc::new(Mutex::new(Vec::new())),
        };
        let mut motore = Motore {
            adapter: &mut adapter,
            proposer: &mut prop,
            work_dir: dir.path(),
            library_dir: None,
            prompts: BenchPrompts::new("p"),
        };
        let res = motore.parallelo("t", 1, &base_runs, &base).unwrap();
        let inv = &res.stages[0];
        assert!(inv.fell_back);
        assert!(
            inv.error.contains("could not build evidence"),
            "{}",
            inv.error
        );
        assert_eq!(inv.attempts, 0);
    }
}
