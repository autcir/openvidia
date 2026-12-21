//! TeamSwarm paths and simple process helpers shared by the native CLI.
//!
//! The native harness keeps the same files and cache layout as the Node
//! TeamSwarm (`~/.cache/teamswarm`, `.teamswarm`, `.squadra`), so existing
//! projects, skills and systemd timers keep working during the migration.

use std::path::{Path, PathBuf};

pub const NOME: &str = "teamswarm";
pub const NOME_VECCHIO: &str = "squadra";

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `~/.cache/teamswarm` or the legacy `~/.cache/squadra` when only that exists.
pub fn cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("TEAMSWARM_CACHE_DIR") {
        return PathBuf::from(dir);
    }
    let home = home_dir();
    let nuova = home.join(".cache").join(NOME);
    let vecchia = home.join(".cache").join(NOME_VECCHIO);
    if !nuova.exists() && vecchia.exists() {
        vecchia
    } else {
        nuova
    }
}

/// Project rule folders from the most general to the most specific.
pub fn project_folders(repo: &Path) -> Vec<PathBuf> {
    let home = home_dir();
    vec![
        home.join(format!(".{NOME_VECCHIO}")),
        home.join(format!(".{NOME}")),
        repo.join(format!(".{NOME_VECCHIO}")),
        repo.join(format!(".{NOME}")),
    ]
}

pub fn run_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .map_err(|error| format!("git {}: {error}", args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git {}: {}", args.join(" "), stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn git_toplevel(dir: &Path) -> Result<PathBuf, String> {
    let text = run_git(dir, &["rev-parse", "--show-toplevel"])?;
    Ok(PathBuf::from(text.trim()))
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

/// Expanded glob used by TeamSwarm orders (`src/*.rs`, `a/**/b`).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    fn rec(p: &[char], t: &[char]) -> bool {
        if p.is_empty() {
            return t.is_empty();
        }
        if p[0] == '*' {
            if p.len() > 1 && p[1] == '*' {
                let rest = &p[2..];
                if rest.first() == Some(&'/') && rec(&rest[1..], t) {
                    return true;
                }
                for index in 0..=t.len() {
                    if rec(rest, &t[index..]) {
                        return true;
                    }
                }
                return false;
            }
            for index in 0..=t.len() {
                if rec(&p[1..], &t[index..]) && !t[..index].contains(&'/') {
                    return true;
                }
            }
            return false;
        }
        if t.is_empty() {
            return false;
        }
        if p[0] == '?' || p[0] == t[0] {
            return rec(&p[1..], &t[1..]);
        }
        false
    }
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    rec(&p, &t)
}

pub fn assigned(path: &str, globs: &[String]) -> bool {
    globs.iter().any(|glob| glob_match(glob, path))
}

pub fn tail_lines(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n")
}

pub fn is_secret_line(text: &str) -> bool {
    let lower = text.to_lowercase();
    let markers = [
        "api_key",
        "apikey",
        "password",
        "passwd",
        "secret",
        "token=",
        "bearer ",
        "sk-",
        "ghp_",
        "github_pat_",
        "private_key",
        "-----begin",
    ];
    markers.iter().any(|marker| lower.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_teamswarm_forms() {
        assert!(glob_match("src/*.rs", "src/a.rs"));
        assert!(!glob_match("src/*.rs", "src/a/b.rs"));
        assert!(glob_match("src/**/b.rs", "src/a/c/b.rs"));
        assert!(glob_match("*.test.mjs", "a.test.mjs"));
        assert!(assigned("src/a.rs", &["src/*.rs".to_string()]));
    }

    #[test]
    fn tail_lines_ignores_blank_lines() {
        assert_eq!(tail_lines("a\n\n b\nc\n", 2), " b\nc");
    }
}
