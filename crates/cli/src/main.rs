//! Shared checks for Rust workspaces.
use std::{
    env, fs,
    path::Path,
    process::{Command, ExitCode},
};
use xtask::toml;
mod deps;
mod lint;

const HELP: &str = "forgecheck [--root DIR] COMMAND
  spec check [--require-text] validate either supported registry format
  spec uncovered DOCUMENT   list uncovered sentences in a paged/line registry
  deps list | deps check    print or enforce the resolved dependency inventory
  lint [unsafe|os]          enforce configured Rust source policies
  check --tier NAME         run a tier from forgecheck.toml
  provenance ARGS...        run the provenance scanner
  xtask ARGS...             run an extended workspace check";

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("forgecheck: {message}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<ExitCode, String> {
    let mut args = env::args().skip(1).peekable();
    if args.peek().is_some_and(|s| s == "--root") {
        args.next();
        let root = args.next().ok_or("missing directory")?;
        env::set_current_dir(&root).map_err(|e| format!("{root}: {e}"))?;
    }
    let args: Vec<_> = args.collect();
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["load-child"] => Ok(ExitCode::from(xtask::load::child())),
        ["--help" | "-h"] => {
            println!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        ["--version"] => {
            println!("forgecheck {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        ["spec", rest @ ..] => spec(rest),
        ["lint"] => lint::run(None),
        ["lint", name @ ("unsafe" | "os")] => lint::run(Some(name)),
        ["deps", "list"] => deps::run(false),
        ["deps", "check"] => deps::run(true),
        ["check", "--tier", tier] => tier_check(tier),
        ["xtask", ..] => Ok(ExitCode::from(xtask::run::run(
            args.get(1..).unwrap_or_default(),
        ))),
        ["provenance", ..] => {
            let out = provenance_scan::cli::run(args.get(1..).unwrap_or_default(), Path::new("."));
            print!("{}", out.stdout);
            eprint!("{}", out.stderr);
            Ok(ExitCode::from(out.code))
        }
        _ => Err(HELP.into()),
    }
}

fn spec(args: &[&str]) -> Result<ExitCode, String> {
    let registry = "spec-coverage/documents.tsv";
    let text = fs::read_to_string(registry).map_err(|e| format!("{registry}: {e}"))?;
    if text.trim().is_empty() {
        return Err("empty specification registry".into());
    }
    if !text.starts_with("name\tkind\t") {
        if !matches!(args, ["check"] | ["check", "--require-text"]) {
            return Err("section registries support 'spec check'".into());
        }
        return Ok(section_spec::disk::run(Path::new("."), args.len() == 2));
    }
    let args = if args == ["check", "--require-text"] {
        &["check"][..]
    } else {
        args
    };
    if !matches!(args, ["check"] | ["uncovered", _] | ["quote", _]) {
        return Err(HELP.into());
    }
    let args: Vec<_> = args.iter().map(|s| s.to_string()).collect();
    let out = spec_coverage::cli::run(&args, &spec_coverage::DiskTree::new("."));
    print!("{}", out.stdout);
    eprint!("{}", out.stderr);
    Ok(ExitCode::from(out.code))
}

fn config() -> Result<toml::Table, String> {
    let text =
        fs::read_to_string("forgecheck.toml").map_err(|e| format!("forgecheck.toml: {e}"))?;
    toml::parse(&text).map_err(|e| e.to_string())
}

fn tier_check(tier: &str) -> Result<ExitCode, String> {
    let config = config()?;
    let steps = config
        .table("tiers")
        .and_then(|t| t.get(tier))
        .and_then(toml::Value::as_array)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing or empty tier {tier}"))?;
    for step in steps {
        let argv = step
            .as_array()
            .ok_or("expected an array of arguments")?
            .iter()
            .map(|v| v.as_str().ok_or("expected string argument"))
            .collect::<Result<Vec<_>, _>>()?;
        let (program, args) = argv.split_first().ok_or("empty command")?;
        eprintln!("== {}", argv.join(" "));
        let mut command = if *program == "forgecheck" {
            if args.first() == Some(&"check") {
                return Err("recursive tier".into());
            }
            Command::new(env::current_exe().map_err(|e| e.to_string())?)
        } else {
            Command::new(program)
        };
        let status = command
            .args(args)
            .status()
            .map_err(|e| format!("{program}: {e}"))?;
        if !status.success() {
            return Ok(ExitCode::FAILURE);
        }
    }
    Ok(ExitCode::SUCCESS)
}
