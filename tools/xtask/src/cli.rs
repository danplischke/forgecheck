//! The command line of `xtask`. Phase plan E0, 2.1. Unknown arguments are
//! errors (exit 2).

use crate::error::XtaskError;
use crate::fuzz::Budget;
use crate::linux::Arch;
use crate::tiers::Tier;

/// A parsed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `toolchain`
    Toolchain,
    /// `check --tier <tier> [--target <triple>]`
    Check {
        /// The tier to run.
        tier: Tier,
        /// The value of `--target`, if given.
        target: Option<String>,
    },
    /// `tree-snapshot [--all] <out>`
    TreeSnapshot {
        /// List everything outside `target/` and `.git/`.
        all: bool,
        /// The file the listing is written to.
        out: String,
    },
    /// `clean`
    Clean,
    /// `process`
    Process,
    /// `repo`
    Repo,
    /// `deps`
    Deps,
    /// `fontdata`: packs the data of `pdf-font` from `specs/`.
    Fontdata,
    /// `lint-os`
    LintOs,
    /// `lint-unsafe`
    LintUnsafe,
    /// `lint-keys`: dictionary keys read outside the generated accessors
    /// (`KY001`).
    LintKeys,
    /// `each-commit`: every commit since the start passes (`EC001`).
    EachCommit,
    /// `unsafe-runs`: Miri and the sanitisers over the crates with
    /// `unsafe` (`UR001`).
    UnsafeRuns,
    /// `demos`: the list of demos against 4.9 and the sources (`DM001`).
    Demos,
    /// `demo <gate> | --all`: runs the demos of one gate, or all of them.
    Demo {
        /// The gate; `None` for `--all`.
        gate: Option<String>,
    },
    /// `linux image [--arch arm64|amd64]`
    LinuxImage {
        /// The architecture to build the image for.
        arch: Arch,
    },
    /// `linux [--arch arm64|amd64] -- <xtask arguments>`
    Linux {
        /// The container's architecture.
        arch: Arch,
        /// The `xtask` arguments to run inside it.
        arguments: Vec<String>,
    },
    /// `handoff [--runs <n>] [--variant <name>] [--target <triple>]`
    Handoff {
        /// How often the seed is run.
        runs: u64,
        /// The hand-off the scheduler is built with.
        variant: HandoffVariant,
        /// The value of `--target`, if given.
        target: Option<String>,
    },
    /// `simhash [--target <triple>]`
    Simhash {
        /// The value of `--target`, if given.
        target: Option<String>,
    },
    /// `rasterhash [--target <triple>]`
    Rasterhash {
        /// The value of `--target`, if given.
        target: Option<String>,
    },
    /// `bench [--record [--only <name>]|--compare|--reference]`
    Bench {
        /// What is done with the figures.
        mode: BenchMode,
        /// The one benchmark to measure; all of them without it.
        only: Option<String>,
    },
    /// `size`
    Size,
    /// `ledger check [--phase <p>]`
    LedgerCheck {
        /// The phase that is being closed, if one is.
        phase: Option<String>,
    },
    /// `fuzz --list`
    FuzzList,
    /// `fuzz --all [--runs <n> | --seconds <n>]`: every target but the
    /// demos, side by side (6.9).
    FuzzAll {
        /// How long each target runs.
        budget: Budget,
    },
    /// `fuzz <target> [--runs <n> | --seconds <n>]`
    Fuzz {
        /// The target's name.
        target: String,
        /// How long the run goes on.
        budget: Budget,
    },
    /// `fuzz --keep <target> <input>`: replays the input and, when the
    /// target still fails on it, copies it into the target's regressions
    /// with its corpus manifest line (docs/plan.md, section 6: "every
    /// crash becomes a regression file").
    FuzzKeep {
        /// The target's name.
        target: String,
        /// The input, as given.
        input: String,
    },
    /// `mutants --changed | --full [--crate <name>] | --record | --costs`
    Mutants {
        /// `--unit`: only the unit tests of the mutated crate are run on
        /// each mutant. A mutant that only another test would kill then
        /// survives, so the option can add findings and never hides one.
        unit: bool,
        /// What the command does.
        mode: MutantsMode,
    },
    /// `load-child`: one process of the load generator. `xtask handoff`
    /// starts it; the usage message does not offer it.
    LoadChild,
}

/// What `xtask bench` does with what it measured (phase plan E0, 2.1 and
/// 5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenchMode {
    /// Prints each benchmark's report, one JSON line each.
    Print,
    /// `--record`: prints the rows for the resource ledger.
    Record,
    /// `--compare`: holds the figures against the ledger; the gate.
    Compare,
    /// `--reference`: prints the rows of reference times, or refuses.
    Reference,
}

/// What `xtask mutants` does (phase plan E0, 6.10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutantsMode {
    /// Mutates the lines that differ from the base revision.
    Changed,
    /// Mutates every line, of one package or of the workspace.
    Full {
        /// The value of `--crate`, if given.
        package: Option<String>,
        /// The value of `--file`, if given: only this file is mutated.
        file: Option<String>,
    },
    /// Writes the head of the last clean run as the next base revision.
    Record,
    /// `--costs`: brings the recorded test costs up to the coverage table
    /// of the last run (plan 6.10, "Cost", step A20).
    Costs,
}

/// The hand-off `xtask handoff` runs the simulator with (phase plan E0,
/// 4.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffVariant {
    /// The real hand-off: one task released at a time.
    Real,
    /// Two tasks released and held at a barrier: `HO001` on every run.
    TwoRunning,
    /// Two tasks released, no barrier. A measurement, not a gate.
    Racy,
}

impl HandoffVariant {
    /// The name on the command line, of `xtask` and of `sim` alike.
    pub fn name(self) -> &'static str {
        match self {
            HandoffVariant::Real => "real",
            HandoffVariant::TwoRunning => "two-running",
            HandoffVariant::Racy => "racy-handoff",
        }
    }

    fn parse(name: &str) -> Option<HandoffVariant> {
        [Self::Real, Self::TwoRunning, Self::Racy]
            .into_iter()
            .find(|variant| variant.name() == name)
    }
}

/// How often `handoff` runs the seed when `--runs` is not given.
pub const HANDOFF_RUNS: u64 = 10_000;

/// The commands that exist, for the usage message.
pub const USAGE: &str = "cargo xtask [--root <dir>] toolchain\n\
cargo xtask [--root <dir>] check --tier fast|commit|nightly|oracle [--target <triple>]\n\
cargo xtask [--root <dir>] process\n\
cargo xtask [--root <dir>] repo\n\
cargo xtask [--root <dir>] deps\n\
cargo xtask [--root <dir>] fontdata\n\
cargo xtask [--root <dir>] lint-os\n\
cargo xtask [--root <dir>] lint-unsafe\n\
cargo xtask [--root <dir>] lint-keys\n\
cargo xtask [--root <dir>] demos\n\
cargo xtask [--root <dir>] each-commit\n\
cargo xtask [--root <dir>] unsafe-runs\n\
cargo xtask [--root <dir>] demo <gate> | --all\n\
cargo xtask [--root <dir>] tree-snapshot [--all] <out>\n\
cargo xtask [--root <dir>] clean\n\
cargo xtask [--root <dir>] handoff [--runs <n>] [--variant real|two-running|racy-handoff] [--target <triple>]\n\
cargo xtask [--root <dir>] simhash [--target <triple>]\n\
cargo xtask [--root <dir>] rasterhash [--target <triple>]\n\
cargo xtask [--root <dir>] bench [--record [--only <name>]|--compare|--reference]\n\
cargo xtask [--root <dir>] size\n\
cargo xtask [--root <dir>] ledger check [--phase <p>]\n\
cargo xtask [--root <dir>] fuzz --list\n\
cargo xtask [--root <dir>] fuzz <target> [--runs <n> | --seconds <n>]\n\
cargo xtask [--root <dir>] fuzz --all [--runs <n> | --seconds <n>]\n\
cargo xtask [--root <dir>] fuzz --keep <target> <input>\n\
cargo xtask [--root <dir>] mutants --changed | --full [--crate <name>] | --record | --costs\n\
\x20   (--changed and --full take --unit: only the unit tests of the mutated crate)\n\
\x20   (--full takes --file <path>: only that file, of the crate that owns it)\n\
cargo xtask linux image [--arch arm64|amd64]\n\
cargo xtask linux [--arch arm64|amd64] -- <xtask arguments>";

/// Parses the arguments after the program name.
pub fn parse(arguments: &[String]) -> Result<Command, XtaskError> {
    let usage = |text: &str| XtaskError::Usage(text.to_string());
    let mut rest = arguments.iter().map(String::as_str);
    let first = rest.next();
    let bare = match first {
        Some("toolchain") => Some(Command::Toolchain),
        Some("process") => Some(Command::Process),
        Some("repo") => Some(Command::Repo),
        Some("deps") => Some(Command::Deps),
        Some("fontdata") => Some(Command::Fontdata),
        Some("lint-os") => Some(Command::LintOs),
        Some("lint-unsafe") => Some(Command::LintUnsafe),
        Some("lint-keys") => Some(Command::LintKeys),
        Some("demos") => Some(Command::Demos),
        Some("each-commit") => Some(Command::EachCommit),
        Some("unsafe-runs") => Some(Command::UnsafeRuns),
        Some("clean") => Some(Command::Clean),
        Some("size") => Some(Command::Size),
        Some("load-child") => Some(Command::LoadChild),
        _ => None,
    };
    if let (Some(command), Some(name)) = (bare, first) {
        return match rest.next() {
            None => Ok(command),
            Some(extra) => Err(usage(&format!("`{name}` takes no argument, got {extra:?}"))),
        };
    }
    match first {
        Some("demo") => match (rest.next(), rest.next()) {
            (Some("--all"), None) => Ok(Command::Demo { gate: None }),
            (Some(gate), None) if !gate.starts_with("--") => Ok(Command::Demo {
                gate: Some(gate.to_string()),
            }),
            _ => Err(usage("`demo` takes one gate of 4.9, or --all")),
        },
        Some("tree-snapshot") => {
            let (all, out) = match (rest.next(), rest.next(), rest.next()) {
                (Some("--all"), Some(out), None) => (true, out),
                (Some(out), None, None) => (false, out),
                _ => return Err(usage("`tree-snapshot` takes `[--all] <out>`")),
            };
            if out.starts_with("--") {
                return Err(usage(&format!("`tree-snapshot` does not know {out:?}")));
            }
            Ok(Command::TreeSnapshot {
                all,
                out: out.to_string(),
            })
        }
        Some("check") => {
            let (mut tier, mut target) = (None, None);
            while let Some(option) = rest.next() {
                let slot = match option {
                    "--tier" => &mut tier,
                    "--target" => &mut target,
                    other => return Err(usage(&format!("`check` does not know {other:?}"))),
                };
                let Some(value) = rest.next() else {
                    return Err(usage(&format!("{option} needs a value")));
                };
                if slot.replace(value).is_some() {
                    return Err(usage(&format!("{option} is given twice")));
                }
            }
            let Some(tier) = tier else {
                return Err(usage("`check` needs --tier"));
            };
            Ok(Command::Check {
                tier: Tier::parse(tier)?,
                target: target.map(str::to_string),
            })
        }
        Some("linux") => {
            let mut arch = None;
            let mut image = false;
            let mut inner: Option<Vec<String>> = None;
            let mut first = true;
            while let Some(option) = rest.next() {
                match option {
                    "image" if first => image = true,
                    "--arch" => {
                        let Some(value) = rest.next() else {
                            return Err(usage("--arch needs a value"));
                        };
                        if arch.replace(Arch::parse(value)?).is_some() {
                            return Err(usage("--arch is given twice"));
                        }
                    }
                    "--" if !image => {
                        inner = Some(rest.by_ref().map(str::to_string).collect());
                    }
                    other => return Err(usage(&format!("`linux` does not know {other:?}"))),
                }
                first = false;
            }
            let arch = arch.unwrap_or(Arch::Arm64);
            if image {
                return Ok(Command::LinuxImage { arch });
            }
            match inner {
                Some(arguments) if !arguments.is_empty() => Ok(Command::Linux { arch, arguments }),
                _ => Err(usage(
                    "`linux` needs `--` and the xtask arguments to run in the container",
                )),
            }
        }
        Some(name @ ("handoff" | "simhash" | "rasterhash")) => {
            let (mut runs, mut variant, mut target) = (None, None, None);
            while let Some(option) = rest.next() {
                let slot = match option {
                    "--runs" if name == "handoff" => &mut runs,
                    "--variant" if name == "handoff" => &mut variant,
                    "--target" => &mut target,
                    other => return Err(usage(&format!("`{name}` does not know {other:?}"))),
                };
                let Some(value) = rest.next() else {
                    return Err(usage(&format!("{option} needs a value")));
                };
                if slot.replace(value).is_some() {
                    return Err(usage(&format!("{option} is given twice")));
                }
            }
            let target = target.map(str::to_string);
            if name == "simhash" {
                return Ok(Command::Simhash { target });
            }
            if name == "rasterhash" {
                return Ok(Command::Rasterhash { target });
            }
            let runs = match runs.map(str::parse::<u64>) {
                None => HANDOFF_RUNS,
                Some(Ok(runs)) if runs > 0 => runs,
                Some(_) => return Err(usage("--runs needs a number from 1 on")),
            };
            let variant = match variant.map(HandoffVariant::parse) {
                None => HandoffVariant::Real,
                Some(Some(variant)) => variant,
                Some(None) => {
                    return Err(usage("--variant is one of real, two-running, racy-handoff"));
                }
            };
            Ok(Command::Handoff {
                runs,
                variant,
                target,
            })
        }
        Some("bench") => {
            let mode = match rest.next() {
                None => BenchMode::Print,
                Some("--record") => BenchMode::Record,
                Some("--compare") => BenchMode::Compare,
                Some("--reference") => BenchMode::Reference,
                Some(other) => return Err(usage(&format!("`bench` does not know {other:?}"))),
            };
            let mut next = rest.next();
            let mut only = None;
            if mode == BenchMode::Record && next == Some("--only") {
                only = Some(rest.next().ok_or_else(|| usage("--only needs a value"))?);
                next = rest.next();
            }
            match next {
                None => Ok(Command::Bench {
                    mode,
                    only: only.map(str::to_string),
                }),
                Some(extra) => Err(usage(&format!(
                    "`bench` takes one of --record, --compare, --reference, got {extra:?} after it"
                ))),
            }
        }
        Some("ledger") => {
            if rest.next() != Some("check") {
                return Err(usage("`ledger` needs `check`"));
            }
            let phase = match rest.next() {
                None => None,
                Some("--phase") => match rest.next() {
                    Some(phase) if !phase.starts_with("--") => Some(phase.to_string()),
                    _ => return Err(usage("--phase needs a value")),
                },
                Some(other) => {
                    return Err(usage(&format!("`ledger check` does not know {other:?}")));
                }
            };
            match rest.next() {
                None => Ok(Command::LedgerCheck { phase }),
                Some(extra) => Err(usage(&format!("`ledger check` does not know {extra:?}"))),
            }
        }
        Some("fuzz") => {
            let (mut list, mut all, mut keep) = (false, false, false);
            let (mut runs, mut seconds) = (None, None);
            let mut targets = Vec::new();
            while let Some(word) = rest.next() {
                let slot = match word {
                    "--list" => {
                        list = true;
                        continue;
                    }
                    "--keep" => {
                        if std::mem::replace(&mut keep, true) {
                            return Err(usage("--keep is given twice"));
                        }
                        continue;
                    }
                    "--all" => {
                        if std::mem::replace(&mut all, true) {
                            return Err(usage("--all is given twice"));
                        }
                        continue;
                    }
                    "--runs" => &mut runs,
                    "--seconds" => &mut seconds,
                    other if other.starts_with('-') => {
                        return Err(usage(&format!("`fuzz` does not know {other:?}")));
                    }
                    target => {
                        targets.push(target);
                        continue;
                    }
                };
                let Some(value) = rest.next() else {
                    return Err(usage(&format!("{word} needs a value")));
                };
                if slot.replace(value).is_some() {
                    return Err(usage(&format!("{word} is given twice")));
                }
            }
            if keep {
                if list || all || runs.is_some() || seconds.is_some() {
                    return Err(usage(
                        "`fuzz --keep` takes no --list, --all, --runs or --seconds",
                    ));
                }
                return match targets.as_slice() {
                    [target, input] => Ok(Command::FuzzKeep {
                        target: (*target).to_string(),
                        input: (*input).to_string(),
                    }),
                    _ => Err(usage("`fuzz --keep` needs a target and an input")),
                };
            }
            if list {
                return if targets.is_empty() && !all && runs.is_none() && seconds.is_none() {
                    Ok(Command::FuzzList)
                } else {
                    Err(usage("`fuzz --list` takes no further argument"))
                };
            }
            let number = |option: &str, value: &str| match value.parse::<u64>() {
                Ok(number) if number > 0 => Ok(number),
                _ => Err(usage(&format!("{option} needs a number from 1 on"))),
            };
            let budget = match (runs, seconds) {
                (Some(_), Some(_)) => {
                    return Err(usage("--runs and --seconds exclude each other"));
                }
                (Some(runs), None) => Budget::Runs(number("--runs", runs)?),
                (None, Some(seconds)) => Budget::Seconds(number("--seconds", seconds)?),
                (None, None) => Budget::Runs(crate::fuzz::COMMIT_RUNS),
            };
            if all {
                return if targets.is_empty() {
                    Ok(Command::FuzzAll { budget })
                } else {
                    Err(usage("`fuzz --all` takes no target"))
                };
            }
            let target = match targets.as_slice() {
                [] => return Err(usage("`fuzz` needs a target or --list")),
                [target] => (*target).to_string(),
                [first, second, ..] => {
                    return Err(usage(&format!(
                        "`fuzz` takes one target, got {first:?} and {second:?}"
                    )));
                }
            };
            Ok(Command::Fuzz { target, budget })
        }
        Some("mutants") => {
            let (mut mode, mut package, mut file) = (None, None, None);
            let mut unit = false;
            while let Some(option) = rest.next() {
                let chosen = match option {
                    "--unit" => {
                        if std::mem::replace(&mut unit, true) {
                            return Err(usage("--unit is given twice"));
                        }
                        continue;
                    }
                    "--changed" => MutantsMode::Changed,
                    "--full" => MutantsMode::Full {
                        package: None,
                        file: None,
                    },
                    "--record" => MutantsMode::Record,
                    "--costs" => MutantsMode::Costs,
                    "--crate" => {
                        let Some(value) = rest.next() else {
                            return Err(usage("--crate needs a value"));
                        };
                        if value.starts_with("--") {
                            return Err(usage(&format!("--crate needs a name, got {value:?}")));
                        }
                        if package.replace(value.to_string()).is_some() {
                            return Err(usage("--crate is given twice"));
                        }
                        continue;
                    }
                    "--file" => {
                        let Some(value) = rest.next() else {
                            return Err(usage("--file needs a value"));
                        };
                        if value.starts_with("--") {
                            return Err(usage(&format!("--file needs a path, got {value:?}")));
                        }
                        if file.replace(value.to_string()).is_some() {
                            return Err(usage("--file is given twice"));
                        }
                        continue;
                    }
                    other => return Err(usage(&format!("`mutants` does not know {other:?}"))),
                };
                if mode.replace(chosen).is_some() {
                    return Err(usage(
                        "`mutants` takes one of --changed, --full, --record, --costs",
                    ));
                }
            }
            let mode = match (mode, package) {
                (None, _) => {
                    return Err(usage(
                        "`mutants` needs one of --changed, --full, --record, --costs",
                    ));
                }
                (Some(MutantsMode::Full { .. }), package) => MutantsMode::Full { package, file },
                (Some(_), Some(_)) => return Err(usage("--crate goes with --full only")),
                (Some(_), None) if file.is_some() => {
                    return Err(usage("--file goes with --full only"));
                }
                (Some(mode), None) => mode,
            };
            if unit && matches!(mode, MutantsMode::Record | MutantsMode::Costs) {
                return Err(usage("--unit goes with --changed or --full"));
            }
            Ok(Command::Mutants { mode, unit })
        }
        Some(other) => Err(usage(&format!("no command {other:?}"))),
        None => Err(usage("no command")),
    }
}

/// A command and the tree it runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    /// The value of `--root`: another tree than the repository `xtask` was
    /// built in. Tests run the gate on a fixture workspace this way.
    pub root: Option<String>,
    /// The command.
    pub command: Command,
}

/// Parses the arguments after the program name: an optional `--root <dir>`
/// first, then a command as [`parse`] reads it.
///
/// `--root` goes with every command but the `linux` ones. Those
/// mount and build the repository itself, so there it is a usage error, also
/// among the arguments handed to the container.
pub fn parse_invocation(arguments: &[String]) -> Result<Invocation, XtaskError> {
    let usage = |text: &str| XtaskError::Usage(text.to_string());
    let (root, rest) = match arguments {
        [option, rest @ ..] if option == "--root" => match rest {
            [value, rest @ ..] => (Some(value.clone()), rest),
            [] => return Err(usage("--root needs a value")),
        },
        _ => (None, arguments),
    };
    let command = parse(rest)?;
    match &command {
        Command::Toolchain
        | Command::Check { .. }
        | Command::TreeSnapshot { .. }
        | Command::Clean
        | Command::Process
        | Command::Repo
        | Command::Deps
        | Command::Handoff { .. }
        | Command::Simhash { .. }
        | Command::Rasterhash { .. }
        | Command::Bench { .. }
        | Command::Size
        | Command::LedgerCheck { .. }
        | Command::FuzzList
        | Command::FuzzAll { .. }
        | Command::Fuzz { .. }
        | Command::FuzzKeep { .. }
        | Command::Mutants { .. }
        | Command::Fontdata
        | Command::LintOs
        | Command::LintUnsafe
        | Command::LintKeys
        | Command::Demos
        | Command::EachCommit
        | Command::UnsafeRuns
        | Command::Demo { .. } => {}
        // The load generator reads no tree.
        Command::LoadChild if root.is_some() => {
            return Err(usage("--root cannot be used with `load-child`"));
        }
        Command::LoadChild => {}
        Command::LinuxImage { .. } | Command::Linux { .. } if root.is_some() => {
            return Err(usage("--root cannot be used with `linux`"));
        }
        Command::Linux { arguments, .. } if arguments.iter().any(|a| a == "--root") => {
            return Err(usage("--root cannot be used with `linux`"));
        }
        Command::LinuxImage { .. } | Command::Linux { .. } => {}
    }
    Ok(Invocation { root, command })
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: none - phase plan E0, 4.2: "`xtask check --tier fast` on a
    // minimal fixture workspace passes". `--root <dir>`, before the command,
    // names the tree `toolchain` and `check` run on; without it the tree is
    // the repository.
    #[test]
    fn root_option_before_the_command_names_another_tree() {
        let words =
            |text: &str| -> Vec<String> { text.split_whitespace().map(str::to_string).collect() };
        assert_eq!(
            parse_invocation(&words("check --tier fast")).unwrap(),
            Invocation {
                root: None,
                command: Command::Check {
                    tier: Tier::Fast,
                    target: None
                }
            }
        );
        assert_eq!(
            parse_invocation(&words("--root /tmp/fixture check --tier fast")).unwrap(),
            Invocation {
                root: Some("/tmp/fixture".to_string()),
                command: Command::Check {
                    tier: Tier::Fast,
                    target: None
                }
            }
        );
        assert_eq!(
            parse_invocation(&words("--root fixture toolchain")).unwrap(),
            Invocation {
                root: Some("fixture".to_string()),
                command: Command::Toolchain
            }
        );
    }

    // spec: none - phase plan E0, section 2: "unknown arguments are errors"
    // (exit 2). `--root` is refused wherever it could be overlooked or
    // would not mean what it says: after the command, twice, without a
    // value, and with `linux`, whose container mounts the repository itself.
    #[test]
    fn root_option_in_any_other_place_is_a_usage_error() {
        for bad in [
            "--root",
            "--root /tmp/fixture",
            "check --tier fast --root /tmp/fixture",
            "toolchain --root /tmp/fixture",
            "--root a --root b toolchain",
            "--root /tmp/fixture linux -- toolchain",
            "--root /tmp/fixture linux image",
            "linux -- --root /tmp/fixture toolchain",
        ] {
            let arguments: Vec<String> = bad.split_whitespace().map(str::to_string).collect();
            let error = parse_invocation(&arguments).expect_err(bad);
            assert_eq!(error.exit_code(), 2, "{bad:?}: {error}");
            assert!(matches!(error, XtaskError::Usage(_)), "{bad:?}: {error}");
        }
    }

    fn parse_words(text: &str) -> Result<Command, XtaskError> {
        let arguments: Vec<String> = text.split_whitespace().map(str::to_string).collect();
        parse(&arguments)
    }

    // spec: none - phase plan E0, 2.1, the command lines of `tools/xtask`
    // that step A1 builds.
    #[test]
    fn each_command_line_of_step_a1_is_read() {
        assert_eq!(parse_words("toolchain").unwrap(), Command::Toolchain);
        assert_eq!(
            parse_words("check --tier fast").unwrap(),
            Command::Check {
                tier: Tier::Fast,
                target: None
            }
        );
        assert_eq!(
            parse_words("check --target x86_64-apple-darwin --tier fast").unwrap(),
            Command::Check {
                tier: Tier::Fast,
                target: Some("x86_64-apple-darwin".to_string())
            }
        );
        assert_eq!(
            parse_words("linux image").unwrap(),
            Command::LinuxImage { arch: Arch::Arm64 }
        );
        assert_eq!(
            parse_words("linux image --arch amd64").unwrap(),
            Command::LinuxImage { arch: Arch::Amd64 }
        );
        assert_eq!(
            parse_words("linux -- toolchain").unwrap(),
            Command::Linux {
                arch: Arch::Arm64,
                arguments: vec!["toolchain".to_string()]
            }
        );
        assert_eq!(
            parse_words("linux --arch amd64 -- check --tier fast").unwrap(),
            Command::Linux {
                arch: Arch::Amd64,
                arguments: vec![
                    "check".to_string(),
                    "--tier".to_string(),
                    "fast".to_string()
                ],
            }
        );
    }

    // spec: none - phase plan E0, section 2 and 2.2: "unknown arguments are
    // errors"; exit 2 = usage error. Every line here is one a person could
    // type by mistake.
    #[test]
    fn each_wrong_command_line_is_a_usage_error() {
        for bad in [
            "",
            "frobnicate",
            "toolchain --verbose",
            "check",
            "check --tier",
            "check --tier fast --tier fast",
            "check --tier fast extra",
            "check --tier fast --target",
            "check --tier slow",
            "check --tier fast --target a --target b",
            "linux",
            "linux --",
            "linux toolchain",
            "linux --arch -- toolchain",
            "linux --arch riscv -- toolchain",
            "linux --arch arm64 --arch amd64 -- toolchain",
            "linux image extra",
            "linux image --arch",
            "linux image -- toolchain",
            "deps --fix",
            "deps Cargo.lock",
            "tree-snapshot",
            "tree-snapshot --all",
            "tree-snapshot a b",
            "tree-snapshot a --all",
            "tree-snapshot --all --all a",
            "tree-snapshot --some a",
            "clean target",
            "clean --all",
            "process E0",
            "repo --fix",
            "nightly-age",
        ] {
            let error = parse_words(bad).expect_err(bad);
            assert_eq!(error.exit_code(), 2, "{bad:?}: {error}");
            assert!(matches!(error, XtaskError::Usage(_)), "{bad:?}: {error}");
        }
    }

    // spec: none - phase plan E0, 2.1, the command lines of `tools/xtask`:
    // "cargo xtask toolchain | deps | process | repo". `deps` takes no
    // argument and may follow `--root <dir>`.
    #[test]
    fn the_command_line_of_the_dependency_gate_is_read() {
        assert_eq!(parse_words("deps").unwrap(), Command::Deps);
        let arguments: Vec<String> = ["--root", "fixture", "deps"]
            .iter()
            .map(|word| (*word).to_string())
            .collect();
        let invocation = parse_invocation(&arguments).unwrap();
        assert_eq!(invocation.root.as_deref(), Some("fixture"));
        assert_eq!(invocation.command, Command::Deps);
        assert!(USAGE.contains("cargo xtask [--root <dir>] deps\n"));
    }

    // spec: none - phase plan E0, 2.1, the command lines of `tools/xtask`:
    // "cargo xtask deps | lint-os | lint-unsafe | ...". `lint-os` takes no
    // argument and may follow `--root <dir>`.
    #[test]
    fn the_command_line_of_the_confinement_lint_is_read() {
        assert_eq!(parse_words("fontdata").unwrap(), Command::Fontdata);
        assert!(USAGE.contains("cargo xtask [--root <dir>] fontdata\n"));
        assert_eq!(parse_words("lint-os").unwrap(), Command::LintOs);
        let arguments: Vec<String> = ["--root", "fixture", "lint-os"]
            .iter()
            .map(|word| (*word).to_string())
            .collect();
        let invocation = parse_invocation(&arguments).unwrap();
        assert_eq!(invocation.root.as_deref(), Some("fixture"));
        assert_eq!(invocation.command, Command::LintOs);
        assert!(USAGE.contains(
            "cargo xtask [--root <dir>] lint-os
"
        ));
        for bad in ["lint-os crates", "lint-os --fix", "lint_os", "lint-o"] {
            let error = parse_words(bad).expect_err(bad);
            assert!(matches!(error, XtaskError::Usage(_)), "{bad:?}: {error}");
        }
    }

    // spec: none - phase plan E0, 2.1, the command lines of `tools/xtask`:
    // "cargo xtask deps | lint-os | lint-unsafe | ...". `lint-unsafe` takes
    // no argument and may follow `--root <dir>`.
    #[test]
    fn the_command_line_of_the_unsafe_lint_is_read() {
        assert_eq!(parse_words("lint-unsafe").unwrap(), Command::LintUnsafe);
        let arguments: Vec<String> = ["--root", "fixture", "lint-unsafe"]
            .iter()
            .map(|word| (*word).to_string())
            .collect();
        let invocation = parse_invocation(&arguments).unwrap();
        assert_eq!(invocation.root.as_deref(), Some("fixture"));
        assert_eq!(invocation.command, Command::LintUnsafe);
        assert!(USAGE.contains("cargo xtask [--root <dir>] lint-unsafe\n"));
        for bad in ["lint-unsafe crates", "lint-unsafe --fix", "lint_unsafe"] {
            let error = parse_words(bad).expect_err(bad);
            assert!(matches!(error, XtaskError::Usage(_)), "{bad:?}: {error}");
        }
    }

    // spec: none - phase plan E1, 6.10 and step S3: `lint-keys` (KY001)
    // takes no argument and may follow `--root <dir>`, as `lint-unsafe`.
    #[test]
    fn the_command_line_of_the_key_lint_is_read() {
        assert_eq!(parse_words("lint-keys").unwrap(), Command::LintKeys);
        let arguments: Vec<String> = ["--root", "fixture", "lint-keys"]
            .iter()
            .map(|word| (*word).to_string())
            .collect();
        let invocation = parse_invocation(&arguments).unwrap();
        assert_eq!(invocation.root.as_deref(), Some("fixture"));
        assert_eq!(invocation.command, Command::LintKeys);
        assert!(USAGE.contains("cargo xtask [--root <dir>] lint-keys\n"));
        for bad in [
            "lint-keys crates",
            "lint-keys --fix",
            "lint_keys",
            "lint-key",
        ] {
            let error = parse_words(bad).expect_err(bad);
            assert!(matches!(error, XtaskError::Usage(_)), "{bad:?}: {error}");
        }
    }

    // spec: none - phase plan E0, 2.1, the nightly tier: "`each-commit`
    // (`EC001`)" is a command without arguments and may follow `--root
    // <dir>`.
    #[test]
    fn the_command_line_of_each_commit_is_read() {
        assert_eq!(parse_words("each-commit").unwrap(), Command::EachCommit);
        assert!(USAGE.contains("cargo xtask [--root <dir>] each-commit\n"));
        let error = parse_words("each-commit HEAD").unwrap_err();
        assert!(matches!(error, XtaskError::Usage(_)), "{error}");
    }

    // spec: none - phase plan E0, 2.1, the nightly tier, as built in A19:
    // "`unsafe-runs` (`UR001`)" is a command without arguments and may
    // follow `--root <dir>`.
    #[test]
    fn the_command_line_of_unsafe_runs_is_read() {
        assert_eq!(parse_words("unsafe-runs").unwrap(), Command::UnsafeRuns);
        assert!(USAGE.contains("cargo xtask [--root <dir>] unsafe-runs\n"));
        let error = parse_words("unsafe-runs miri").unwrap_err();
        assert!(matches!(error, XtaskError::Usage(_)), "{error}");
    }

    // spec: none - phase plan E0, 2.1, as built in A19: "cargo xtask
    // demos" takes no argument; "cargo xtask demo [<gate>|--all]" takes one
    // gate, or `--all`. Both may follow `--root <dir>`.
    #[test]
    fn the_command_lines_of_the_demos_are_read() {
        assert_eq!(parse_words("demos").unwrap(), Command::Demos);
        assert_eq!(
            parse_words("demo --all").unwrap(),
            Command::Demo { gate: None }
        );
        let arguments: Vec<String> = ["--root", "fixture", "demo", "Corpus hash mismatch"]
            .iter()
            .map(|word| (*word).to_string())
            .collect();
        let invocation = parse_invocation(&arguments).unwrap();
        assert_eq!(invocation.root.as_deref(), Some("fixture"));
        assert_eq!(
            invocation.command,
            Command::Demo {
                gate: Some("Corpus hash mismatch".to_string())
            }
        );
        assert!(USAGE.contains("cargo xtask [--root <dir>] demos\n"));
        assert!(USAGE.contains("cargo xtask [--root <dir>] demo <gate> | --all\n"));
        for bad in ["demos x", "demo", "demo --all x", "demo --none"] {
            let error = parse_words(bad).expect_err(bad);
            assert!(matches!(error, XtaskError::Usage(_)), "{bad:?}: {error}");
        }
    }

    // spec: none - phase plan E0, 2.1, the command lines of `tools/xtask`
    // that step A7a builds: "cargo xtask check --tier
    // fast|commit|nightly|oracle", "cargo xtask ... | process | repo",
    // "cargo xtask tree-snapshot [--all] <out>", "cargo xtask clean". Each
    // may follow `--root <dir>`.
    #[test]
    fn each_command_line_of_step_a7a_is_read() {
        for (name, tier) in [
            ("commit", Tier::Commit),
            ("nightly", Tier::Nightly),
            ("oracle", Tier::Oracle),
        ] {
            assert_eq!(
                parse_words(&format!("check --tier {name}")).unwrap(),
                Command::Check { tier, target: None }
            );
        }
        assert_eq!(parse_words("process").unwrap(), Command::Process);
        assert_eq!(parse_words("repo").unwrap(), Command::Repo);
        assert_eq!(parse_words("clean").unwrap(), Command::Clean);
        assert_eq!(
            parse_words("tree-snapshot target/tree.txt").unwrap(),
            Command::TreeSnapshot {
                all: false,
                out: "target/tree.txt".to_string()
            }
        );
        assert_eq!(
            parse_words("tree-snapshot --all /tmp/all.txt").unwrap(),
            Command::TreeSnapshot {
                all: true,
                out: "/tmp/all.txt".to_string()
            }
        );
        for line in ["process", "repo", "clean", "tree-snapshot --all out"] {
            let arguments: Vec<String> = format!("--root fixture {line}")
                .split_whitespace()
                .map(str::to_string)
                .collect();
            let invocation = parse_invocation(&arguments).unwrap();
            assert_eq!(invocation.root.as_deref(), Some("fixture"), "{line}");
            assert_eq!(invocation.command, parse_words(line).unwrap());
        }
    }

    // spec: none - phase plan E0, 2.1, the command line of step A16: "cargo
    // xtask mutants --changed | --full [--crate <name>] | --record".
    #[test]
    fn each_command_line_of_step_a16_is_read() {
        let mutants = |mode| Command::Mutants { mode, unit: false };
        assert_eq!(
            parse_words("mutants --changed").unwrap(),
            mutants(MutantsMode::Changed)
        );
        assert_eq!(
            parse_words("mutants --full").unwrap(),
            mutants(MutantsMode::Full {
                package: None,
                file: None
            })
        );
        assert_eq!(
            parse_words("mutants --full --crate testkit").unwrap(),
            mutants(MutantsMode::Full {
                package: Some("testkit".to_string()),
                file: None
            })
        );
        assert_eq!(
            parse_words("mutants --crate testkit --full").unwrap(),
            mutants(MutantsMode::Full {
                package: Some("testkit".to_string()),
                file: None
            })
        );
        assert_eq!(
            parse_words("mutants --record").unwrap(),
            mutants(MutantsMode::Record)
        );
        let arguments: Vec<String> = "--root fixture mutants --changed"
            .split_whitespace()
            .map(str::to_string)
            .collect();
        assert_eq!(
            parse_invocation(&arguments).unwrap(),
            Invocation {
                root: Some("fixture".to_string()),
                command: mutants(MutantsMode::Changed)
            }
        );
        assert!(USAGE.contains(
            "cargo xtask [--root <dir>] mutants --changed | --full [--crate <name>] | --record | --costs\n"
        ));
    }

    // spec: none - phase plan E0, 6.10, "Cost", as changed in step A20:
    // `mutants --costs` brings `mutants-costs.tsv` up to the coverage table
    // of the last run; it is a mode of its own and takes no other option.
    #[test]
    fn the_mode_costs_of_mutants_is_read() {
        assert_eq!(
            parse_words("mutants --costs").unwrap(),
            Command::Mutants {
                mode: MutantsMode::Costs,
                unit: false
            }
        );
        let taken = "`mutants` takes one of --changed, --full, --record, --costs";
        for (words, message) in [
            ("mutants --costs --full", taken),
            ("mutants --record --costs", taken),
            ("mutants --costs --crate a", "--crate goes with --full only"),
            (
                "mutants --costs --file a.rs",
                "--file goes with --full only",
            ),
            (
                "mutants --costs --unit",
                "--unit goes with --changed or --full",
            ),
        ] {
            assert_eq!(
                parse_words(words),
                Err(XtaskError::Usage(message.to_string())),
                "{words}"
            );
        }
        assert!(USAGE.contains(
            "cargo xtask [--root <dir>] mutants --changed | --full [--crate <name>] | --record | --costs\n"
        ));
    }

    // spec: none - phase plan E0, 6.10, as changed by step A16: `--unit`
    // runs only the unit tests of the mutated crate; it goes with
    // `--changed` and `--full`, in any place, once.
    #[test]
    fn the_option_unit_of_mutants_is_read() {
        let unit = |mode| Command::Mutants { mode, unit: true };
        assert_eq!(
            parse_words("mutants --changed --unit").unwrap(),
            unit(MutantsMode::Changed)
        );
        assert_eq!(
            parse_words("mutants --unit --full --crate a").unwrap(),
            unit(MutantsMode::Full {
                package: Some("a".to_string()),
                file: None
            })
        );
        for (words, message) in [
            (
                "mutants --record --unit",
                "--unit goes with --changed or --full",
            ),
            (
                "mutants --unit",
                "`mutants` needs one of --changed, --full, --record, --costs",
            ),
            ("mutants --full --unit --unit", "--unit is given twice"),
        ] {
            assert_eq!(
                parse_words(words),
                Err(XtaskError::Usage(message.to_string())),
                "{words}"
            );
        }
        assert!(USAGE.contains(
            "cargo xtask [--root <dir>] mutants --changed | --full [--crate <name>] | --record | --costs\n\
             \x20   (--changed and --full take --unit: only the unit tests of the mutated crate)\n"
        ));
    }

    // spec: none - phase plan E0, 6.10, as changed in step A19a: "`--iterate`
    // and `target/mutants/settled.txt` are removed: a whole run costs
    // minutes".
    #[test]
    fn the_option_iterate_of_mutants_is_gone() {
        assert_eq!(
            parse_words("mutants --changed --iterate"),
            Err(XtaskError::Usage(
                "`mutants` does not know \"--iterate\"".to_string()
            ))
        );
        assert!(!USAGE.contains("--iterate"));
    }

    // spec: none - phase plan E0, 6.10, as changed on 2026-12-10 at the
    // user's request: `--file <path>` limits `--full` to one file, once,
    // in any place, and goes with `--full` alone.
    #[test]
    fn the_option_file_of_mutants_is_read() {
        let full = |package: Option<&str>, file: &str| Command::Mutants {
            mode: MutantsMode::Full {
                package: package.map(str::to_string),
                file: Some(file.to_string()),
            },
            unit: false,
        };
        assert_eq!(
            parse_words("mutants --full --file a/src/b.rs").unwrap(),
            full(None, "a/src/b.rs")
        );
        assert_eq!(
            parse_words("mutants --file a/src/b.rs --crate a --full").unwrap(),
            full(Some("a"), "a/src/b.rs")
        );
        for (words, message) in [
            ("mutants --full --file", "--file needs a value"),
            (
                "mutants --full --file --unit",
                "--file needs a path, got \"--unit\"",
            ),
            (
                "mutants --full --file a.rs --file b.rs",
                "--file is given twice",
            ),
            (
                "mutants --changed --file a.rs",
                "--file goes with --full only",
            ),
            (
                "mutants --record --file a.rs",
                "--file goes with --full only",
            ),
        ] {
            assert_eq!(
                parse_words(words),
                Err(XtaskError::Usage(message.to_string())),
                "{words}"
            );
        }
        assert!(USAGE.contains(
            "\x20   (--full takes --file <path>: only that file, of the crate that owns it)\n"
        ));
    }

    // spec: none - phase plan E0, 2.1: "unknown arguments are errors"
    // (exit 2). The three modes of `mutants` exclude each other, one of
    // them is needed, and `--crate` belongs to `--full` alone.
    #[test]
    fn each_wrong_command_line_of_step_a16_is_a_usage_error() {
        for (line, text) in [
            (
                "mutants",
                "`mutants` needs one of --changed, --full, --record, --costs",
            ),
            (
                "mutants --changed --full",
                "`mutants` takes one of --changed, --full, --record, --costs",
            ),
            (
                "mutants --record --record",
                "`mutants` takes one of --changed, --full, --record, --costs",
            ),
            (
                "mutants --full --record",
                "`mutants` takes one of --changed, --full, --record, --costs",
            ),
            (
                "mutants --changed --crate a",
                "--crate goes with --full only",
            ),
            (
                "mutants --record --crate a",
                "--crate goes with --full only",
            ),
            (
                "mutants --crate a",
                "`mutants` needs one of --changed, --full, --record, --costs",
            ),
            ("mutants --full --crate", "--crate needs a value"),
            (
                "mutants --full --crate a --crate b",
                "--crate is given twice",
            ),
            (
                "mutants --full --crate --changed",
                "--crate needs a name, got \"--changed\"",
            ),
            ("mutants --full now", "`mutants` does not know \"now\""),
        ] {
            assert_eq!(
                parse_words(line),
                Err(XtaskError::Usage(text.to_string())),
                "{line}"
            );
        }
    }

    // spec: none - phase plan E0, 2.1, the command lines of `tools/xtask`
    // that step A12 builds: "cargo xtask handoff [--runs N] [--variant
    // real|two-running]" with the default "real, 10,000 runs", and "cargo
    // xtask simhash [--target <triple>]". `--target` on `handoff` and the
    // variant `racy-handoff` are what the row "Result of A12" adds.
    #[test]
    fn each_command_line_of_step_a12_is_read() {
        let handoff = |runs, variant, target: Option<&str>| Command::Handoff {
            runs,
            variant,
            target: target.map(str::to_string),
        };
        assert_eq!(
            parse_words("handoff").unwrap(),
            handoff(10_000, HandoffVariant::Real, None)
        );
        assert_eq!(
            parse_words("handoff --runs 7").unwrap(),
            handoff(7, HandoffVariant::Real, None)
        );
        assert_eq!(
            parse_words("handoff --variant two-running --runs 1").unwrap(),
            handoff(1, HandoffVariant::TwoRunning, None)
        );
        assert_eq!(
            parse_words("handoff --variant racy-handoff --target x86_64-apple-darwin").unwrap(),
            handoff(10_000, HandoffVariant::Racy, Some("x86_64-apple-darwin"))
        );
        assert_eq!(
            parse_words("handoff --variant real").unwrap(),
            handoff(10_000, HandoffVariant::Real, None)
        );
        assert_eq!(HandoffVariant::Real.name(), "real");
        assert_eq!(HandoffVariant::TwoRunning.name(), "two-running");
        assert_eq!(HandoffVariant::Racy.name(), "racy-handoff");
        assert_eq!(
            parse_words("simhash").unwrap(),
            Command::Simhash { target: None }
        );
        assert_eq!(
            parse_words("simhash --target x86_64-apple-darwin").unwrap(),
            Command::Simhash {
                target: Some("x86_64-apple-darwin".to_string())
            }
        );
        for line in ["handoff --runs 3", "simhash"] {
            let arguments: Vec<String> = format!("--root fixture {line}")
                .split_whitespace()
                .map(str::to_string)
                .collect();
            let invocation = parse_invocation(&arguments).unwrap();
            assert_eq!(invocation.root.as_deref(), Some("fixture"), "{line}");
            assert_eq!(invocation.command, parse_words(line).unwrap());
        }
        assert!(USAGE.contains(
            "cargo xtask [--root <dir>] handoff [--runs <n>] [--variant real|two-running|racy-handoff] [--target <triple>]\n"
        ));
        assert!(USAGE.contains("cargo xtask [--root <dir>] simhash [--target <triple>]\n"));
    }

    // spec: none - phase plan E0, 4.8: the load generator "is a child
    // process started by `xtask`". It is `xtask` itself, started with a
    // command of its own that the usage message does not offer: nobody
    // types it.
    #[test]
    fn the_command_line_of_the_load_generator_is_read_and_not_offered() {
        assert_eq!(parse_words("load-child").unwrap(), Command::LoadChild);
        assert!(!USAGE.contains("load-child"));
        for bad in ["load-child 5", "--root fixture load-child"] {
            let arguments: Vec<String> = bad.split_whitespace().map(str::to_string).collect();
            let error = parse_invocation(&arguments).expect_err(bad);
            assert!(matches!(error, XtaskError::Usage(_)), "{bad:?}: {error}");
        }
    }

    // spec: none - phase plan E0, section 2: "unknown arguments are
    // errors" (exit 2), for the command lines of step A12.
    #[test]
    fn each_wrong_command_line_of_step_a12_is_a_usage_error() {
        for bad in [
            "handoff 5",
            "handoff --runs",
            "handoff --runs 0",
            "handoff --runs -1",
            "handoff --runs many",
            "handoff --runs 1 --runs 2",
            "handoff --variant",
            "handoff --variant racy",
            "handoff --variant real --variant real",
            "handoff --target",
            "handoff --seed 1",
            "simhash 1",
            "simhash --target",
            "simhash --target a --target b",
            "simhash --seed 1",
            "simhash --runs 3",
            "simhash --variant real",
        ] {
            let error = parse_words(bad).expect_err(bad);
            assert_eq!(error.exit_code(), 2, "{bad:?}: {error}");
            assert!(matches!(error, XtaskError::Usage(_)), "{bad:?}: {error}");
        }
    }

    // spec: none - phase plan E2a, step S3: "Hash test X3 on all four
    // targets, pool 1 and 4"; the Linux targets run in the container
    // (`cargo xtask linux -- rasterhash`), so the test is an xtask command
    // with `--target` as `simhash` has it; section 2 of phase plan E0:
    // "unknown arguments are errors".
    #[test]
    fn rasterhash_is_read_like_simhash() {
        assert_eq!(
            parse_words("rasterhash").unwrap(),
            Command::Rasterhash { target: None }
        );
        assert_eq!(
            parse_words("rasterhash --target x86_64-apple-darwin").unwrap(),
            Command::Rasterhash {
                target: Some("x86_64-apple-darwin".to_string())
            }
        );
        let arguments: Vec<String> = ["--root", "fixture", "rasterhash"]
            .map(str::to_string)
            .to_vec();
        let invocation = parse_invocation(&arguments).unwrap();
        assert_eq!(invocation.root.as_deref(), Some("fixture"));
        assert_eq!(invocation.command, Command::Rasterhash { target: None });
        assert!(USAGE.contains("cargo xtask [--root <dir>] rasterhash [--target <triple>]\n"));
        for bad in [
            "rasterhash 1",
            "rasterhash --target",
            "rasterhash --target a --target b",
            "rasterhash --runs 3",
            "rasterhash --variant real",
        ] {
            let error = parse_words(bad).expect_err(bad);
            assert_eq!(error.exit_code(), 2, "{bad:?}: {error}");
            assert!(matches!(error, XtaskError::Usage(_)), "{bad:?}: {error}");
        }
    }
    // spec: none - phase plan E0, 2.1: "cargo xtask bench
    // [--record|--compare|--reference]", "cargo xtask size", "cargo xtask
    // ledger check [--phase <p>]"; section 2: "unknown arguments are
    // errors".
    #[test]
    fn bench_size_and_ledger_check_are_commands() {
        let words =
            |text: &str| -> Vec<String> { text.split_whitespace().map(str::to_string).collect() };
        let command = |text: &str| parse(&words(text));
        for (text, mode) in [
            ("bench", BenchMode::Print),
            ("bench --record", BenchMode::Record),
            ("bench --compare", BenchMode::Compare),
            ("bench --reference", BenchMode::Reference),
        ] {
            let only = None;
            assert_eq!(
                command(text).unwrap(),
                Command::Bench { mode, only },
                "{text}"
            );
        }
        assert_eq!(
            command("bench --record --only lex").unwrap(),
            Command::Bench {
                mode: BenchMode::Record,
                only: Some("lex".to_string())
            }
        );
        assert_eq!(command("size").unwrap(), Command::Size);
        assert_eq!(
            command("ledger check").unwrap(),
            Command::LedgerCheck { phase: None }
        );
        assert_eq!(
            command("ledger check --phase E0a").unwrap(),
            Command::LedgerCheck {
                phase: Some("E0a".to_string())
            }
        );
        for (text, message) in [
            (
                "bench --record --compare",
                "usage: `bench` takes one of --record, --compare, --reference, got \"--compare\" after it",
            ),
            // The gate holds all of them against the ledger.
            (
                "bench --compare --only lex",
                "usage: `bench` takes one of --record, --compare, --reference, got \"--only\" after it",
            ),
            ("bench --record --only", "usage: --only needs a value"),
            (
                "bench --record --only a b",
                "usage: `bench` takes one of --record, --compare, --reference, got \"b\" after it",
            ),
            ("bench --fast", "usage: `bench` does not know \"--fast\""),
            ("bench all", "usage: `bench` does not know \"all\""),
            (
                "size xtask",
                "usage: `size` takes no argument, got \"xtask\"",
            ),
            ("ledger", "usage: `ledger` needs `check`"),
            ("ledger show", "usage: `ledger` needs `check`"),
            ("ledger check --phase", "usage: --phase needs a value"),
            (
                "ledger check --phase E0a E0b",
                "usage: `ledger check` does not know \"E0b\"",
            ),
            (
                "ledger check E0a",
                "usage: `ledger check` does not know \"E0a\"",
            ),
            ("ledger check --phase --x", "usage: --phase needs a value"),
        ] {
            assert_eq!(command(text).unwrap_err().to_string(), message, "{text}");
        }
        // All three run on the tree `--root` names.
        for text in ["bench --compare", "size", "ledger check"] {
            let invocation = parse_invocation(&words(&format!("--root /t {text}"))).unwrap();
            assert_eq!(invocation.root.as_deref(), Some("/t"), "{text}");
        }
        for line in [
            "cargo xtask [--root <dir>] bench [--record [--only <name>]|--compare|--reference]",
            "cargo xtask [--root <dir>] size",
            "cargo xtask [--root <dir>] ledger check [--phase <p>]",
        ] {
            assert!(USAGE.lines().any(|usage| usage == line), "{line}");
        }
    }

    // spec: none - phase plan E0, 2.1, the command lines of `tools/xtask`:
    // "cargo xtask fuzz <target> [--runs N | --seconds N] ; cargo xtask fuzz
    // --list". Without an option a run is the commit tier's: 10,000
    // executions (4.7).
    #[test]
    fn fuzz_command_lines_are_read() {
        assert_eq!(parse_words("fuzz --list").unwrap(), Command::FuzzList);
        let run = |budget| Command::Fuzz {
            target: "json_parse".to_string(),
            budget,
        };
        assert_eq!(
            parse_words("fuzz json_parse").unwrap(),
            run(Budget::Runs(10_000))
        );
        assert_eq!(
            parse_words("fuzz json_parse --runs 3000000").unwrap(),
            run(Budget::Runs(3_000_000))
        );
        assert_eq!(
            parse_words("fuzz --seconds 600 json_parse").unwrap(),
            run(Budget::Seconds(600))
        );
        let rooted: Vec<String> = ["--root", "/tmp/fixture", "fuzz", "--list"]
            .map(str::to_string)
            .to_vec();
        assert_eq!(
            parse_invocation(&rooted).unwrap(),
            Invocation {
                root: Some("/tmp/fixture".to_string()),
                command: Command::FuzzList
            }
        );
    }

    // spec: plan:6:9
    // Phase plan E0, 2.1: "cargo xtask fuzz --all [--runs N | --seconds
    // N]"; 6.9 "Targets side by side". Without an option the budget is the
    // commit tier's, as for one target.
    #[test]
    fn fuzz_all_command_lines_are_read() {
        let all = |budget| Command::FuzzAll { budget };
        assert_eq!(
            parse_words("fuzz --all").unwrap(),
            all(Budget::Runs(10_000))
        );
        assert_eq!(
            parse_words("fuzz --all --seconds 60").unwrap(),
            all(Budget::Seconds(60))
        );
        assert_eq!(
            parse_words("fuzz --runs 500 --all").unwrap(),
            all(Budget::Runs(500))
        );
        for (bad, expected) in [
            ("fuzz --all json_parse", "`fuzz --all` takes no target"),
            ("fuzz json_parse --all", "`fuzz --all` takes no target"),
            (
                "fuzz --all --list",
                "`fuzz --list` takes no further argument",
            ),
            ("fuzz --all --all", "--all is given twice"),
            (
                "fuzz --all --seconds 0",
                "--seconds needs a number from 1 on",
            ),
            (
                "fuzz --all --runs 1 --seconds 2",
                "--runs and --seconds exclude each other",
            ),
        ] {
            assert_eq!(
                parse_words(bad),
                Err(XtaskError::Usage(expected.to_string())),
                "{bad:?}"
            );
        }
    }

    // spec: plan:6:10
    // docs/plan.md, section 6: "every crash becomes a regression file".
    // `fuzz --keep <target> <input>` names one target and one input; it
    // replays the input once, so it takes no budget, and it is neither the
    // listing nor the run of all targets.
    #[test]
    fn fuzz_keep_command_lines_are_read() {
        let keep = Command::FuzzKeep {
            target: "demo_crash".to_string(),
            input: "/tmp/crash-1".to_string(),
        };
        assert_eq!(
            parse_words("fuzz --keep demo_crash /tmp/crash-1").unwrap(),
            keep
        );
        assert_eq!(
            parse_words("fuzz demo_crash /tmp/crash-1 --keep").unwrap(),
            keep
        );
        let needs = "`fuzz --keep` needs a target and an input";
        let alone = "`fuzz --keep` takes no --list, --all, --runs or --seconds";
        for (bad, expected) in [
            ("fuzz --keep", needs),
            ("fuzz --keep demo_crash", needs),
            ("fuzz --keep a b c", needs),
            ("fuzz --keep --keep a b", "--keep is given twice"),
            ("fuzz --keep a b --runs 5", alone),
            ("fuzz --keep a b --seconds 5", alone),
            ("fuzz --keep a b --all", alone),
            ("fuzz --list --keep", alone),
        ] {
            assert_eq!(
                parse_words(bad),
                Err(XtaskError::Usage(expected.to_string())),
                "{bad:?}"
            );
        }
    }

    // spec: none - phase plan E0, section 2: "unknown arguments are errors"
    // (exit 2). The two budgets exclude each other (2.1: "[--runs N |
    // --seconds N]"), `--list` stands alone, and a run needs one target.
    #[test]
    fn fuzz_command_lines_that_say_too_little_or_too_much_are_usage_errors() {
        for (bad, expected) in [
            ("fuzz", "`fuzz` needs a target or --list"),
            (
                "fuzz --list json_parse",
                "`fuzz --list` takes no further argument",
            ),
            (
                "fuzz json_parse --list",
                "`fuzz --list` takes no further argument",
            ),
            (
                "fuzz --list --runs 5",
                "`fuzz --list` takes no further argument",
            ),
            (
                "fuzz --list --seconds 5",
                "`fuzz --list` takes no further argument",
            ),
            ("fuzz a b", "`fuzz` takes one target, got \"a\" and \"b\""),
            ("fuzz a --runs", "--runs needs a value"),
            ("fuzz a --runs 0", "--runs needs a number from 1 on"),
            ("fuzz a --runs x", "--runs needs a number from 1 on"),
            ("fuzz a --seconds 0", "--seconds needs a number from 1 on"),
            ("fuzz a --seconds -1", "--seconds needs a number from 1 on"),
            ("fuzz a --runs 1 --runs 2", "--runs is given twice"),
            (
                "fuzz a --runs 1 --seconds 2",
                "--runs and --seconds exclude each other",
            ),
            ("fuzz a --asan", "`fuzz` does not know \"--asan\""),
            ("fuzz --runs 5", "`fuzz` needs a target or --list"),
        ] {
            assert_eq!(
                parse_words(bad),
                Err(XtaskError::Usage(expected.to_string())),
                "{bad:?}"
            );
        }
    }

    // spec: none - phase plan E0, 2.1: "cargo xtask linux image [--arch
    // arm64|amd64]" and "cargo xtask linux [--arch arm64|amd64] -- <xtask
    // arguments>": `image` is the word right after `linux`, and both read
    // as invocations when no `--root` is given anywhere.
    #[test]
    fn the_linux_commands_are_invocations_without_root() {
        for line in ["linux image", "linux -- check --tier fast"] {
            let arguments: Vec<String> = line.split_whitespace().map(str::to_string).collect();
            let invocation = parse_invocation(&arguments).expect(line);
            assert_eq!(invocation.root, None, "{line}");
        }
        let error = parse_words("linux --arch arm64 image").expect_err("image after --arch");
        assert!(matches!(error, XtaskError::Usage(_)), "{error}");
    }
}
