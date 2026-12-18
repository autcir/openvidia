//! Native port of the TeamSwarm order format:
//! `.teamswarm/config.json` + `docs/squadra/giro-N/<role>.md`.
//!
//! Front matter carries `modello`, `tipo`, `file`, `leggi` and `base`; the body
//! carries `GOAL:`, numbered steps and a `CHECK:` list. Orders that leave the
//! worker a choice are refused before they reach any agent.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    pub role: String,
    pub model: String,
    pub kind: String,
    pub files: Vec<String>,
    pub reads: Vec<String>,
    pub base: Option<String>,
    pub goal: String,
    pub steps: Vec<String>,
    pub checks: Vec<String>,
    pub source_path: String,
}

/// TeamSwarm role names are short slugs: lowercase letters, digits and hyphens.
pub fn valid_role_name(role: &str) -> bool {
    !role.is_empty()
        && role.len() <= 20
        && role
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !role.starts_with('-')
        && !role.ends_with('-')
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        value[1..value.len() - 1].to_string()
    } else {
        value.to_string()
    }
}

fn inline_list(value: &str) -> Option<Vec<String>> {
    let value = value.trim();
    if !(value.starts_with('[') && value.ends_with(']')) {
        return None;
    }
    let inner = &value[1..value.len() - 1];
    Some(
        inner
            .split(',')
            .map(unquote)
            .filter(|item| !item.is_empty())
            .collect(),
    )
}

type OrderFront = (String, String, Vec<String>, Vec<String>, Option<String>);

fn parse_front_matter(lines: &[&str]) -> Result<OrderFront, String> {
    let mut model = "auto".to_string();
    let mut kind = "file".to_string();
    let mut files = Vec::new();
    let mut reads = Vec::new();
    let mut base = None;
    let mut current: Option<&str> = None;
    for raw in lines {
        let line = raw.trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if let Some(item) = line.trim_start().strip_prefix("- ")
            && line.starts_with("  ")
        {
            match current {
                Some("file") => files.push(unquote(item)),
                Some("leggi") => reads.push(unquote(item)),
                _ => {}
            }
            continue;
        }
        current = None;
        let Some((key, value)) = line.split_once(':') else {
            return Err(format!("front matter line without ':' : {line}"));
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "modello" | "model" => model = unquote(value),
            "tipo" | "kind" => kind = unquote(value),
            "base" => {
                let value = unquote(value);
                base = (!value.is_empty()).then_some(value);
            }
            "file" | "leggi" => {
                let items = inline_list(value).unwrap_or_default();
                if key == "file" {
                    files.extend(items);
                } else {
                    reads.extend(items);
                }
                if value.is_empty() {
                    current = Some(if key == "file" { "file" } else { "leggi" });
                }
            }
            _ => {}
        }
    }
    Ok((model, kind, files, reads, base))
}

/// Parse one order file. The filename stem is the role (`provider-keys.md` ->
/// `provider-keys`) and must satisfy [`valid_role_name`].
pub fn parse_order(source_path: &str, text: &str) -> Result<Order, String> {
    let role = std::path::Path::new(source_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    if !valid_role_name(&role) {
        return Err(format!(
            "{source_path}: role must be 1 to 20 lowercase letters, digits or hyphens"
        ));
    }
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return Err(format!("{source_path}: empty order"));
    };
    if first.trim() != "---" {
        return Err(format!("{source_path}: missing front matter"));
    }
    let mut front = Vec::new();
    let mut body_started = false;
    let mut body: Vec<&str> = Vec::new();
    for line in lines {
        if !body_started && line.trim() == "---" {
            body_started = true;
            continue;
        }
        if body_started {
            body.push(line);
        } else {
            front.push(line);
        }
    }
    if !body_started {
        return Err(format!("{source_path}: front matter is not closed"));
    }
    let (model, kind, files, reads, base) =
        parse_front_matter(&front).map_err(|error| format!("{source_path}: {error}"))?;
    let mut goal = String::new();
    let mut steps = Vec::new();
    let mut checks = Vec::new();
    let mut in_checks = false;
    for line in body {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("GOAL:") {
            goal = rest.trim().to_string();
            continue;
        }
        if trimmed == "CHECK:" || trimmed.starts_with("CHECK:") {
            in_checks = true;
            continue;
        }
        if in_checks {
            if let Some(item) = trimmed.strip_prefix("- ") {
                checks.push(item.trim().to_string());
            }
            continue;
        }
        if let Some((number, rest)) = trimmed.split_once('.')
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
        {
            let step = rest.trim();
            if !step.is_empty() {
                steps.push(step.to_string());
            }
        }
    }
    let mut problems = Vec::new();
    if model.is_empty() {
        problems.push("modello must not be empty");
    }
    if kind.is_empty() {
        problems.push("tipo must not be empty");
    }
    if files.is_empty() {
        problems.push("file must list at least one file");
    }
    if goal.is_empty() {
        problems.push("GOAL must not be empty");
    }
    if steps.is_empty() {
        problems.push("the order needs numbered steps");
    }
    if checks.is_empty() {
        problems.push("CHECK needs at least one bullet");
    }
    if !problems.is_empty() {
        return Err(format!("{source_path}: {}", problems.join("; ")));
    }
    Ok(Order {
        role,
        model,
        kind,
        files,
        reads,
        base,
        goal,
        steps,
        checks,
        source_path: source_path.to_string(),
    })
}

/// TeamSwarm gate steps whose `quando` matches one of the touched files.
pub fn matching_gate_steps<'a>(
    config: &'a crate::config::SwarmConfig,
    files: &[String],
) -> Vec<&'a crate::config::GateStep> {
    config
        .cancello
        .iter()
        .filter(|step| files.iter().any(|file| quando_matches(&step.quando, file)))
        .collect()
}

/// Small matcher for the regex forms used by TeamSwarm `quando` fields:
/// `\.rs$`, `^crates/.*\.rs$`, `\.(ts|tsx)$`, plain substrings, and `.*`.
pub fn quando_matches(pattern: &str, path: &str) -> bool {
    let anchored_start = pattern.starts_with('^');
    let anchored_end = pattern.ends_with('$');
    let core = pattern
        .trim_start_matches('^')
        .trim_end_matches('$')
        .replace("\\.", ".")
        .replace(".*", "*");
    if core.is_empty() {
        return true;
    }
    if let Some(open) = core.find('(')
        && let Some(close) = core[open..].find(')')
        && core[open..].contains('|')
    {
        let prefix = &core[..open];
        let alternatives = &core[open + 1..open + close];
        let suffix = &core[open + close + 1..];
        return alternatives.split('|').any(|alt| {
            let mut candidate = format!("{prefix}{alt}{suffix}");
            if !anchored_start {
                candidate = format!("*{candidate}");
            }
            if !anchored_end {
                candidate = format!("{candidate}*");
            }
            glob_match(&candidate, path)
        });
    }
    let mut candidate = core;
    if !anchored_start {
        candidate = format!("*{candidate}");
    }
    if !anchored_end {
        candidate = format!("{candidate}*");
    }
    glob_match(&candidate, path)
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Expand `{files}`, `{copia}` and `{repo}` in one gate command.
pub fn expand_gate_command(
    command: &[String],
    files: &[String],
    copy: &str,
    repo: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    for part in command {
        if part == "{files}" {
            out.extend(files.iter().cloned());
        } else {
            out.push(part.replace("{copia}", copy).replace("{repo}", repo));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{GateStep, SwarmConfig};

    const ORDER: &str = "---\nmodello: auto\ntipo: file\nfile:\n  - src/a.rs\n  - src/a.test.rs\nleggi:\n  - src/b.rs\n---\nGOAL: add a test.\n\n1. Create `src/a.rs`.\n2. Add a test.\n\nCHECK:\n- only those files changed\n- no unwrap\n";

    #[test]
    fn parses_front_matter_goal_steps_and_checks() {
        let order = parse_order("docs/squadra/giro-1/my-role.md", ORDER).unwrap();
        assert_eq!(order.role, "my-role");
        assert_eq!(order.model, "auto");
        assert_eq!(order.kind, "file");
        assert_eq!(order.files, vec!["src/a.rs", "src/a.test.rs"]);
        assert_eq!(order.reads, vec!["src/b.rs"]);
        assert_eq!(order.goal, "add a test.");
        assert_eq!(order.steps.len(), 2);
        assert_eq!(order.checks.len(), 2);
    }

    #[test]
    fn role_names_follow_teamswarm_rules() {
        assert!(valid_role_name("provider-keys"));
        assert!(valid_role_name("r1"));
        assert!(!valid_role_name("Provider_Keys"));
        assert!(!valid_role_name("-bad"));
        assert!(!valid_role_name(&"a".repeat(21)));
        assert!(parse_order("docs/squadra/giro-1/MyRole.md", ORDER).is_err());
    }

    #[test]
    fn vague_or_incomplete_orders_are_refused() {
        let no_goal = ORDER.replace("GOAL: add a test.", "");
        assert!(parse_order("r.md", &no_goal).is_err());
        let no_steps = ORDER.replace("1. Create `src/a.rs`.\n2. Add a test.\n", "");
        assert!(parse_order("r.md", &no_steps).is_err());
        let no_checks = ORDER.replace("- only those files changed\n- no unwrap\n", "");
        assert!(parse_order("r.md", &no_checks).is_err());
        let no_files = ORDER.replace("file:\n  - src/a.rs\n  - src/a.test.rs\n", "file: []\n");
        assert!(parse_order("r.md", &no_files).is_err());
    }

    #[test]
    fn gate_expansion_and_common_quando_forms() {
        assert!(quando_matches("\\.rs$", "src/a.rs"));
        assert!(!quando_matches("\\.rs$", "src/a.ts"));
        assert!(quando_matches("^crates/.*\\.rs$", "crates/a/b.rs"));
        assert!(quando_matches("\\.(ts|tsx)$", "ui/a.tsx"));
        assert!(!quando_matches("\\.(ts|tsx)$", "ui/a.rs"));
        let config = SwarmConfig {
            cancello: vec![GateStep {
                nome: "rustfmt".into(),
                quando: "\\.rs$".into(),
                comando: vec!["rustfmt".into(), "--check".into(), "{files}".into()],
                secondi: Some(60),
                fuori: false,
            }],
            ..SwarmConfig::default()
        };
        let steps = matching_gate_steps(&config, &["src/a.rs".to_string()]);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].nome, "rustfmt");
        let expanded = expand_gate_command(
            &steps[0].comando,
            &["src/a.rs".to_string()],
            "/copy",
            "/repo",
        );
        assert_eq!(expanded, vec!["rustfmt", "--check", "src/a.rs"]);
    }
}
