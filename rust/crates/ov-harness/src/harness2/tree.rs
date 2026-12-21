// SPDX-License-Identifier: Apache-2.0
// Ported from Harness² (Google Research), https://github.com/google-research/harness2
// commit 6868817518876de8fd170c6a8354daca273b6191, Copyright Google LLC, Apache-2.0.
//! The editable harness tree (c1..c8 components): read, validate, write, diff, diversity.
//! Ported from `harness2.core.tree`; every difference between frameworks is data on
//! `SurfaceSpec`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

pub type Tree = BTreeMap<String, String>;

pub const RESERVED_SCRIPTS: [&str; 3] = ["read_doc.py", "pack.py", "unpack.py"];

#[derive(Clone, Debug)]
pub struct SurfaceSpec {
    pub name: String,
    pub always_on: Vec<String>,
    pub always_on_max: usize,
    pub always_on_cap_reason: String,
    pub skill_dir: String,
    pub skill_name_rule: String,
    pub trigger_hint: String,
    pub autotrigger_file: String,
    pub trigger_line: String,
    pub subagent_requires_mode: bool,
    pub plugin_dir: Option<String>,
    pub hooks_file: Option<String>,
    pub hook_events: Vec<String>,
    pub compile_skill_scripts: bool,
    pub reject_empty_always_on: bool,
    pub stubs: Vec<(String, String)>,
}

impl SurfaceSpec {
    pub fn opencode() -> Self {
        SurfaceSpec {
            name: "opencode".into(),
            always_on: vec![
                "systemprompt.md".into(),
                "guardrails.md".into(),
                "LongTermMEMORY.md".into(),
                "tool_descriptions/tool_guidance.md".into(),
            ],
            always_on_max: 24_000,
            always_on_cap_reason: "every token here competes with the agent's own output budget".into(),
            skill_dir: "skills".into(),
            skill_name_rule: "must_match".into(),
            trigger_hint: "Fix it by adding a trigger line naming `{name}` to systemprompt.md or guardrails.md, e.g. \"When <the situation this skill handles>, load the `{name}` skill.\"".into(),
            autotrigger_file: "guardrails.md".into(),
            trigger_line: "- When {desc}, load the `{name}` skill.\n".into(),
            subagent_requires_mode: true,
            plugin_dir: Some("plugin".into()),
            hooks_file: None,
            hook_events: Vec::new(),
            compile_skill_scripts: false,
            reject_empty_always_on: false,
            stubs: vec![
                (
                    "scripts/README.md".into(),
                    "<!-- c7: deterministic helpers, run as `python3 scripts/<name>.py`. Add one by emitting scripts/<name>.py. -->\n".into(),
                ),
                (
                    "sub_agents/README.md".into(),
                    "<!-- c5: delegated subagents, invoked with the `task` tool in their OWN context. Add one as sub_agents/<name>/AGENT.md with frontmatter `mode: subagent` and `description:`. -->\n".into(),
                ),
                (
                    "plugin/README.md".into(),
                    "<!-- c8: OpenCode plugins. Acts INSIDE the tool loop -- the only lever that can enforce something the model cannot skip. Add one as plugin/<name>.ts. -->\n".into(),
                ),
                (
                    "skills/README.md".into(),
                    "<!-- c6: reusable workflows loaded on demand via the `skill` tool. Add one as skills/<name>/SKILL.md with frontmatter `name:` matching the directory and a `description:`. -->\n".into(),
                ),
            ],
        }
    }

    pub fn codex() -> Self {
        SurfaceSpec {
            name: "codex".into(),
            always_on: vec!["AGENTS.md".into()],
            always_on_max: 8_000,
            always_on_cap_reason: "AGENTS.md is injected whole into EVERY turn, and codex additionally truncates it silently at 32,768 bytes".into(),
            skill_dir: ".agents/skills".into(),
            skill_name_rule: "overrides_dir".into(),
            trigger_hint: "Fix it by adding a trigger line naming `{name}` to AGENTS.md, e.g. \"When <the situation this skill handles>, read .agents/skills/{name}/SKILL.md and follow it.\"".into(),
            autotrigger_file: "AGENTS.md".into(),
            trigger_line: "- When {desc}, read .agents/skills/{name}/SKILL.md and follow it.\n".into(),
            subagent_requires_mode: false,
            plugin_dir: None,
            hooks_file: Some(".codex/hooks.json".into()),
            hook_events: [
                "PreToolUse",
                "PostToolUse",
                "PermissionRequest",
                "PreCompact",
                "PostCompact",
                "SessionStart",
                "SubagentStart",
                "SubagentStop",
                "UserPromptSubmit",
                "Stop",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            compile_skill_scripts: true,
            reject_empty_always_on: true,
            stubs: vec![
                (
                    "scripts/README.md".into(),
                    "<!-- c7: deterministic helpers, run as `python3 scripts/<name>.py`. -->\n".into(),
                ),
                (
                    "sub_agents/README.md".into(),
                    "<!-- c5: delegated codex agent roles, each spawned in its OWN context. -->\n".into(),
                ),
            ],
        }
    }

    pub fn per_nome(nome: &str) -> Option<Self> {
        match nome {
            "opencode" => Some(Self::opencode()),
            "codex" => Some(Self::codex()),
            _ => None,
        }
    }
}

fn nome_valido(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_lowercase() || first.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Normalise a relative path, rejecting escapes before it is joined to a directory.
pub fn normalize_rel(rel: &str) -> Result<String, String> {
    let mut r = rel.trim().replace('\\', "/");
    if r.starts_with('/') || r.split('/').any(|p| p == "..") {
        return Err(format!("path escapes the harness: {rel:?}"));
    }
    while let Some(rest) = r.strip_prefix("./") {
        r = rest.to_string();
    }
    Ok(r.trim_matches('/').to_string())
}

fn skill_name_of(surface: &SurfaceSpec, rel: &str) -> Option<String> {
    let rest = rel.strip_prefix(&format!("{}/", surface.skill_dir))?;
    let (name, tail) = rest.split_once('/')?;
    if tail == "SKILL.md" && nome_valido(name) {
        Some(name.to_string())
    } else {
        None
    }
}

fn skill_script_of(surface: &SurfaceSpec, rel: &str) -> Option<String> {
    let rest = rel.strip_prefix(&format!("{}/", surface.skill_dir))?;
    let (name, tail) = rest.split_once('/')?;
    let file = tail.strip_prefix("scripts/")?;
    if !nome_valido(name) || file.is_empty() || file.contains('/') {
        return None;
    }
    if file
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
    {
        Some(rest.to_string())
    } else {
        None
    }
}

fn subagent_name_of(rel: &str) -> Option<String> {
    let rest = rel.strip_prefix("sub_agents/")?;
    let (name, tail) = rest.split_once('/')?;
    if tail == "AGENT.md" && nome_valido(name) {
        Some(name.to_string())
    } else {
        None
    }
}

fn script_name_of(rel: &str) -> Option<String> {
    let rest = rel.strip_prefix("scripts/")?;
    let name = rest.strip_suffix(".py")?;
    if name.is_empty() || name.contains('/') {
        return None;
    }
    let mut chars = name.chars();
    let first = chars.next()?;
    if (first.is_ascii_lowercase() || first.is_ascii_digit() || first == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        Some(name.to_string())
    } else {
        None
    }
}

fn plugin_name_of(surface: &SurfaceSpec, rel: &str) -> Option<String> {
    let dir = surface.plugin_dir.as_ref()?;
    let rest = rel.strip_prefix(&format!("{dir}/"))?;
    let name = rest.strip_suffix(".ts")?;
    if !name.contains('/') && nome_valido(name) {
        Some(name.to_string())
    } else {
        None
    }
}

/// Whether this path is on the editable surface. A predicate: it never raises.
pub fn is_allowed(surface: &SurfaceSpec, rel: &str) -> bool {
    let Ok(rel) = normalize_rel(rel) else {
        return false;
    };
    if surface.always_on.iter().any(|a| a == &rel) {
        return true;
    }
    if surface.hooks_file.as_deref() == Some(rel.as_str()) {
        return true;
    }
    skill_name_of(surface, &rel).is_some()
        || skill_script_of(surface, &rel).is_some()
        || subagent_name_of(&rel).is_some()
        || script_name_of(&rel).is_some()
        || plugin_name_of(surface, &rel).is_some()
}

pub fn skill_names(surface: &SurfaceSpec, tree: &Tree) -> Vec<String> {
    let set: BTreeSet<String> = tree
        .keys()
        .filter_map(|rel| skill_name_of(surface, rel))
        .collect();
    set.into_iter().collect()
}

pub fn subagent_names(tree: &Tree) -> Vec<String> {
    let set: BTreeSet<String> = tree
        .keys()
        .filter_map(|rel| subagent_name_of(rel))
        .collect();
    set.into_iter().collect()
}

pub fn is_tree(surface: &SurfaceSpec, d: &Path) -> bool {
    d.is_dir() && surface.always_on.iter().any(|a| d.join(a).is_file())
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, std::path::PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if entry.file_name() == "__pycache__" {
                continue;
            }
            collect_files(root, &path, out);
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push((rel.to_string_lossy().replace('\\', "/"), path));
        }
    }
}

/// rel -> content for every file on the editable surface, README stubs excluded.
/// `rejected` collects paths that exist on disk but are off the surface.
pub fn read_tree(surface: &SurfaceSpec, d: &Path, rejected: &mut Vec<String>) -> Tree {
    let mut out = Tree::new();
    if !d.is_dir() {
        return out;
    }
    let mut files = Vec::new();
    collect_files(d, d, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let stubs: BTreeSet<&str> = surface.stubs.iter().map(|(rel, _)| rel.as_str()).collect();
    for (rel, path) in files {
        if stubs.contains(rel.as_str()) {
            continue;
        }
        if !is_allowed(surface, &rel) {
            rejected.push(rel);
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            out.insert(rel, text);
        }
    }
    out
}

/// Materialise an exact editable tree, with always-on files and optional stubs present.
pub fn write_tree(
    surface: &SurfaceSpec,
    tree: &Tree,
    dest: &Path,
    with_stubs: bool,
) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let stubs: BTreeSet<&str> = surface.stubs.iter().map(|(rel, _)| rel.as_str()).collect();
    let mut files = Vec::new();
    collect_files(dest, dest, &mut files);
    for (rel, path) in files.into_iter().rev() {
        if is_allowed(surface, &rel) || stubs.contains(rel.as_str()) {
            let _ = std::fs::remove_file(path);
        }
    }
    for a in &surface.always_on {
        let p = dest.join(a);
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if !tree.contains_key(a) && !p.exists() {
            let _ = std::fs::write(&p, "");
        }
    }
    for (rel, content) in tree {
        let rel = normalize_rel(rel)?;
        let p = dest.join(&rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, content).map_err(|e| e.to_string())?;
    }
    if with_stubs {
        for (rel, body) in &surface.stubs {
            let p = dest.join(rel);
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if !p.exists() {
                let _ = std::fs::write(&p, body);
            }
        }
    }
    Ok(())
}

pub fn always_on_text(surface: &SurfaceSpec, tree: &Tree) -> String {
    surface
        .always_on
        .iter()
        .map(|a| tree.get(a).map(String::as_str).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn frontmatter_valore(src: &str, chiave: &str) -> Option<String> {
    let head: String = src.chars().take(600).collect();
    for riga in head.lines() {
        let riga = riga.trim();
        if let Some(rest) = riga.strip_prefix(&format!("{chiave}:")) {
            let v = rest.trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// Give every skill a trigger line in always-on text; return the names repaired.
pub fn autotrigger(surface: &SurfaceSpec, tree: &mut Tree) -> Vec<String> {
    let cap = surface.always_on_max;
    let mut fixed = Vec::new();
    for name in skill_names(surface, tree) {
        if always_on_text(surface, tree).contains(&name) {
            continue;
        }
        let fm = tree
            .get(&format!("{}/{}/SKILL.md", surface.skill_dir, name))
            .cloned()
            .unwrap_or_default();
        let desc = frontmatter_valore(&fm, "description")
            .map(|d| d.trim_end_matches('.').to_string())
            .unwrap_or_else(|| format!("the {name} workflow applies"));
        let line = surface
            .trigger_line
            .replace("{name}", &name)
            .replace("{desc}", &desc);
        if always_on_text(surface, tree).chars().count() + line.chars().count() + 2 > cap {
            continue;
        }
        let cur = tree
            .get(&surface.autotrigger_file)
            .cloned()
            .unwrap_or_default();
        let nuovo = if cur.trim().is_empty() {
            line.clone()
        } else {
            format!("{}\n{}", cur.trim_end(), line)
        };
        tree.insert(surface.autotrigger_file.clone(), nuovo);
        fixed.push(name);
    }
    fixed
}

fn check_hooks(surface: &SurfaceSpec, src: &str, errs: &mut Vec<String>) {
    let Some(hf) = &surface.hooks_file else {
        return;
    };
    let Ok(doc) = serde_json::from_str::<Value>(src) else {
        errs.push(format!("{hf} is not valid JSON"));
        return;
    };
    let Some(hooks) = doc.get("hooks").and_then(Value::as_object) else {
        errs.push(format!(
            "{hf} needs a top-level {{\"hooks\": {{\"<Event>\": [...]}}}} object"
        ));
        return;
    };
    if hooks.is_empty() {
        errs.push(format!("{hf} hooks object is empty"));
    }
    for (event, entries) in hooks {
        if !surface.hook_events.iter().any(|e| e == event) {
            errs.push(format!("{hf}: unknown event {event:?}"));
            continue;
        }
        let Some(list) = entries.as_array() else {
            errs.push(format!(
                "{hf}: {event} must map to a LIST of matcher entries"
            ));
            continue;
        };
        for (i, entry) in list.iter().enumerate() {
            let Some(inner) = entry.get("hooks").and_then(Value::as_array) else {
                errs.push(format!("{hf}: {event}[{i}] needs a `hooks` list"));
                continue;
            };
            for h in inner {
                if h.get("type").and_then(Value::as_str) != Some("command") {
                    errs.push(format!("{hf}: {event}[{i}] hook type must be \"command\""));
                } else if h
                    .get("command")
                    .and_then(Value::as_str)
                    .map(|c| c.trim().is_empty())
                    .unwrap_or(true)
                {
                    errs.push(format!("{hf}: {event}[{i}] has an empty `command`"));
                }
            }
        }
    }
}

fn py_compiles(rel: &str, src: &str, errs: &mut Vec<String>) {
    let Ok(mut child) = Command::new("python3")
        .arg("-c")
        .arg("import sys; compile(sys.stdin.read(), sys.argv[1], 'exec')")
        .arg(rel)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(src.as_bytes());
    }
    match child.wait_with_output() {
        Ok(out) if !out.status.success() => {
            let err = String::from_utf8_lossy(&out.stderr);
            let ultima = err.lines().last().unwrap_or("syntax error");
            errs.push(format!(
                "{rel} does not compile: {}",
                &ultima[..ultima.len().min(160)]
            ));
        }
        _ => {}
    }
}

fn script_refs(surface: &SurfaceSpec, src: &str) -> Vec<String> {
    let mut refs = Vec::new();
    for marker in ["python3 ", "python "] {
        let mut da = 0;
        while let Some(pos) = src[da..].find(marker) {
            let inizio = da + pos + marker.len();
            let resto = &src[inizio..];
            let path: String = resto
                .chars()
                .take_while(|c| {
                    !c.is_whitespace()
                        && *c != '`'
                        && *c != '"'
                        && *c != '\''
                        && *c != ')'
                        && *c != ';'
                })
                .collect();
            if path.ends_with(".py") && path.contains("scripts/") {
                let pulito = path.trim_start_matches("./").trim_matches('(').to_string();
                let sd = format!("{}/", surface.skill_dir);
                let valido = if let Some(rest) = pulito.strip_prefix(&sd) {
                    rest.split_once('/')
                        .map(|(n, t)| nome_valido(n) && t.starts_with("scripts/"))
                        .unwrap_or(false)
                } else {
                    pulito.starts_with("scripts/")
                };
                if valido {
                    refs.push(pulito);
                }
            }
            da = inizio;
            if da >= src.len() {
                break;
            }
        }
    }
    refs
}

/// Validate the tree: raise every problem as a single message, else return the census.
pub fn validate(
    surface: &SurfaceSpec,
    tree: &Tree,
    allow_subagents: bool,
    reserved_scripts: &[String],
) -> Result<Value, String> {
    let mut errs: Vec<String> = Vec::new();
    let cap = surface.always_on_max;
    let body = always_on_text(surface, tree);
    let n_chars = body.chars().count();

    if n_chars > cap {
        errs.push(format!(
            "always-on content is {n_chars} chars, over the {cap} cap; {}",
            surface.always_on_cap_reason
        ));
    }
    if surface.reject_empty_always_on && body.trim().is_empty() {
        errs.push(format!(
            "{} is empty — it is the only always-on file on this framework, so an empty one is a harness that does not exist",
            surface.always_on.first().cloned().unwrap_or_default()
        ));
    }

    let skills = skill_names(surface, tree);
    for name in &skills {
        let rel = format!("{}/{}/SKILL.md", surface.skill_dir, name);
        let fm = tree.get(&rel).cloned().unwrap_or_default();
        if frontmatter_valore(&fm, "description").is_none() {
            errs.push(format!(
                "{rel} needs a `description:` in its frontmatter, or the skill is dropped SILENTLY at load"
            ));
        }
        if let Some(m_name) = frontmatter_valore(&fm, "name") {
            let m_name = m_name.split_whitespace().next().unwrap_or("").to_string();
            if surface.skill_name_rule == "must_match" {
                if m_name != *name {
                    errs.push(format!(
                        "{rel} needs frontmatter `name: {name}` matching its directory (a mismatch is dropped SILENTLY at load)"
                    ));
                }
            } else if m_name != *name {
                errs.push(format!(
                    "{rel} frontmatter `name: {m_name}` OVERRIDES the directory name at load, so every trigger line naming `{name}` stops matching"
                ));
            }
        } else if surface.skill_name_rule == "must_match" {
            errs.push(format!(
                "{rel} needs frontmatter `name: {name}` matching its directory (a mismatch is dropped SILENTLY at load)"
            ));
        }
        if !body.contains(name.as_str()) {
            errs.push(format!(
                "skill '{name}' is never named in the always-on text, so the agent will not know to invoke it — an untriggered skill is dead weight. {}",
                surface.trigger_hint.replace("{name}", name)
            ));
        }
    }

    let subs = subagent_names(tree);
    if !subs.is_empty() && !allow_subagents {
        errs.push(format!(
            "sub_agents are not available on this deployment: {subs:?}"
        ));
    }
    for name in &subs {
        let rel = format!("sub_agents/{name}/AGENT.md");
        let fm = tree.get(&rel).cloned().unwrap_or_default();
        if surface.subagent_requires_mode {
            let mode = frontmatter_valore(&fm, "mode")
                .map(|v| v.split_whitespace().next().unwrap_or("").to_string());
            if mode.as_deref() != Some("subagent") {
                errs.push(format!("{rel} needs frontmatter `mode: subagent`"));
            }
        }
        if frontmatter_valore(&fm, "description").is_none() {
            errs.push(format!("{rel} needs a `description:`"));
        }
    }

    for (rel, src) in tree {
        let is_script = script_name_of(rel).is_some();
        let is_skill_script = surface.compile_skill_scripts
            && skill_script_of(surface, rel).is_some()
            && rel.ends_with(".py");
        if is_script || is_skill_script {
            py_compiles(rel, src, &mut errs);
        }
    }

    if let Some(hf) = &surface.hooks_file
        && let Some(src) = tree.get(hf)
    {
        check_hooks(surface, src, &mut errs);
    }

    let mut have: BTreeSet<String> = BTreeSet::new();
    for rel in tree.keys() {
        if script_name_of(rel).is_some() || skill_script_of(surface, rel).is_some() {
            have.insert(rel.clone());
        }
    }
    for (rel, src) in tree {
        let is_skill = skill_name_of(surface, rel).is_some();
        let is_always = surface.always_on.iter().any(|a| a == rel);
        if !(is_skill || is_always) {
            continue;
        }
        for reference in script_refs(surface, src) {
            let base = reference
                .rsplit('/')
                .next()
                .unwrap_or(&reference)
                .to_string();
            if reserved_scripts.iter().any(|r| r == &base)
                || RESERVED_SCRIPTS.contains(&base.as_str())
            {
                continue;
            }
            if !have.contains(&reference) {
                errs.push(format!(
                    "{rel} invokes `{reference}` but that file is not in the harness"
                ));
            }
        }
    }

    if !errs.is_empty() {
        return Err(errs.join(" | "));
    }
    let mut out = serde_json::Map::new();
    out.insert("always_on_chars".into(), Value::from(n_chars));
    out.insert("n_files".into(), Value::from(tree.len()));
    out.insert("skills".into(), Value::from(skills.len()));
    out.insert("sub_agents".into(), Value::from(subs.len()));
    out.insert(
        "scripts".into(),
        Value::from(tree.keys().filter(|r| script_name_of(r).is_some()).count()),
    );
    if let Some(dir) = &surface.plugin_dir {
        let _ = dir;
        out.insert(
            "plugins".into(),
            Value::from(
                tree.keys()
                    .filter(|r| plugin_name_of(surface, r).is_some())
                    .count(),
            ),
        );
    }
    if let Some(hf) = &surface.hooks_file {
        out.insert(
            "hooks".into(),
            Value::from(if tree.contains_key(hf) { 1 } else { 0 }),
        );
    }
    Ok(Value::Object(out))
}

/// Diff census between two trees.
pub fn diff_summary(surface: &SurfaceSpec, before: &Tree, after: &Tree) -> Value {
    let added: Vec<&String> = after.keys().filter(|k| !before.contains_key(*k)).collect();
    let removed: Vec<&String> = before.keys().filter(|k| !after.contains_key(*k)).collect();
    let modified: Vec<&String> = before
        .keys()
        .filter(|k| {
            after
                .get(*k)
                .map(|v| v != before.get(*k).unwrap_or(v))
                .unwrap_or(false)
        })
        .collect();
    let delta = always_on_text(surface, after).chars().count() as i64
        - always_on_text(surface, before).chars().count() as i64;
    serde_json::json!({
        "added": added,
        "removed": removed,
        "modified": modified,
        "always_on_char_delta": delta
    })
}

/// Pairwise line-Jaccard over candidate trees, so collapse to one body is visible.
pub fn diversity(trees: &BTreeMap<String, Tree>) -> Value {
    let names: Vec<&String> = trees.keys().collect();
    if names.len() < 2 {
        return serde_json::json!({"n": names.len(), "n_distinct": names.len(), "mean_line_jaccard": 1.0});
    }
    let linee = |t: &Tree| -> BTreeSet<String> {
        t.iter()
            .flat_map(|(rel, c)| {
                c.lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(move |l| format!("{rel}:{l}"))
            })
            .collect()
    };
    let sets: Vec<BTreeSet<String>> = names.iter().map(|n| linee(&trees[*n])).collect();
    let mut somma = 0.0f64;
    let mut coppie = 0usize;
    for i in 0..names.len() {
        for j in (i + 1)..names.len() {
            let unione: BTreeSet<&String> = sets[i].union(&sets[j]).collect();
            let jacc = if unione.is_empty() {
                1.0
            } else {
                sets[i].intersection(&sets[j]).count() as f64 / unione.len() as f64
            };
            somma += jacc;
            coppie += 1;
        }
    }
    let distinti: BTreeSet<Vec<(&String, &String)>> =
        trees.values().map(|t| t.iter().collect()).collect();
    let media = ((somma / coppie as f64) * 10000.0).round() / 10000.0;
    serde_json::json!({"n": names.len(), "n_distinct": distinti.len(), "mean_line_jaccard": media})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opencode() -> SurfaceSpec {
        SurfaceSpec::opencode()
    }

    #[test]
    fn allowed_surface_paths() {
        let s = opencode();
        assert!(is_allowed(&s, "systemprompt.md"));
        assert!(is_allowed(&s, "guardrails.md"));
        assert!(is_allowed(&s, "tool_descriptions/tool_guidance.md"));
        assert!(is_allowed(&s, "skills/doc_review/SKILL.md"));
        assert!(is_allowed(&s, "skills/doc_review/scripts/check.py"));
        assert!(is_allowed(&s, "sub_agents/helper/AGENT.md"));
        assert!(is_allowed(&s, "scripts/check_totals.py"));
        assert!(is_allowed(&s, "plugin/gate.ts"));
        assert!(!is_allowed(&s, "README.md"));
        assert!(!is_allowed(&s, "../escape.md"));
        assert!(!is_allowed(&s, "skills/Doc/SKILL.md"));
        assert!(!is_allowed(&s, "scripts/UPPER.py"));
    }

    #[test]
    fn normalize_blocks_escapes() {
        assert_eq!(normalize_rel("./a/b.md"), Ok("a/b.md".to_string()));
        assert!(normalize_rel("../x").is_err());
        assert!(normalize_rel("/etc/passwd").is_err());
    }

    #[test]
    fn validate_reports_every_problem() {
        let s = opencode();
        let mut tree = Tree::new();
        tree.insert(
            "skills/doc_review/SKILL.md".into(),
            "---\nname: other\ndescription: x\n---\n".into(),
        );
        tree.insert("scripts/helper.py".into(), "print('ok')\n".into());
        tree.insert(
            "systemprompt.md".into(),
            "Do the work. Run `python3 scripts/missing.py`.".into(),
        );
        let err = validate(&s, &tree, false, &[]).unwrap_err();
        assert!(err.contains("name: doc_review"), "{err}");
        assert!(err.contains("never named"), "{err}");
        assert!(err.contains("scripts/missing.py"), "{err}");
        tree.insert("guardrails.md".into(), "load doc_review".into());
        tree.insert("systemprompt.md".into(), "load doc_review".into());
        tree.insert(
            "skills/doc_review/SKILL.md".into(),
            "---\nname: doc_review\ndescription: review docs\n---\n".into(),
        );
        let census = validate(&s, &tree, false, &[]).unwrap();
        assert_eq!(census["skills"], json!(1));
        assert_eq!(census["scripts"], json!(1));
    }

    #[test]
    fn always_on_cap_and_empty_rule() {
        let s = SurfaceSpec::codex();
        let mut tree = Tree::new();
        tree.insert("AGENTS.md".into(), "".into());
        let err = validate(&s, &tree, true, &[]).unwrap_err();
        assert!(err.contains("empty"));
        let mut tree = Tree::new();
        tree.insert("AGENTS.md".into(), "x".repeat(9_000));
        let err = validate(&s, &tree, true, &[]).unwrap_err();
        assert!(err.contains("over the 8000 cap"));
    }

    #[test]
    fn autotrigger_adds_line_within_cap() {
        let s = opencode();
        let mut tree = Tree::new();
        tree.insert("systemprompt.md".into(), "base\n".into());
        tree.insert(
            "skills/doc_review/SKILL.md".into(),
            "---\nname: doc_review\ndescription: review a document before sending.\n---\nbody\n"
                .into(),
        );
        let fixed = autotrigger(&s, &mut tree);
        assert_eq!(fixed, vec!["doc_review".to_string()]);
        let text = tree["guardrails.md"].clone();
        assert!(
            text.contains("When review a document before sending, load the `doc_review` skill.")
        );
        assert!(validate(&s, &tree, false, &[]).is_ok());
    }

    #[test]
    fn script_ref_must_ship_and_python_compiles() {
        let s = opencode();
        let mut tree = Tree::new();
        tree.insert(
            "systemprompt.md".into(),
            "Run scripts/ok.py then python3 skills/flow/scripts/gone.py".into(),
        );
        tree.insert("guardrails.md".into(), "flow named".into());
        tree.insert("scripts/ok.py".into(), "print(1)\n".into());
        tree.insert(
            "skills/flow/SKILL.md".into(),
            "---\nname: flow\ndescription: f\n---\n".into(),
        );
        let err = validate(&s, &tree, false, &[]).unwrap_err();
        assert!(err.contains("skills/flow/scripts/gone.py"), "{err}");
        tree.insert("scripts/bad.py".into(), "def broken(:\n".into());
        let err = validate(&s, &tree, false, &[]).unwrap_err();
        assert!(err.contains("scripts/bad.py does not compile"), "{err}");
    }

    #[test]
    fn codex_hooks_schema_is_checked() {
        let s = SurfaceSpec::codex();
        let mut tree = Tree::new();
        tree.insert("AGENTS.md".into(), "rules".into());
        tree.insert(".codex/hooks.json".into(), "{not json".into());
        let err = validate(&s, &tree, true, &[]).unwrap_err();
        assert!(err.contains("not valid JSON"));
        tree.insert(
            ".codex/hooks.json".into(),
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"prompt","command":"x"}]}]}}"#.into(),
        );
        let err = validate(&s, &tree, true, &[]).unwrap_err();
        assert!(err.contains("must be \"command\""));
        tree.insert(
            ".codex/hooks.json".into(),
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"true"}]}]}}"#.into(),
        );
        let census = validate(&s, &tree, true, &[]).unwrap();
        assert_eq!(census["hooks"], json!(1));
    }

    #[test]
    fn read_write_diff_and_diversity() {
        let s = opencode();
        let dir = tempfile::tempdir().unwrap();
        let mut tree = Tree::new();
        tree.insert("systemprompt.md".into(), "one\n".into());
        tree.insert("scripts/check.py".into(), "print(1)\n".into());
        write_tree(&s, &tree, dir.path(), true).unwrap();
        assert!(dir.path().join("scripts/README.md").is_file());
        let mut rejected = Vec::new();
        let back = read_tree(&s, dir.path(), &mut rejected);
        assert!(rejected.is_empty());
        assert_eq!(back["scripts/check.py"], tree["scripts/check.py"]);
        assert_eq!(back["systemprompt.md"], tree["systemprompt.md"]);
        assert_eq!(back["guardrails.md"], "");
        let mut after = tree.clone();
        after.insert("systemprompt.md".into(), "one\ntwo\n".into());
        after.insert("guardrails.md".into(), "rules\n".into());
        let diff = diff_summary(&s, &tree, &after);
        assert_eq!(diff["modified"], json!(["systemprompt.md"]));
        assert_eq!(diff["added"], json!(["guardrails.md"]));

        let mut trees = BTreeMap::new();
        trees.insert("a".into(), after.clone());
        trees.insert("b".into(), tree.clone());
        let div = diversity(&trees);
        assert_eq!(div["n"], json!(2));
        assert_eq!(div["n_distinct"], json!(2));
    }
}
