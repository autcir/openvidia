//! Whole rounds against a stand-in for OpenCode: a shell script that edits files.

#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;

use super::*;

struct Project {
    dir: tempfile::TempDir,
}

const CHECK: &str = r#"{"check": [{"name": "sum", "when": ["a.txt"], "command": ["grep", "-q", "good", "a.txt"]}]}"#;

fn order(file: &str) -> String {
    format!("---\nfiles: {file}\n---\nGOAL: write good.\n1. Write it.\nCHECK:\n- it says good\n")
}

impl Project {
    fn new(config: &str, orders: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let project = Self { dir };
        let repo = project.repo();
        fs::create_dir_all(repo.join(".openvidia")).unwrap();
        fs::create_dir_all(repo.join("round")).unwrap();
        fs::write(repo.join(config::FILE), config).unwrap();
        fs::write(repo.join("a.txt"), "bad\n").unwrap();
        fs::write(repo.join("b.txt"), "bad\n").unwrap();
        for (role, text) in orders {
            fs::write(repo.join("round").join(format!("{role}.md")), text).unwrap();
        }
        copy::git(&repo, &["init", "-q"]).unwrap();
        copy::git(&repo, &["add", "-A"]).unwrap();
        let who = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@localhost",
            "-c",
            "commit.gpgsign=false",
        ];
        copy::git(&repo, &[&who[..], &["commit", "-qm", "start"]].concat()).unwrap();
        project
    }

    fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn load(&self) -> Result<Round, String> {
        Round::load_in(&self.repo().join("round"), &self.dir.path().join("cache"))
    }

    /// `script` runs in the copy, as OpenCode would. `$turn` counts its turns.
    fn run(&self, script: &str) -> Result<BTreeMap<String, Outcome>, String> {
        let program = self.dir.path().join("opencode");
        let text = format!(
            "#!/bin/sh\nturn=$(cat .opencode/turn 2>/dev/null || echo 0); turn=$((turn + 1)); echo $turn > .opencode/turn\n{script}\n"
        );
        fs::write(&program, text).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        self.load()?.run(&Options {
            program: program.to_string_lossy().into_owned(),
            parallel: 2,
            limit: Duration::from_secs(20),
            again: false,
        })
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.repo().join(file)).unwrap()
    }
}

#[test]
fn a_failed_check_goes_back_to_the_worker_and_the_fix_is_applied() {
    let project = Project::new(CHECK, &[("one", &order("a.txt"))]);
    let results = project
        .run(r#"if [ $turn = 1 ]; then echo wrong > a.txt; else case "$*" in *"The check \`sum\`"*) echo good > a.txt;; esac; fi"#)
        .unwrap();
    let one = &results["one"];
    assert_eq!(
        (one.status, one.attempts),
        (Status::Applied, 2),
        "{}",
        one.detail
    );
    assert_eq!(one.checks, ["sum"]);
    assert_eq!(project.read("a.txt"), "good\n");
    assert!(
        project
            .read("round/REPORT.md")
            .contains("one: applied a.txt (passed: sum)")
    );
    assert!(!project.load().unwrap().state.join("copies/one").exists());

    // The second run has nothing to do, even if the files are not committed yet.
    let again = project.run("echo never > a.txt").unwrap();
    assert_eq!(again["one"].attempts, 2);
    assert_eq!(project.read("a.txt"), "good\n");
}

#[test]
fn changes_outside_the_order_never_arrive() {
    let project = Project::new(CHECK, &[("one", &order("a.txt"))]);
    let results = project
        .run("echo good > a.txt; echo taken > b.txt; mkdir -p new; echo x > new/c.txt")
        .unwrap();
    assert_eq!(results["one"].status, Status::Applied);
    assert_eq!(results["one"].outside, ["b.txt", "new/c.txt"]);
    assert_eq!(project.read("b.txt"), "bad\n");
    assert!(!project.repo().join("new").exists());
}

#[test]
fn a_change_that_never_passes_is_left_out_with_its_patch() {
    let project = Project::new(CHECK, &[("one", &order("a.txt")), ("two", &order("b.txt"))]);
    let results = project
        .run(r#"case "$*" in *team-one*) echo $turn > a.txt;; *) echo good > b.txt;; esac"#)
        .unwrap();
    assert_eq!(
        (results["one"].status, results["one"].attempts),
        (Status::Failed, 3)
    );
    assert_eq!(project.read("a.txt"), "bad\n");
    let patch = fs::read_to_string(project.load().unwrap().state.join("one.patch")).unwrap();
    assert!(patch.contains("+3"), "{patch}");
    // No check names b.txt, and the report says so.
    assert!(line(&results["two"]).starts_with("applied, NO CHECK covers b.txt"));
}

#[test]
fn a_model_error_is_reported_without_more_attempts() {
    let project = Project::new(CHECK, &[("one", &order("a.txt"))]);
    let results = project
        .run(r#"echo '{"type":"error","error":{"data":{"message":"no key left"}}}'; exit 1"#)
        .unwrap();
    assert_eq!(results["one"].attempts, 1);
    assert_eq!(
        results["one"].detail,
        "the model did not answer: no key left"
    );
}

#[test]
fn what_a_check_writes_is_not_part_of_the_change() {
    let config = r#"{"check": [{"name": "dirty", "command": ["sh", "-c", "echo x > junk; echo x > b.txt; test -d lib/inner && grep -q good a.txt"]}], "link": ["lib"]}"#;
    let project = Project::new(config, &[("one", &order("a.txt"))]);
    fs::create_dir_all(project.repo().join("lib/inner")).unwrap();
    let results = project
        .run("if [ $turn = 1 ]; then echo no > a.txt; else echo good > a.txt; fi")
        .unwrap();
    let one = &results["one"];
    assert_eq!(
        (one.status, one.attempts),
        (Status::Applied, 2),
        "{}",
        one.detail
    );
    assert!(one.outside.is_empty(), "{:?}", one.outside);
    assert!(project.repo().join("lib/inner").is_dir());
}

#[test]
fn a_round_does_not_start_on_uncommitted_files_it_would_change() {
    let project = Project::new(CHECK, &[("one", &order("a.txt"))]);
    fs::write(project.repo().join("b.txt"), "mine\n").unwrap();
    fs::write(project.repo().join("a.txt"), "mine\n").unwrap();
    let error = project.run("echo good > a.txt").unwrap_err();
    assert!(error.ends_with("the orders touch them: a.txt"), "{error}");
    assert_eq!(project.read("a.txt"), "mine\n");
}

#[test]
fn two_orders_on_one_file_are_refused() {
    let project = Project::new(CHECK, &[("one", &order("a.txt")), ("two", &order("?.txt"))]);
    let error = project.load().err().unwrap();
    assert_eq!(error, "one and two can change the same file");
}
