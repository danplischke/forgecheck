//! Shared checks for Rust workspaces.
use std::{
    env, fs,
    io::Write,
    path::Path,
    process::{Command, ExitCode},
};
use xtask::toml;
mod analysis;
mod context;
mod deps;
mod evidence;
mod execution;
mod impact;
mod legacy;
mod lint;
mod registry;
mod runner;
mod store;

const HELP: &str = "forgecheck [--root DIR] COMMAND [--json]
  spec check [--require-text] validate either supported registry format
  spec uncovered DOCUMENT   list uncovered sentences in a paged/line registry
  deps list | deps check    print or enforce the resolved dependency inventory
  lint [unsafe|os]          enforce configured Rust source policies
  verify [ID | --impacted] | explain ID | report | impact | next   [--json]
  check [--tier NAME]         run a tier from forgecheck.toml
  provenance ARGS...        run the provenance scanner
  xtask ARGS...             run an extended workspace check";

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            if env::args().next_back().as_deref() == Some("--json")
                && let Ok(quoted) = evidence::quote(&message)
            {
                println!(r#"{{"error":{quoted}}}"#);
            }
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
    let mut words: Vec<_> = args.iter().map(String::as_str).collect();
    // Check before dispatch, including JSON and explicit tiers. Removing a
    // registry must not silently turn a requirements gate into a command list.
    if matches!(
        words.first(),
        Some(&("check" | "verify" | "report" | "impact" | "next" | "explain"))
    ) && !Path::new("requirements.toml").is_file()
        && (Path::new("target/forgecheck/native-registry").exists()
            || (!Path::new("spec-coverage/documents.tsv").is_file()
                && Path::new("forgecheck.toml").exists()
                && registry::Policy::load()?.ratchet))
    {
        return Err("required requirements.toml is missing".into());
    }
    let json = words.last() == Some(&"--json");
    if json {
        words.pop();
        let structured = matches!(
            words.first(),
            Some(&("verify" | "report" | "impact" | "next" | "explain"))
        ) || (words == ["check"] && Path::new("requirements.toml").is_file());
        if !structured {
            let result = Command::new(env::current_exe().map_err(|e| e.to_string())?)
                .args(&words)
                .output()
                .map_err(|e| e.to_string())?;
            let code = result
                .status
                .code()
                .and_then(|c| u8::try_from(c).ok())
                .unwrap_or(2);
            let stdout = evidence::quote(&String::from_utf8_lossy(&result.stdout))?;
            let stderr = evidence::quote(&String::from_utf8_lossy(&result.stderr))?;
            println!(r#"{{"exit_code":{code},"stdout":{stdout},"stderr":{stderr}}}"#);
            return Ok(ExitCode::from(code));
        }
    }
    match words.as_slice() {
        [cmd @ ("verify" | "report" | "impact" | "next")] => evidence::run(cmd, None, json),
        ["verify", "--impacted"] => evidence::run("selective", None, json),
        [cmd @ ("verify" | "explain"), id] => evidence::run(cmd, Some(id), json),
        ["check"] if Path::new("requirements.toml").is_file() => {
            if Path::new("forgecheck.toml").is_file()
                && config()?
                    .table("tiers")
                    .is_some_and(|t| t.get("fast").is_some())
            {
                let code = tier_check("fast", json)?;
                if code != ExitCode::SUCCESS {
                    return Err("fast quality tier failed".into());
                }
            }
            evidence::run("verify", None, json)
        }
        ["check"] => tier_check("fast", false),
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
        ["check", "--tier", tier] => tier_check(tier, false),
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

fn tier_check(tier: &str, capture: bool) -> Result<ExitCode, String> {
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
        let status = if capture {
            let result = command
                .args(args)
                .output()
                .map_err(|e| format!("{program}: {e}"))?;
            let mut log = std::io::stderr().lock();
            log.write_all(&result.stdout)
                .and_then(|_| log.write_all(&result.stderr))
                .map_err(|e| e.to_string())?;
            result.status
        } else {
            command
                .args(args)
                .status()
                .map_err(|e| format!("{program}: {e}"))?
        };
        if !status.success() {
            return Ok(ExitCode::FAILURE);
        }
    }
    Ok(ExitCode::SUCCESS)
}
