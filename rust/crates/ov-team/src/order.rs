//! One order: a Markdown file that tells one worker what to change.

use std::path::Path;

use crate::glob;

/// The model the dashboard has selected, with its rotation and fallback.
pub const DEFAULT_MODEL: &str = "openvidia/openvidia";

#[derive(Debug, Clone)]
pub struct Order {
    /// The file name, which is also the name of the worker.
    pub role: String,
    pub model: String,
    pub files: Vec<String>,
    pub read: Vec<String>,
    pub body: String,
    /// The whole file: a changed order runs again.
    pub source: String,
}

/// Wording that leaves the worker a choice. Small models take it badly.
const VAGUE: [&str; 6] = [
    "decide ",
    "consider ",
    "optionally",
    "if you want",
    "your choice",
    "as you prefer",
];

/// A relative path that cannot leave the project.
pub fn is_inside(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Secrets, Git's own files and the files that steer the worker or its checks.
fn is_reserved(path: &str) -> bool {
    let first = path.split('/').next().unwrap_or("");
    [
        ".git",
        ".opencode",
        ".openvidia",
        "opencode.json",
        "opencode.jsonc",
    ]
    .contains(&first)
        || path.split('/').any(|part| part.starts_with(".env"))
}

fn allowed(path: &str) -> bool {
    is_inside(path) && !path.starts_with('*') && !is_reserved(path)
}

impl Order {
    pub fn load(path: &Path) -> Result<Self, String> {
        let role = path
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let text = std::fs::read_to_string(path).map_err(|error| format!("{role}: {error}"))?;
        Self::parse(role, &text).map_err(|problems| {
            problems
                .iter()
                .map(|problem| format!("{role}: {problem}"))
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    pub fn parse(role: &str, text: &str) -> Result<Self, Vec<String>> {
        let source = text.replace("\r\n", "\n");
        let Some((head, body)) = source
            .strip_prefix("---\n")
            .and_then(|rest| rest.split_once("\n---\n"))
        else {
            return Err(vec![
                "it must start with a `---` block that lists `files`".into(),
            ]);
        };
        let mut problems = Vec::new();
        if role.is_empty()
            || role.len() > 20
            || !role
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            problems
                .push("the file name must be 1 to 20 lower case letters, digits or dashes".into());
        }
        let mut order = Self {
            role: role.to_string(),
            model: DEFAULT_MODEL.to_string(),
            files: Vec::new(),
            read: Vec::new(),
            body: body.trim().to_string(),
            source: source.clone(),
        };
        if let Err(problem) = order.read_head(head) {
            problems.push(problem);
        }
        if order.files.is_empty() {
            problems.push("`files` is empty: name the files the worker may change".into());
        }
        for file in order.files.iter().filter(|file| !allowed(file)) {
            problems.push(format!("the worker may not change `{file}`"));
        }
        for file in order.read.iter().filter(|file| !allowed(file)) {
            problems.push(format!("the worker may not read `{file}`"));
        }
        let lines = || order.body.lines().map(str::trim_start);
        if !lines().any(|line| line.starts_with("GOAL:") && line.len() > 6) {
            problems.push("write one `GOAL:` line".into());
        }
        if !lines().any(|line| line.starts_with("1. ")) {
            problems.push("number the steps, starting with `1. `".into());
        }
        if !lines()
            .skip_while(|line| !line.starts_with("CHECK:"))
            .any(|line| line.starts_with("- "))
        {
            problems.push("end with `CHECK:` and at least one `- ` line".into());
        }
        if problems.is_empty() {
            Ok(order)
        } else {
            Err(problems)
        }
    }

    fn read_head(&mut self, head: &str) -> Result<(), String> {
        let mut list = None;
        for line in head.lines().map(str::trim).filter(|line| !line.is_empty()) {
            if let Some(item) = line.strip_prefix("- ") {
                match list {
                    Some("files") => self.files.push(unquote(item)),
                    Some("read") => self.read.push(unquote(item)),
                    _ => return Err(format!("`{line}` belongs to no list")),
                }
                continue;
            }
            let (key, value) = line
                .split_once(':')
                .ok_or_else(|| format!("cannot read `{line}`"))?;
            let value = value.trim();
            list = None;
            match key {
                "model" => {
                    if !value.is_empty() && value != "auto" {
                        self.model = unquote(value);
                    }
                }
                "files" | "read" => {
                    let items = value
                        .trim_start_matches('[')
                        .trim_end_matches(']')
                        .split(',');
                    let items = items.map(unquote).filter(|item| !item.is_empty());
                    if key == "files" {
                        self.files.extend(items);
                        list = Some("files");
                    } else {
                        self.read.extend(items);
                        list = Some("read");
                    }
                }
                other => return Err(format!("unknown key `{other}`: use model, files or read")),
            }
        }
        if self.model.starts_with('-') || !self.model.contains('/') {
            return Err(format!("`{}` is not `provider/model`", self.model));
        }
        Ok(())
    }

    pub fn owns(&self, file: &str) -> bool {
        self.files.iter().any(|entry| glob::matches(entry, file))
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.files
            .iter()
            .any(|a| other.files.iter().any(|b| glob::overlap(a, b)))
    }

    /// Vague words outside code spans.
    pub fn vague_words(&self) -> Vec<&'static str> {
        let prose: String = self.body.split('`').step_by(2).collect();
        let prose = prose.to_lowercase();
        VAGUE
            .into_iter()
            .filter(|word| prose.contains(word))
            .map(str::trim)
            .collect()
    }
}

fn unquote(text: &str) -> String {
    text.trim().trim_matches(['"', '\'']).to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const BODY: &str = "GOAL: fix it.\n\n1. Edit the file.\n\nCHECK:\n- it prints ok\n";

    fn order(head: &str) -> Result<Order, Vec<String>> {
        Order::parse("prices", &format!("---\n{head}\n---\n{BODY}"))
    }

    #[test]
    fn both_list_styles_and_windows_line_ends_are_read() {
        let a = order("files:\n  - a.py\n  - \"b.py\"\nread: [c.py, d.py]").unwrap();
        assert_eq!(
            (a.files, a.read),
            (
                vec!["a.py".into(), "b.py".into()],
                vec!["c.py".into(), "d.py".into()]
            )
        );
        assert_eq!(a.model, DEFAULT_MODEL);
        let text = format!("---\nmodel: x/y\nfiles: a.py\n---\n{BODY}").replace('\n', "\r\n");
        assert_eq!(Order::parse("p", &text).unwrap().model, "x/y");
    }

    #[test]
    fn a_worker_cannot_be_given_files_that_steer_the_run() {
        for file in [
            "../a",
            "/a",
            "C:/a",
            "*.py",
            "**",
            ".git/config",
            ".env.local",
            "app/.env",
            ".openvidia/team.json",
            "opencode.json",
            "a\\b",
        ] {
            assert!(order(&format!("files: {file}")).is_err(), "{file}");
        }
        assert!(order("files: src/*.py").is_ok());
    }

    #[test]
    fn every_problem_is_listed_at_once() {
        let problems = Order::parse("Bad Name", "---\nread: a.py\n---\njust do it").unwrap_err();
        assert_eq!(problems.len(), 5, "{problems:?}");
        assert!(order("files: a.py\nkind: file").is_err());
        assert!(order("files: a.py\nmodel: gpt").is_err());
    }

    #[test]
    fn vague_words_inside_code_do_not_count() {
        let mut order = order("files: a.py").unwrap();
        order.body = "Call `decide x`. Optionally rename it.".into();
        assert_eq!(order.vague_words(), ["optionally"]);
    }
}
