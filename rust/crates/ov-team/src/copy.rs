//! Git work: one clone for each worker, and the patch that comes back from it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::order::Order;

/// Settings of the user that could run programs or change the patch format.
const PLAIN: [&str; 6] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.quotePath=false",
];

pub fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    git_with_input(dir, args, &[])
}

fn git_with_input(dir: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>, String> {
    let fail = |error: &dyn std::fmt::Display| {
        format!("git {}: {error}", args.first().copied().unwrap_or_default())
    };
    let mut child = Command::new("git")
        .args(PLAIN)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| fail(&error))?;
    if let Some(mut stdin) = child.stdin.take() {
        // A command that stops reading early explains itself on stderr.
        let _ = stdin.write_all(input);
    }
    let output = child.wait_with_output().map_err(|error| fail(&error))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(fail(&String::from_utf8_lossy(&output.stderr).trim()))
    }
}

fn names(output: &[u8]) -> Vec<String> {
    output
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect()
}

pub fn top_level(dir: &Path) -> Result<PathBuf, String> {
    let output = git(dir, &["rev-parse", "--show-toplevel"])?;
    Ok(PathBuf::from(String::from_utf8_lossy(&output).trim()))
}

/// Files with changes that are not committed, new ones included.
pub fn uncommitted(repo: &Path) -> Result<Vec<String>, String> {
    let mut files = names(&git(
        repo,
        &["diff", "--name-only", "--no-renames", "-z", "HEAD"],
    )?);
    files.extend(names(&git(
        repo,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?));
    Ok(files)
}

pub struct Copy {
    pub dir: PathBuf,
}

pub struct Change {
    pub files: Vec<String>,
    /// Files outside the order. They were put back.
    pub outside: Vec<String>,
    pub patch: Vec<u8>,
}

impl Copy {
    /// Clones the last commit. The clone has no remote, so nothing can be pushed.
    pub fn create(repo: &Path, dir: PathBuf) -> Result<Self, String> {
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        }
        let (from, to) = (repo.to_string_lossy(), dir.to_string_lossy());
        git(repo, &["clone", "--quiet", "--shared", "--", &from, &to])?;
        let copy = Self { dir };
        git(&copy.dir, &["remote", "remove", "origin"])?;
        let info = copy.dir.join(".git/info");
        std::fs::create_dir_all(&info)
            .and_then(|()| std::fs::write(info.join("exclude"), "/.opencode/\n"))
            .map_err(|error| format!("{}: {error}", info.display()))?;
        Ok(copy)
    }

    /// Stages what belongs to the order and puts everything else back.
    pub fn collect(&self, order: &Order) -> Result<Change, String> {
        git(&self.dir, &["add", "--all"])?;
        let changed = names(&git(
            &self.dir,
            &[
                "diff",
                "--cached",
                "--name-only",
                "--no-renames",
                "-z",
                "HEAD",
            ],
        )?);
        let (files, outside): (Vec<_>, Vec<_>) =
            changed.into_iter().partition(|file| order.owns(file));
        if !outside.is_empty() {
            let mut args = vec![
                "--literal-pathspecs",
                "restore",
                "--source=HEAD",
                "--staged",
                "--worktree",
                "--",
            ];
            args.extend(outside.iter().map(String::as_str));
            git(&self.dir, &args)?;
        }
        let patch = git(
            &self.dir,
            &[
                "diff",
                "--cached",
                "--binary",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD",
            ],
        )?;
        Ok(Change {
            files,
            outside,
            patch,
        })
    }

    /// Drops what the checks wrote. The staged change stays.
    pub fn reset_to_staged(&self) -> Result<(), String> {
        git(&self.dir, &["checkout-index", "--all", "--force"])?;
        git(&self.dir, &["clean", "-fdq"]).map(drop)
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        // A leftover copy is removed by the next run of the same order.
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Applies a patch to the working tree, whole or not at all.
pub fn apply(repo: &Path, patch: &[u8]) -> Result<(), String> {
    git_with_input(repo, &["apply", "--whitespace=nowarn", "-"], patch).map(drop)
}
