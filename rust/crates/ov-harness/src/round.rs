//! Discovery of TeamSwarm rounds and orders in a project tree.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::order::{Order, parse_order};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoadedOrder {
    pub role: String,
    pub path: String,
    pub order: Option<Order>,
    pub error: Option<String>,
}

impl LoadedOrder {
    pub fn is_valid(&self) -> bool {
        self.order.is_some() && self.error.is_none()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Round {
    pub id: String,
    pub dir: String,
    pub orders: Vec<LoadedOrder>,
}

impl Round {
    pub fn valid_count(&self) -> usize {
        self.orders.iter().filter(|o| o.is_valid()).count()
    }

    pub fn error_count(&self) -> usize {
        self.orders.iter().filter(|o| !o.is_valid()).count()
    }

    pub fn find(&self, role: &str) -> Option<&LoadedOrder> {
        self.orders.iter().find(|o| o.role == role)
    }
}

fn round_number(name: &str) -> Option<u32> {
    name.strip_prefix("giro-")?.parse::<u32>().ok()
}

/// Discover `<project>/<giri>/giro-*/<role>.md`, sorted by round number.
/// `RAPPORTO.md` and hidden files are local run output, not orders.
pub fn discover_rounds(project_root: &Path, giri: &str) -> Vec<Round> {
    let root = project_root.join(giri);
    let mut dirs: Vec<(u32, String, PathBuf)> = Vec::new();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(number) = round_number(&name) {
            dirs.push((number, name, path));
        }
    }
    dirs.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut rounds = Vec::new();
    for (_, name, dir) in dirs {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("md"))
            .filter(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name != "RAPPORTO.md" && !name.starts_with('.'))
            })
            .collect();
        files.sort();
        let mut orders = Vec::new();
        for file in files {
            let path_text = file.to_string_lossy().into_owned();
            let role = file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let loaded = match std::fs::read_to_string(&file) {
                Ok(text) => match parse_order(&path_text, &text) {
                    Ok(order) => LoadedOrder {
                        role: order.role.clone(),
                        path: path_text,
                        order: Some(order),
                        error: None,
                    },
                    Err(error) => LoadedOrder {
                        role,
                        path: path_text,
                        order: None,
                        error: Some(error),
                    },
                },
                Err(error) => LoadedOrder {
                    role,
                    path: path_text,
                    order: None,
                    error: Some(format!("cannot read order: {error}")),
                },
            };
            orders.push(loaded);
        }
        rounds.push(Round {
            id: name,
            dir: dir.to_string_lossy().into_owned(),
            orders,
        });
    }
    rounds
}

pub fn find_round<'a>(rounds: &'a [Round], id: &str) -> Option<&'a Round> {
    rounds.iter().find(|round| round.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_order(root: &Path, giro: &str, role: &str, valid: bool) {
        let dir = root.join("docs").join("squadra").join(giro);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{role}.md"));
        if valid {
            let text = format!(
                "---\nmodello: auto\ntipo: file\nfile:\n  - src/a.rs\n---\nGOAL: {role}\n\n1. Do it.\n\nCHECK:\n- file exists\n"
            );
            std::fs::write(path, text).unwrap();
        } else {
            std::fs::write(path, "not an order").unwrap();
        }
    }

    #[test]
    fn rounds_are_sorted_and_reports_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        write_order(dir.path(), "giro-2", "beta", true);
        write_order(dir.path(), "giro-10", "old", true);
        write_order(dir.path(), "giro-1", "alpha", true);
        write_order(dir.path(), "giro-1", "broken", false);
        std::fs::write(dir.path().join("docs/squadra/giro-1/RAPPORTO.md"), "report").unwrap();
        let rounds = discover_rounds(dir.path(), "docs/squadra");
        let ids: Vec<&str> = rounds.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["giro-1", "giro-2", "giro-10"]);
        let first = find_round(&rounds, "giro-1").unwrap();
        assert_eq!(first.orders.len(), 2);
        assert_eq!(first.valid_count(), 1);
        assert_eq!(first.error_count(), 1);
        assert!(first.find("alpha").unwrap().is_valid());
        assert!(!first.find("broken").unwrap().is_valid());
    }

    #[test]
    fn missing_giri_is_empty_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(discover_rounds(dir.path(), "missing").is_empty());
    }
}
