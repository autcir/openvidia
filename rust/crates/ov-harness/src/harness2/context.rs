// SPDX-License-Identifier: Apache-2.0
// Ported from Harness² (Google Research), https://github.com/google-research/harness2
// commit 6868817518876de8fd170c6a8354daca273b6191, Copyright Google LLC, Apache-2.0.
//! The evidence tree an agentic proposer reads. Evidence is served as files and the prompt
//! is a short pointer, so nothing is truncated to fit a prompt. Includes the two tripwires
//! (answer-key paths and grader verdicts) that guard the adapter read boundary.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::harness2::tree::{self, SurfaceSpec, Tree};

pub const GRADER_VERDICT_MARKERS: [&str; 7] = [
    "deterministic_eval_summary",
    "deterministic_eval_result",
    "judge_scope_and_deterministic_status",
    "Judge findings on the rendered result",
    "\"passed_count\"",
    "\"pass_rate\"",
    "\"test_pass_rate\"",
];

const MARKER_SCAN_SUFFIXES: [&str; 18] = [
    ".md", ".txt", ".json", ".csv", ".tsv", ".yaml", ".yml", ".html", ".htm", ".log", ".py", ".js",
    ".sh", ".xml", ".ini", ".toml", ".patch", ".diff",
];

fn suffisso_scansionabile(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    if MARKER_SCAN_SUFFIXES.iter().any(|s| lower.ends_with(s)) {
        return true;
    }
    !lower.rsplit('/').next().unwrap_or(&lower).contains('.')
}

/// Minimal glob matcher supporting `*` and `?` (fnmatch basics).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    fn go(p: &[char], t: &[char]) -> bool {
        match (p.first(), t.first()) {
            (None, None) => true,
            (Some('*'), _) => {
                let rest = &p[1..];
                for i in 0..=t.len() {
                    if go(rest, &t[i..]) {
                        return true;
                    }
                }
                false
            }
            (Some('?'), Some(_)) => go(&p[1..], &t[1..]),
            (Some(a), Some(b)) if a == b => go(&p[1..], &t[1..]),
            _ => false,
        }
    }
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    go(&p, &t)
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if entry.file_name() == "__pycache__" {
                continue;
            }
            collect(root, &path, out);
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push((rel.to_string_lossy().replace('\\', "/"), path));
        }
    }
}

/// Reject benchmark-declared answer-key paths before a context reaches a model.
pub fn assert_no_leak_paths(root: &Path, patterns: &[String]) -> Result<(), String> {
    if patterns.is_empty() || !root.is_dir() {
        return Ok(());
    }
    let mut hits: Vec<String> = Vec::new();
    let mut files = Vec::new();
    collect(root, root, &mut files);
    for (rel, _) in files {
        for pattern in patterns {
            let pat = pattern.trim_start_matches("./");
            if glob_match(pat, &rel) || glob_match(&format!("*/{pat}"), &rel) {
                hits.push(rel.clone());
                break;
            }
        }
    }
    if !hits.is_empty() {
        hits.sort();
        hits.dedup();
        return Err(format!(
            "answer-key path(s) would enter model context: {}",
            hits.iter().take(8).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(())
}

/// Refuse a context tree containing the grader's own output, by file name and by content.
pub fn assert_no_grader_verdicts(root: &Path) -> Result<(), String> {
    if !root.is_dir() {
        return Ok(());
    }
    let mut files = Vec::new();
    collect(root, root, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for (rel, path) in files {
        for m in GRADER_VERDICT_MARKERS {
            if rel.contains(m) {
                return Err(format!(
                    "grader verdict would enter model context: {rel:?} matched marker {m:?} in its NAME"
                ));
            }
        }
        if !suffisso_scansionabile(&rel) {
            continue;
        }
        let Ok(body) = std::fs::read_to_string(&path) else {
            continue;
        };
        for m in GRADER_VERDICT_MARKERS {
            if let Some(where_) = body.find(m) {
                let start = body[..where_]
                    .char_indices()
                    .rev()
                    .take(60)
                    .last()
                    .map(|(i, _)| i)
                    .unwrap_or(where_);
                let fine = (where_ + m.len() + 120).min(body.len());
                let excerpt = &body[start
                    ..body
                        .char_indices()
                        .map(|(i, _)| i)
                        .find(|i| *i >= fine)
                        .unwrap_or(body.len())];
                return Err(format!(
                    "grader verdict would enter model context: {rel:?} contains marker {m:?} at offset {where_} ({excerpt:?})"
                ));
            }
        }
    }
    Ok(())
}

/// The same tripwire on an agent-authored harness tree (rel -> body).
pub fn assert_tree_has_no_grader_verdicts(tree: &Tree) -> Result<(), String> {
    for (rel, body) in tree {
        for m in GRADER_VERDICT_MARKERS {
            if rel.contains(m) {
                return Err(format!(
                    "harness file {rel:?} has grader-verdict marker {m:?} in its NAME"
                ));
            }
        }
        if !suffisso_scansionabile(rel) {
            continue;
        }
        for m in GRADER_VERDICT_MARKERS {
            if let Some(where_) = body.find(m) {
                return Err(format!(
                    "harness file {rel:?} contains grader-verdict marker {m:?} at offset {where_}; remove or rename that string"
                ));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct ContextTree {
    pub root: PathBuf,
    pub task_id: String,
    pub rollouts: Vec<String>,
    pub deliverables: Vec<String>,
    pub harness_files: usize,
    pub library: bool,
    pub pool: Vec<String>,
    pub failed: Vec<String>,
    pub deliverables_mode: String,
    pub source_files: usize,
    pub decisions: usize,
}

impl ContextTree {
    /// The evidence-layout listing that goes in the mission; only mentions what exists.
    pub fn layout(&self) -> String {
        let mut lines =
            vec!["context/task.md                  the task as the agent received it".to_string()];
        if self.source_files > 0 {
            lines.push("context/source/                 task source materials".into());
        }
        if self.decisions > 0 {
            lines.push(
                "context/decisions/              earlier edits and composition decisions".into(),
            );
        }
        if !self.rollouts.is_empty() {
            let names: Vec<String> = self
                .rollouts
                .iter()
                .take(6)
                .map(|r| format!("{r}.md"))
                .collect();
            let more = if self.rollouts.len() > 6 {
                format!(" (+{} more)", self.rollouts.len() - 6)
            } else {
                String::new()
            };
            lines.push(format!(
                "context/rollouts/               FULL trajectories: {}{more}",
                names.join(", ")
            ));
        }
        if !self.deliverables.is_empty() {
            if self.deliverables_mode == "names" {
                lines.push("context/deliverables/<label>/    INDEX.md lists WHICH files each rollout produced -- names only.".into());
            } else {
                lines.push("context/deliverables/<label>/    the files each rollout produced, one per artifact (browse INDEX.md for the set)".into());
            }
        }
        if self.harness_files > 0 {
            lines.push(format!(
                "context/harness/                the harness you are editing ({} files)",
                self.harness_files
            ));
        }
        if !self.pool.is_empty() {
            lines.push(format!(
                "context/pool/                   {} candidates, each with its harness and its rollout",
                self.pool.len()
            ));
        }
        if self.library {
            lines.push("context/library/                earlier tasks in this area -- browse INDEX.md first, then open what looks relevant".into());
        }
        lines.join("\n")
    }
}

pub struct EvidenzaInput<'a> {
    pub task_id: &'a str,
    pub task_prompt: &'a str,
    pub rollouts: &'a [(String, String)],
    pub deliverables: &'a [(String, String)],
    pub harness_dir: Option<&'a Path>,
    pub library_dir: Option<&'a Path>,
    pub pool: &'a [(String, PathBuf, Option<String>, Option<String>)],
    pub decisions: &'a BTreeMap<String, String>,
    pub leak_globs: &'a [String],
    pub deliverables_names_only: bool,
    pub surface: &'a SurfaceSpec,
    pub source_dir: Option<&'a Path>,
}

fn copy_tree(src: &Path, dst: &Path) -> Result<usize, String> {
    let mut files = Vec::new();
    collect(src, src, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut n = 0usize;
    for (rel, path) in files {
        if rel.ends_with(".pyc") {
            continue;
        }
        let target = dst.join(&rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::copy(&path, &target).map_err(|e| e.to_string())?;
        n += 1;
    }
    Ok(n)
}

fn simple_unified_diff(before: &Tree, after: &Tree, label: &str) -> String {
    let mut out = String::new();
    let mut keys: Vec<&String> = before.keys().chain(after.keys()).collect();
    keys.sort();
    keys.dedup();
    for name in keys {
        let a = before.get(name).cloned().unwrap_or_default();
        let b = after.get(name).cloned().unwrap_or_default();
        if a == b {
            continue;
        }
        out.push_str(&format!("--- current/{name}\n+++ {label}/{name}\n"));
        let a_lines: Vec<&str> = a.lines().collect();
        let b_lines: Vec<&str> = b.lines().collect();
        for line in &a_lines {
            if !b_lines.contains(line) {
                out.push_str(&format!("-{line}\n"));
            }
        }
        for line in &b_lines {
            if !a_lines.contains(line) {
                out.push_str(&format!("+{line}\n"));
            }
        }
    }
    out
}

/// Write the evidence tree; return what landed, so the mission describes only that.
pub fn build(dest: &Path, input: &EvidenzaInput) -> Result<ContextTree, String> {
    if dest.exists() {
        std::fs::remove_dir_all(dest).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;

    std::fs::write(dest.join("task.md"), input.task_prompt).map_err(|e| e.to_string())?;

    let mut source_files = 0usize;
    if let Some(src) = input.source_dir
        && src.is_dir()
    {
        let mut files = Vec::new();
        collect(src, src, &mut files);
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let mut copiati: Vec<(String, PathBuf)> = Vec::new();
        for (rel, path) in files {
            let bloccato = input.leak_globs.iter().any(|g| {
                let pat = g.trim_start_matches("./");
                glob_match(pat, &rel) || glob_match(&format!("*/{pat}"), &rel)
            });
            if bloccato {
                continue;
            }
            let target = dest.join("source").join(&rel);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::copy(&path, &target).map_err(|e| e.to_string())?;
            copiati.push((rel, path));
            source_files += 1;
        }
        let _ = copiati;
        if source_files > 0 {
            assert_no_leak_paths(&dest.join("source"), input.leak_globs)?;
        }
    }

    if !input.decisions.is_empty() {
        let ddir = dest.join("decisions");
        std::fs::create_dir_all(&ddir).map_err(|e| e.to_string())?;
        for (label, notes) in input.decisions {
            let body = if notes.is_empty() {
                "No decision notes returned."
            } else {
                notes.as_str()
            };
            std::fs::write(ddir.join(format!("{label}.md")), body).map_err(|e| e.to_string())?;
        }
    }

    let mut got_r: Vec<String> = Vec::new();
    let mut got_d: Vec<String> = Vec::new();
    let mut failed_r: Vec<String> = Vec::new();
    if !input.rollouts.is_empty() {
        let rdir = dest.join("rollouts");
        let ddir = dest.join("deliverables");
        std::fs::create_dir_all(&rdir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&ddir).map_err(|e| e.to_string())?;
        for (label, body) in input.rollouts {
            let fallire = body.starts_with("(trajectory unavailable");
            std::fs::write(rdir.join(format!("{label}.md")), body).map_err(|e| e.to_string())?;
            if fallire {
                failed_r.push(format!("{label}: unavailable"));
            } else {
                got_r.push(label.clone());
            }
            got_d.push(label.clone());
        }
        for (label, body) in input.deliverables {
            if input.deliverables_names_only {
                let dir = ddir.join(label);
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let names: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
                let mut text = format!("# {label} produced {} file(s)\n\n", names.len());
                for n in &names {
                    text.push_str(&format!("- `{n}`\n"));
                }
                text.push_str("\nCONTENTS ARE WITHHELD ON THIS PATH, DELIBERATELY.\n");
                std::fs::write(dir.join("INDEX.md"), text).map_err(|e| e.to_string())?;
            } else {
                let safe = if label.contains('/') {
                    label.replace('/', "__")
                } else {
                    label.clone()
                };
                std::fs::write(
                    ddir.join(format!("{safe}.md")),
                    if body.is_empty() {
                        "(no deliverable produced)"
                    } else {
                        body.as_str()
                    },
                )
                .map_err(|e| e.to_string())?;
            }
        }
    }

    let mut n_h = 0usize;
    if let Some(hdir) = input.harness_dir
        && hdir.is_dir()
    {
        assert_no_leak_paths(hdir, input.leak_globs)?;
        n_h = copy_tree(hdir, &dest.join("harness"))?;
    }

    let mut got_p: Vec<String> = Vec::new();
    for (label, cand_dir, roll, produced) in input.pool {
        let d = dest.join("pool").join(label);
        std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
        if cand_dir.is_dir() {
            assert_no_leak_paths(cand_dir, input.leak_globs)?;
            copy_tree(cand_dir, &d.join("harness"))?;
            let reference = tree::read_tree(input.surface, &dest.join("harness"), &mut Vec::new());
            let candidate = tree::read_tree(input.surface, cand_dir, &mut Vec::new());
            let diff = simple_unified_diff(&reference, &candidate, label);
            std::fs::write(d.join("harness.diff"), diff).map_err(|e| e.to_string())?;
        }
        if let Some(roll) = roll {
            std::fs::write(d.join("rollout.md"), roll).map_err(|e| e.to_string())?;
            let prod = produced
                .clone()
                .unwrap_or_else(|| "(nothing produced)".into());
            std::fs::write(d.join("produced.md"), prod).map_err(|e| e.to_string())?;
        }
        got_p.push(label.clone());
    }

    let mut lib = false;
    if let Some(ldir) = input.library_dir
        && ldir.is_dir()
        && std::fs::read_dir(ldir)
            .map(|mut i| i.next().is_some())
            .unwrap_or(false)
    {
        assert_no_leak_paths(ldir, input.leak_globs)?;
        copy_tree(ldir, &dest.join("library"))?;
        lib = true;
    }

    assert_no_leak_paths(dest, input.leak_globs)?;
    assert_no_grader_verdicts(dest)?;

    if !input.rollouts.is_empty() && got_r.is_empty() {
        return Err(format!(
            "no trajectory could be rendered for ANY rollout: {}",
            failed_r
                .iter()
                .take(4)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }

    Ok(ContextTree {
        root: dest.to_path_buf(),
        task_id: input.task_id.to_string(),
        rollouts: got_r,
        deliverables: got_d,
        harness_files: n_h,
        library: lib,
        pool: got_p,
        failed: failed_r,
        deliverables_mode: if input.deliverables_names_only {
            "names".into()
        } else {
            "contents".into()
        },
        source_files,
        decisions: input.decisions.len(),
    })
}

/// The short pointer to the evidence on disk: the job, where the evidence is, and the
/// instruction to open it.
pub fn mission(tree: &ContextTree, job: &str) -> String {
    [
        job.trim(),
        "",
        "# YOUR EVIDENCE",
        "",
        "It is on disk, in `context/`. Read it -- do not answer from this message alone.",
        "",
        &tree.layout(),
        "",
        "Every trajectory EVENT is present: the trajectory was not clipped to fit this mission.",
        "",
        "Read `task.md` and the current harness first. Inventory every available rollout or candidate and inspect each at least once before deciding. Cite the specific trajectory moment behind every change; one you cannot trace to a moment is speculation.",
    ]
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grader_verdicts_are_refused_by_name_and_content() {
        let dir = tempfile::tempdir().unwrap();
        let mut tree = Tree::new();
        tree.insert("systemprompt.md".into(), "clean".into());
        assert!(assert_tree_has_no_grader_verdicts(&tree).is_ok());
        tree.insert("guardrails.md".into(), "\"passed_count\" goes here".into());
        let err = assert_tree_has_no_grader_verdicts(&tree).unwrap_err();
        assert!(err.contains("passed_count"), "{err}");

        let bad = dir.path().join("has deterministic_eval_summary in it.md");
        std::fs::write(&bad, "text").unwrap();
        let err = assert_no_grader_verdicts(dir.path()).unwrap_err();
        assert!(err.contains("NAME"), "{err}");
    }

    #[test]
    fn leak_globs_and_glob_matching() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/reference_answer.txt"), "x").unwrap();
        let err = assert_no_leak_paths(dir.path(), &["reference_answer.txt".into()]).unwrap_err();
        assert!(err.contains("reference_answer.txt"), "{err}");
        assert!(assert_no_leak_paths(dir.path(), &["other.txt".into()]).is_ok());
        assert!(glob_match("*.md", "a.md"));
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("*.md", "a.py"));
    }

    #[test]
    fn build_context_and_layout() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("base");
        let surface = SurfaceSpec::opencode();
        let mut tree = Tree::new();
        tree.insert("systemprompt.md".into(), "rules".into());
        tree::write_tree(&surface, &tree, &base, false).unwrap();

        let rollouts = vec![("base-1".to_string(), "[ACTION] done".to_string())];
        let deliverables = vec![("base-1".to_string(), "Total: 10.00".to_string())];
        let decisions = BTreeMap::new();
        let pool = vec![(
            "inv1".to_string(),
            base.clone(),
            Some("[ACTION] probe".to_string()),
            Some("Total: 10.00".to_string()),
        )];
        let dest = dir.path().join("context");
        let ctx = build(
            &dest,
            &EvidenzaInput {
                task_id: "t1",
                task_prompt: "Do the work",
                rollouts: &rollouts,
                deliverables: &deliverables,
                harness_dir: Some(&base),
                library_dir: None,
                pool: &pool,
                decisions: &decisions,
                leak_globs: &[],
                deliverables_names_only: false,
                surface: &surface,
                source_dir: None,
            },
        )
        .unwrap();
        assert_eq!(ctx.rollouts, vec!["base-1"]);
        assert_eq!(ctx.harness_files, 4);
        assert_eq!(ctx.pool, vec!["inv1"]);
        assert!(dest.join("pool/inv1/harness.diff").is_file());
        let layout = ctx.layout();
        assert!(layout.contains("context/rollouts/"));
        assert!(layout.contains("context/harness/"));
        assert!(layout.contains("1 candidates"));
        let m = mission(&ctx, "Adapt the harness");
        assert!(m.starts_with("Adapt the harness"));
        assert!(m.contains("FULL trajectories"));
    }

    #[test]
    fn build_fails_when_no_trajectory_renders() {
        let dir = tempfile::tempdir().unwrap();
        let rollouts = vec![(
            "base-1".to_string(),
            "(trajectory unavailable: boom)".to_string(),
        )];
        let decisions = BTreeMap::new();
        let surface = SurfaceSpec::opencode();
        let err = build(
            &dir.path().join("ctx"),
            &EvidenzaInput {
                task_id: "t",
                task_prompt: "p",
                rollouts: &rollouts,
                deliverables: &[],
                harness_dir: None,
                library_dir: None,
                pool: &[],
                decisions: &decisions,
                leak_globs: &[],
                deliverables_names_only: false,
                surface: &surface,
                source_dir: None,
            },
        )
        .unwrap_err();
        assert!(err.contains("no trajectory could be rendered"), "{err}");
    }
}
