// SPDX-License-Identifier: Apache-2.0
// Ported from Harness² (Google Research), https://github.com/google-research/harness2
// commit 6868817518876de8fd170c6a8354daca273b6191, Copyright Google LLC, Apache-2.0.
//! The per-domain experience library R: what earlier tasks in this domain produced.
//! Retrieval is by construction: a domain's directory only ever holds same-domain entries.
//! The whole tree is carried, never a summary.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::harness2::context::{assert_no_grader_verdicts, assert_tree_has_no_grader_verdicts};
use crate::harness2::tree::{self, SurfaceSpec, Tree};

pub fn slug(task_id: &str) -> String {
    task_id.replace('/', "__")
}

/// One directory name for a domain, never a path: only separators and the whitespace
/// around them collapse, so a domain without one maps to itself.
pub fn domain_dir(domain: &str) -> String {
    let trimmed = domain.trim();
    let mut out = String::new();
    let chars: Vec<char> = trimmed.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '/' || c == '\\' {
            while out.ends_with(' ') {
                out.pop();
            }
            out.push_str("__");
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            continue;
        }
        out.push(c);
        i += 1;
    }
    let out = out.trim().to_string();
    if out.is_empty() {
        "unknown".into()
    } else {
        out
    }
}

pub fn has_experience(experience: &Value) -> bool {
    let Some(obj) = experience.as_object() else {
        return false;
    };
    ["cue", "lesson", "evidence"].iter().all(|k| {
        obj.get(*k)
            .and_then(Value::as_str)
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    })
}

#[derive(Clone)]
pub struct Library {
    pub root: PathBuf,
    pub domain: String,
    pub surface: SurfaceSpec,
}

impl Library {
    pub fn new(root: impl Into<PathBuf>, domain: &str, surface: SurfaceSpec) -> Self {
        Library {
            root: root.into(),
            domain: domain.to_string(),
            surface,
        }
    }

    pub fn dir(&self) -> PathBuf {
        self.root.join(domain_dir(&self.domain))
    }

    pub fn index(&self) -> PathBuf {
        self.dir().join("INDEX.md")
    }

    pub fn entry_dir(&self, task_id: &str) -> PathBuf {
        self.dir().join("harnesses").join(slug(task_id))
    }

    pub fn exists(&self) -> bool {
        self.index().is_file()
    }

    /// The directory handed to an improver session, or None when this domain is empty.
    pub fn context_dir(&self) -> Option<PathBuf> {
        if self.exists() && self.has_experience_files(&self.dir()) {
            Some(self.dir())
        } else {
            None
        }
    }

    fn has_experience_files(&self, dir: &Path) -> bool {
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.file_name().and_then(|n| n.to_str()) == Some("EXPERIENCE.md") {
                    return true;
                }
            }
        }
        false
    }

    pub fn entries(&self) -> Vec<String> {
        let d = self.dir().join("harnesses");
        let Ok(entries) = std::fs::read_dir(&d) else {
            return Vec::new();
        };
        let mut out: Vec<String> = entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .collect();
        out.sort();
        out
    }

    pub fn tree_of(&self, task_id: &str) -> Tree {
        tree::read_tree(
            &self.surface,
            &self.entry_dir(task_id).join("harness"),
            &mut Vec::new(),
        )
    }

    /// Drop the entries for these tasks and rebuild INDEX.md; unknown tasks are ignored.
    pub fn forget(&mut self, task_ids: &[String]) -> Result<(), String> {
        let mut removed = false;
        for tid in task_ids {
            let d = self.entry_dir(tid);
            if d.is_dir() {
                std::fs::remove_dir_all(&d).map_err(|e| e.to_string())?;
                removed = true;
            }
        }
        if removed {
            self.rebuild_index()?;
        }
        Ok(())
    }

    /// Keep only the entries preceding the current task in this stream.
    pub fn retain(&mut self, task_ids: &[String]) -> Result<(), String> {
        let keep: Vec<String> = task_ids.iter().map(|t| slug(t)).collect();
        let da_togliere: Vec<String> = self
            .entries()
            .into_iter()
            .filter(|e| !keep.contains(e))
            .collect();
        self.forget(&da_togliere)
    }

    /// Store one adopted harness plus why it was adopted, and rebuild INDEX.md from disk.
    pub fn add(
        &mut self,
        task_id: &str,
        harness: &Tree,
        why: &str,
        label: &str,
        run_id: &str,
        experience: &Value,
    ) -> Result<Option<PathBuf>, String> {
        if !has_experience(experience) {
            return Ok(None);
        }
        assert_tree_has_no_grader_verdicts(harness)?;
        let mut exp_tree = Tree::new();
        exp_tree.insert("EXPERIENCE.md".into(), format!("{}{}", experience, why));
        assert_tree_has_no_grader_verdicts(&exp_tree)?;

        let d = self.entry_dir(task_id);
        let hdir = d.join("harness");
        if hdir.exists() {
            std::fs::remove_dir_all(&hdir).map_err(|e| e.to_string())?;
        }
        std::fs::create_dir_all(&hdir).map_err(|e| e.to_string())?;
        tree::write_tree(&self.surface, harness, &hdir, false)?;

        let mut lines: Vec<String> = vec![
            format!("# {task_id}"),
            String::new(),
            if run_id.is_empty() {
                format!("- adopted: `{label}`")
            } else {
                format!("- adopted: `{label}`  (run `{run_id}`)")
            },
            format!("- components: {}", self.inventory(harness)),
            String::new(),
        ];
        if !why.trim().is_empty() {
            lines.push("## Why this was chosen".into());
            lines.push(why.trim().to_string());
            lines.push(String::new());
        }
        if let Some(edits) = experience.get("edits").and_then(Value::as_str)
            && !edits.trim().is_empty()
        {
            lines.push("## What each edit did".into());
            lines.push(edits.trim().to_string());
            lines.push(String::new());
        }
        if experience
            .get("lesson")
            .and_then(Value::as_str)
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
        {
            lines.push("## Transferable lesson".into());
            for campo in ["cue", "lesson", "evidence", "confidence"] {
                if let Some(v) = experience.get(campo).and_then(Value::as_str)
                    && !v.trim().is_empty()
                {
                    lines.push(format!("- **{campo}**: {}", v.trim()));
                }
            }
            lines.push(String::new());
        }
        std::fs::write(d.join("EXPERIENCE.md"), lines.join("\n")).map_err(|e| e.to_string())?;
        self.rebuild_index()?;
        Ok(Some(d))
    }

    pub fn rebuild_index(&mut self) -> Result<PathBuf, String> {
        let mut rows: Vec<String> = vec![
            format!("# Library — {}", self.domain),
            String::new(),
            "Each entry is an earlier task in THIS domain whose harness was chosen, stored with its FULL component tree and why it was picked. Browse this index, then open the entries that look relevant to the matter in front of you.".into(),
            String::new(),
        ];
        let names = self.entries();
        if names.is_empty() {
            rows.push("_(empty — this is the first task in this domain)_".into());
        }
        for name in names {
            let ed = self.dir().join("harnesses").join(&name);
            let cue = campo(&ed.join("EXPERIENCE.md"), "cue");
            let tree = tree::read_tree(&self.surface, &ed.join("harness"), &mut Vec::new());
            rows.push(format!("## `harnesses/{name}/`"));
            rows.push(format!(
                "- harness: `harnesses/{name}/harness/` — {}",
                self.inventory(&tree)
            ));
            rows.push(format!("- why:     `harnesses/{name}/EXPERIENCE.md`"));
            if !cue.is_empty() {
                rows.push(format!("- cue:     {cue}"));
            }
            rows.push(String::new());
        }
        std::fs::create_dir_all(self.dir()).map_err(|e| e.to_string())?;
        let idx = self.index();
        std::fs::write(&idx, rows.join("\n")).map_err(|e| e.to_string())?;
        Ok(idx)
    }

    /// A one-line census of the components actually in this harness.
    pub fn inventory(&self, harness: &Tree) -> String {
        let skill_prefix = format!("{}/", self.surface.skill_dir);
        let plugin_prefix = self.surface.plugin_dir.as_ref().map(|d| format!("{d}/"));
        let mut skills = 0usize;
        let mut sub_agents = 0usize;
        let mut scripts = 0usize;
        let mut plugins = 0usize;
        let mut hooks = 0usize;
        for rel in harness.keys() {
            if rel.starts_with(&skill_prefix) && rel.ends_with("SKILL.md") {
                skills += 1;
            } else if rel.starts_with("sub_agents/") {
                sub_agents += 1;
            } else if rel.starts_with("scripts/") {
                scripts += 1;
            } else if plugin_prefix
                .as_ref()
                .map(|p| rel.starts_with(p))
                .unwrap_or(false)
            {
                plugins += 1;
            } else if self.surface.hooks_file.as_deref() == Some(rel.as_str()) {
                hooks += 1;
            }
        }
        let mut bits: Vec<String> = Vec::new();
        for (v, k) in [
            (skills, "skills"),
            (sub_agents, "sub_agents"),
            (scripts, "scripts"),
            (plugins, "plugins"),
            (hooks, "hooks"),
        ] {
            if v > 0 {
                bits.push(format!("{v} {k}"));
            }
        }
        if bits.is_empty() {
            bits.push("always-on edits only".into());
        }
        let on = tree::always_on_text(&self.surface, harness).chars().count();
        format!("{}, {on} always-on chars", bits.join(", "))
    }
}

fn campo(path: &Path, name: &str) -> String {
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    let prefix = format!("- **{name}**:");
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(&prefix) {
            return rest.trim().to_string();
        }
    }
    String::new()
}

/// Per-run library root `<base>/<benchmark>/k<k>-<variant>`; an explicit `tag` shares.
pub fn root_for(base: &Path, benchmark: &str, k: usize, variant: &str, tag: &str) -> PathBuf {
    if !tag.is_empty() {
        return base.join(benchmark).join(tag);
    }
    let mut parts = vec![format!("k{k}")];
    if !variant.is_empty() {
        parts.push(variant.to_string());
    }
    base.join(benchmark).join(parts.join("-"))
}

/// Guard the library directory on disk before it is served as evidence.
pub fn assert_library_clean(dir: &Path) -> Result<(), String> {
    assert_no_grader_verdicts(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn surface() -> SurfaceSpec {
        SurfaceSpec::opencode()
    }

    fn tree() -> Tree {
        let mut t = Tree::new();
        t.insert("systemprompt.md".into(), "rules".into());
        t.insert(
            "skills/doc_review/SKILL.md".into(),
            "---\nname: doc_review\ndescription: review\n---\n".into(),
        );
        t.insert("scripts/check.py".into(), "print(1)\n".into());
        t
    }

    #[test]
    fn domain_dir_collapses_only_separators() {
        assert_eq!(domain_dir("accounting"), "accounting");
        assert_eq!(domain_dir("legal / antitrust"), "legal__antitrust");
        assert_eq!(domain_dir(" a  \\ b "), "a__b");
        assert_eq!(domain_dir("   "), "unknown");
    }

    #[test]
    fn has_experience_requires_cue_lesson_evidence() {
        assert!(!has_experience(&json!({})));
        assert!(!has_experience(&json!({"cue": "c", "lesson": "l"})));
        assert!(has_experience(
            &json!({"cue": "c", "lesson": "l", "evidence": "e"})
        ));
        assert!(!has_experience(
            &json!({"cue": "c", "lesson": " ", "evidence": "e"})
        ));
    }

    #[test]
    fn add_stores_tree_and_rebuilds_index() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = Library::new(dir.path(), "accounting", surface());
        assert!(!lib.exists());
        assert_eq!(lib.context_dir(), None);
        let exp = json!({
            "cue": "when a ledger includes credits and debits",
            "lesson": "include both signs in scripts/check.py",
            "evidence": "the scripts/check.py row",
            "confidence": "high"
        });
        let saved = lib
            .add(
                "ledger-1",
                &tree(),
                "the total matched",
                "inv1",
                "run-9",
                &exp,
            )
            .unwrap();
        assert!(saved.is_some());
        assert!(lib.exists());
        assert_eq!(lib.entries(), vec!["ledger-1"]);
        let idx = std::fs::read_to_string(lib.index()).unwrap();
        assert!(idx.contains("# Library — accounting"));
        assert!(idx.contains("harnesses/ledger-1"));
        assert!(idx.contains("1 skills, 1 scripts"));
        assert!(idx.contains("when a ledger includes credits"));
        let exp_text =
            std::fs::read_to_string(lib.entry_dir("ledger-1").join("EXPERIENCE.md")).unwrap();
        assert!(exp_text.contains("## Why this was chosen"));
        assert!(exp_text.contains("the total matched"));
        assert!(exp_text.contains("- **lesson**: include both signs"));
        let back = lib.tree_of("ledger-1");
        for (k, v) in tree() {
            assert_eq!(back.get(&k).map(String::as_str), Some(v.as_str()));
        }
        assert!(lib.context_dir().is_some());
    }

    #[test]
    fn add_without_experience_is_noop_and_verdicts_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = Library::new(dir.path(), "accounting", surface());
        assert_eq!(
            lib.add("t", &tree(), "", "inv1", "", &json!({"cue": "c"}))
                .unwrap(),
            None
        );
        let mut bad = tree();
        bad.insert("guardrails.md".into(), "deterministic_eval_summary".into());
        let exp = json!({"cue": "c", "lesson": "l", "evidence": "e"});
        assert!(lib.add("t", &bad, "", "inv1", "", &exp).is_err());
    }

    #[test]
    fn forget_and_retain_keep_stream_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = Library::new(dir.path(), "legal", surface());
        let exp = json!({"cue": "c", "lesson": "l", "evidence": "e"});
        for t in ["t1", "t2", "t3"] {
            lib.add(t, &tree(), "", "c1", "", &exp).unwrap();
        }
        lib.retain(&["t1".to_string(), "t2".to_string()]).unwrap();
        assert_eq!(lib.entries(), vec!["t1", "t2"]);
        lib.forget(&["t1".to_string(), "ghost".to_string()])
            .unwrap();
        assert_eq!(lib.entries(), vec!["t2"]);
        let idx = std::fs::read_to_string(lib.index()).unwrap();
        assert!(!idx.contains("harnesses/t1"));
        assert!(idx.contains("harnesses/t2"));
    }

    #[test]
    fn root_layout_respects_tag_and_variant() {
        let base = Path::new("/base");
        assert_eq!(
            root_for(base, "lab", 2, "v", ""),
            Path::new("/base/lab/k2-v")
        );
        assert_eq!(
            root_for(base, "lab", 2, "", "shared"),
            Path::new("/base/lab/shared")
        );
    }
}
