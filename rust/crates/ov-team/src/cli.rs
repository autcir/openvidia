//! `openvidia-rs team <command>`.

use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::round::{self, Options, Round, Status};
use crate::{config, copy, worker};

const HELP: &str = "Run several OpenCode workers on one Git project, each on its own copy.

USAGE:
    openvidia-rs team init                 write .openvidia/team.json with the project's checks
    openvidia-rs team check <folder>       read the orders of a round, start nothing
    openvidia-rs team run <folder>         run the round
    openvidia-rs team status <folder>      show the saved results

OPTIONS of `run`:
    --parallel N    workers at the same time, 1 to 8 (default 3)
    --minutes N     time limit of one attempt, 1 to 120 (default 15)
    --again         run also the orders that are already applied

A round is a folder of Markdown orders. See docs/TEAM.md.
";

/// Runs the command and returns its exit code: 0 done, 1 problem, 2 wrong usage.
pub fn run(args: &[String], port: u16) -> i32 {
    let command = match parse(args) {
        Ok(command) => command,
        Err(problem) => {
            eprintln!("{problem}\n\n{HELP}");
            return 2;
        }
    };
    let result = match command {
        Command::Help => {
            print!("{HELP}");
            Ok(true)
        }
        Command::Init => init(),
        Command::Check(folder) => check(&folder),
        Command::Status(folder) => status(&folder),
        Command::Run { folder, options } => run_round(&folder, &options, port),
    };
    match result {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(problem) => {
            eprintln!("{problem}");
            1
        }
    }
}

enum Command {
    Help,
    Init,
    Check(PathBuf),
    Status(PathBuf),
    Run { folder: PathBuf, options: Options },
}

fn parse(args: &[String]) -> Result<Command, String> {
    let Some((name, rest)) = args.split_first() else {
        return Ok(Command::Help);
    };
    let mut options = Options {
        program: worker::program(),
        parallel: 3,
        limit: Duration::from_secs(15 * 60),
        again: false,
    };
    let mut folder = None;
    let mut rest = rest.iter();
    let is_run = name == "run";
    while let Some(arg) = rest.next() {
        let mut number = |most: u64| {
            rest.next()
                .and_then(|value| value.parse::<u64>().ok())
                .filter(|value| (1..=most).contains(value))
                .ok_or_else(|| format!("{arg} needs a number from 1 to {most}"))
        };
        match arg.as_str() {
            "--parallel" if is_run => options.parallel = usize::try_from(number(8)?).unwrap_or(1),
            "--minutes" if is_run => options.limit = Duration::from_secs(number(120)? * 60),
            "--again" if is_run => options.again = true,
            "--help" | "-h" => return Ok(Command::Help),
            other if other.starts_with('-') || folder.is_some() => {
                return Err(format!("unknown argument: {other}"));
            }
            other => folder = Some(PathBuf::from(other)),
        }
    }
    let need =
        |folder: Option<PathBuf>| folder.ok_or_else(|| format!("`team {name}` needs a folder"));
    match name.as_str() {
        "help" | "--help" | "-h" => Ok(Command::Help),
        "init" if folder.is_none() => Ok(Command::Init),
        "check" => Ok(Command::Check(need(folder)?)),
        "status" => Ok(Command::Status(need(folder)?)),
        "run" => Ok(Command::Run {
            folder: need(folder)?,
            options,
        }),
        other => Err(format!("unknown command: team {other}")),
    }
}

fn init() -> Result<bool, String> {
    let repo = copy::top_level(Path::new("."))?;
    let path = repo.join(config::FILE);
    if path.exists() {
        return Err(format!("{} is already there", path.display()));
    }
    let write = || {
        std::fs::create_dir_all(repo.join(".openvidia"))?;
        std::fs::write(&path, config::suggested(&repo))
    };
    write().map_err(|error| format!("{}: {error}", path.display()))?;
    println!(
        "Written {}.\nRead it: these commands decide whether a change is taken.",
        path.display()
    );
    Ok(true)
}

fn check(folder: &Path) -> Result<bool, String> {
    let round = Round::load(folder)?;
    for order in &round.orders {
        println!(
            "{}: {} -> {}",
            order.role,
            order.model,
            order.files.join(", ")
        );
        for word in order.vague_words() {
            println!("  warning: \"{word}\" leaves the worker a choice. Say exactly what to do.");
        }
        let literal: Vec<String> = order.files.clone();
        if !round
            .config
            .check
            .iter()
            .any(|check| check.covers(&literal))
        {
            println!("  warning: no check in {} covers these files", config::FILE);
        }
    }
    Ok(true)
}

fn status(folder: &Path) -> Result<bool, String> {
    let round = Round::load(folder)?;
    let mut done = true;
    for order in &round.orders {
        let saved = round.saved(order);
        done &= saved
            .as_ref()
            .is_some_and(|outcome| outcome.status == Status::Applied);
        let text = saved.map_or_else(|| "not run".to_string(), |outcome| round::line(&outcome));
        println!("{}: {text}", order.role);
    }
    Ok(done)
}

fn run_round(folder: &Path, options: &Options, port: u16) -> Result<bool, String> {
    let round = Round::load(folder)?;
    worker::check_version(&options.program)?;
    let uses_proxy = |order: &crate::order::Order| order.model.starts_with("openvidia/");
    if round.orders.iter().any(uses_proxy) {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        TcpStream::connect_timeout(&address, Duration::from_secs(1)).map_err(|_| {
            format!("OpenVidia does not answer on port {port}. Start it with `openvidia-rs`")
        })?;
    }
    let results = round.run(options)?;
    let applied = results
        .values()
        .filter(|outcome| outcome.status == Status::Applied)
        .count();
    println!(
        "{applied} of {} orders applied. Nothing is committed: read `git diff`.\nReport: {}",
        round.orders.len(),
        round.folder.join(round::REPORT).display()
    );
    Ok(applied == round.orders.len())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Result<Command, String> {
        parse(
            &line
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn options_are_read_and_wrong_ones_are_refused() {
        let Ok(Command::Run { folder, options }) = parsed("run r --parallel 2 --minutes 5 --again")
        else {
            unreachable!("a valid line was refused");
        };
        assert_eq!(folder, PathBuf::from("r"));
        assert_eq!(
            (options.parallel, options.limit.as_secs(), options.again),
            (2, 300, true)
        );
        for line in [
            "run",
            "run r s",
            "run r --parallel 9",
            "run r --minutes",
            "check r --again",
            "init r",
            "fly",
        ] {
            assert!(parsed(line).is_err(), "{line}");
        }
        assert!(matches!(parsed(""), Ok(Command::Help)));
    }
}
