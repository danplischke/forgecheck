//! The step `unsafe-runs` (`UR001`, phase plan E0, 2.1, the nightly tier
//! on H): the test suites of the crates that hold `unsafe` code run under
//! Miri (on H and, interpreted from the host, on both Linux targets) and
//! under AddressSanitizer and ThreadSanitizer on H, with the pinned nightly
//! (CLAUDE.md rule 7: "a test that runs under Miri or a sanitizer").
//!
//! The runs are data, [`RUNS_FILE`], one per line: the tool, the target,
//! the package, cargo's selection of test targets, Miri flags, the tests
//! left out, and the reason when anything is selected, flagged or left
//! out. They need environment variables (`MIRIFLAGS`, `RUSTFLAGS`), which
//! a line of `tiers.tsv` cannot carry; that is why this is a step of its
//! own and not a tier line per run.

use crate::error::{Finding, XtaskError};
use crate::mutants::exclude::MIN_REASON;
use crate::process::finding;
use std::path::Path;

/// The list of runs, from the root.
pub const RUNS_FILE: &str = "tools/xtask/unsafe-runs.tsv";

/// Its first line.
pub const HEADER: &str = "tool\ttarget\tpackage\tselect\tmiri-flags\tskip\treason";

/// The flag every Miri run gets: the tests of `pdf-env` and `testrt` read
/// files, the clock and the random device as in the ordinary run, which
/// Miri's isolation would refuse.
pub const MIRI_ALWAYS: &str = "-Zmiri-disable-isolation";

/// The program a run uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// Miri, `cargo miri test`.
    Miri,
    /// AddressSanitizer, `-Zsanitizer=address -Zbuild-std`.
    Asan,
    /// ThreadSanitizer, `-Zsanitizer=thread -Zbuild-std`.
    Tsan,
}

impl Tool {
    /// The word in the first column.
    pub fn name(self) -> &'static str {
        match self {
            Tool::Miri => "miri",
            Tool::Asan => "asan",
            Tool::Tsan => "tsan",
        }
    }
}

/// One line of [`RUNS_FILE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The 1-based line.
    pub line: usize,
    /// The program.
    pub tool: Tool,
    /// The target triple.
    pub target: String,
    /// The package.
    pub package: String,
    /// cargo's selection of test targets (`--lib`, `--doc`, `--test real`);
    /// empty for all of them.
    pub select: Vec<String>,
    /// Miri flags besides [`MIRI_ALWAYS`].
    pub miri_flags: Vec<String>,
    /// Test names handed to the harness as `--skip`.
    pub skip: Vec<String>,
}

/// The targets Miri interprets from the host (2.1).
pub const MIRI_TARGETS: [&str; 3] = [
    "aarch64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
];

/// The target the sanitisers run on: the host, where the nightly is.
pub const SANITIZER_TARGET: &str = "aarch64-apple-darwin";

/// Reads the text of [`RUNS_FILE`].
///
/// # Errors
///
/// An environment error naming the file and the line for a line it cannot
/// read: an unknown tool, a target the tool does not run on, an empty
/// package, Miri flags on a sanitizer run or flags that are not Miri's, an
/// empty skip name, or a reason that is missing (shorter than
/// [`MIN_REASON`]) where something is selected, flagged or left out, or
/// present where nothing is.
pub fn parse(text: &str) -> Result<Vec<Run>, XtaskError> {
    let at =
        |line: usize, what: String| XtaskError::Environment(format!("{RUNS_FILE}:{line}: {what}"));
    let mut lines = text.lines().enumerate().map(|(i, line)| (i + 1, line));
    match lines.next() {
        Some((_, header)) if header == HEADER => {}
        _ => return Err(at(1, format!("the first line is not {HEADER:?}"))),
    }
    let list = |field: &str, separator: char| -> Vec<String> {
        match field {
            "-" => Vec::new(),
            _ => field.split(separator).map(str::to_string).collect(),
        }
    };
    let mut runs = Vec::new();
    for (line, text) in lines.filter(|(_, text)| !text.is_empty()) {
        let fields: Vec<&str> = text.split('\t').collect();
        let [tool, target, package, select, flags, skip, reason] = fields.as_slice() else {
            return Err(at(
                line,
                format!("{} fields; a line has 7 fields", fields.len()),
            ));
        };
        let tool = [Tool::Miri, Tool::Asan, Tool::Tsan]
            .into_iter()
            .find(|t| t.name() == *tool)
            .ok_or_else(|| at(line, format!("the tool `{tool}` is not miri, asan or tsan")))?;
        let targets: &[&str] = match tool {
            Tool::Miri => &MIRI_TARGETS,
            Tool::Asan | Tool::Tsan => &[SANITIZER_TARGET],
        };
        if !targets.contains(target) {
            return Err(at(
                line,
                format!("{} does not run on {target}", tool.name()),
            ));
        }
        if package.is_empty() {
            return Err(at(line, "the package is empty".to_string()));
        }
        let miri_flags = list(flags, ' ');
        if tool != Tool::Miri && !miri_flags.is_empty() {
            return Err(at(line, format!("Miri flags on a run of {}", tool.name())));
        }
        if let Some(flag) = miri_flags.iter().find(|f| !f.starts_with("-Zmiri-")) {
            return Err(at(line, format!("`{flag}` is not a Miri flag")));
        }
        let skip = list(skip, ',');
        if skip.iter().any(String::is_empty) {
            return Err(at(line, "an empty name in skip".to_string()));
        }
        let select = list(select, ' ');
        let needs_reason = !(select.is_empty() && miri_flags.is_empty() && skip.is_empty());
        match (needs_reason, *reason) {
            (true, reason) if reason.chars().count() < MIN_REASON => {
                return Err(at(
                    line,
                    format!("the reason has fewer than {MIN_REASON} characters"),
                ));
            }
            (false, reason) if reason != "-" => {
                return Err(at(
                    line,
                    "a reason, but nothing is selected, flagged or left out; write `-`".to_string(),
                ));
            }
            _ => {}
        }
        runs.push(Run {
            line,
            tool,
            target: (*target).to_string(),
            package: (*package).to_string(),
            select,
            miri_flags,
            skip,
        });
    }
    Ok(runs)
}

/// cargo's arguments and the environment of a run.
pub fn command(run: &Run) -> (Vec<String>, Vec<(String, String)>) {
    let mut args: Vec<String> = match run.tool {
        Tool::Miri => vec!["miri".to_string(), "test".to_string()],
        Tool::Asan | Tool::Tsan => vec!["test".to_string()],
    };
    args.extend(["--locked", "--offline", "--no-fail-fast"].map(str::to_string));
    if run.tool != Tool::Miri {
        args.push("-Zbuild-std".to_string());
    }
    args.extend(["-p".to_string(), run.package.clone()]);
    args.extend(["--target".to_string(), run.target.clone()]);
    args.extend(run.select.iter().cloned());
    if !run.skip.is_empty() {
        args.push("--".to_string());
        for name in &run.skip {
            args.extend(["--skip".to_string(), name.clone()]);
        }
    }
    let (flag, dir) = match run.tool {
        Tool::Miri => {
            let flags: Vec<&str> = std::iter::once(MIRI_ALWAYS)
                .chain(run.miri_flags.iter().map(String::as_str))
                .collect();
            return (args, vec![("MIRIFLAGS".to_string(), flags.join(" "))]);
        }
        Tool::Asan => ("-Zsanitizer=address", "target/asan"),
        Tool::Tsan => ("-Zsanitizer=thread", "target/tsan"),
    };
    let env = vec![
        ("RUSTFLAGS".to_string(), flag.to_string()),
        ("RUSTDOCFLAGS".to_string(), flag.to_string()),
        ("CARGO_TARGET_DIR".to_string(), dir.to_string()),
    ];
    (args, env)
}

/// The finding for a run whose cargo exited with `code` (`None`: killed by
/// a signal).
pub fn failed(run: &Run, code: Option<i32>) -> Finding {
    let exit = code.map_or_else(
        || "was killed by a signal".to_string(),
        |c| format!("exits {c}"),
    );
    finding(
        "UR001",
        format!("{RUNS_FILE}:{}", run.line),
        format!(
            "{} of {} on {} {exit}",
            run.tool.name(),
            run.package,
            run.target
        ),
    )
}

/// Runs every line with the cargo of the pinned nightly in `nightly_bin`
/// (the toolchain's `bin` directory) in the repository at `root`: one line
/// per run that passes, one finding per run that does not.
pub(crate) fn run_all(
    root: &Path,
    nightly_bin: &Path,
) -> Result<(Vec<String>, Vec<Finding>), XtaskError> {
    let text = std::fs::read_to_string(root.join(RUNS_FILE))
        .map_err(|e| XtaskError::Environment(format!("{RUNS_FILE}: {e}")))?;
    let cargo = nightly_bin.join("cargo");
    if !cargo.is_file() {
        return Err(XtaskError::Environment(format!(
            "the pinned nightly has no cargo at {}",
            cargo.display()
        )));
    }
    let path = match std::env::var_os("PATH") {
        Some(rest) => {
            let mut all = vec![nightly_bin.to_path_buf()];
            all.extend(std::env::split_paths(&rest));
            std::env::join_paths(all).map_err(|e| XtaskError::Environment(format!("PATH: {e}")))?
        }
        None => nightly_bin.as_os_str().to_os_string(),
    };
    let (mut lines, mut findings) = (Vec::new(), Vec::new());
    for run in parse(&text)? {
        let (args, env) = command(&run);
        let status = std::process::Command::new(&cargo)
            .args(&args)
            .envs(env)
            .env("PATH", &path)
            .env_remove("RUSTUP_TOOLCHAIN")
            .env_remove("RUSTC")
            .current_dir(root)
            .stdout(std::process::Stdio::null())
            .status()
            .map_err(|e| XtaskError::Environment(format!("{}: {e}", cargo.display())))?;
        if status.success() {
            lines.push(format!(
                "{} of {} on {}: passed",
                run.tool.name(),
                run.package,
                run.target
            ));
        } else {
            findings.push(failed(&run, status.code()));
        }
    }
    Ok((lines, findings))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(rows: &[&str]) -> String {
        let mut text = format!("{HEADER}\n");
        for row in rows {
            text.push_str(row);
            text.push('\n');
        }
        text
    }

    const REASON: &str = "proc_pid_rusage is a foreign function Miri cannot call";

    fn words(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_string).collect()
    }

    // spec: none - phase plan E0, 2.1, the nightly tier: "Miri (`pdf-env`,
    // `testrt`); additionally `--target aarch64-unknown-linux-gnu` and
    // `--target x86_64-unknown-linux-gnu`" and "TSan (real pool and
    // `sync`), ASan" on H. A run that leaves tests out says why, like an
    // equivalent mutant (6.10), so that nothing is dropped silently.
    #[test]
    fn the_runs_are_read_with_their_selection_flags_and_skips() {
        let text = file(&[
            "miri\taarch64-apple-darwin\tpdf-env\t-\t-\t-\t-",
            &format!(
                "miri\tx86_64-unknown-linux-gnu\ttestrt\t--lib\t-Zmiri-ignore-leaks\tinstr::,fuzz::a\t{REASON}"
            ),
            "tsan\taarch64-apple-darwin\tpdf-env\t--test real\t-\t-\tthe pool and sync are in the real tests",
            "",
        ]);
        let runs = parse(&text).unwrap();
        assert_eq!(
            runs,
            [
                Run {
                    line: 2,
                    tool: Tool::Miri,
                    target: "aarch64-apple-darwin".to_string(),
                    package: "pdf-env".to_string(),
                    select: Vec::new(),
                    miri_flags: Vec::new(),
                    skip: Vec::new(),
                },
                Run {
                    line: 3,
                    tool: Tool::Miri,
                    target: "x86_64-unknown-linux-gnu".to_string(),
                    package: "testrt".to_string(),
                    select: words("--lib"),
                    miri_flags: words("-Zmiri-ignore-leaks"),
                    skip: words("instr:: fuzz::a").into_iter().collect(),
                },
                Run {
                    line: 4,
                    tool: Tool::Tsan,
                    target: "aarch64-apple-darwin".to_string(),
                    package: "pdf-env".to_string(),
                    select: words("--test real"),
                    miri_flags: Vec::new(),
                    skip: Vec::new(),
                },
            ]
        );
    }

    // spec: none - phase plan E0, 2.1: "the pinned nightly is installed on
    // the host only; Miri interprets other targets from the host"; the
    // sanitisers run on H only. Each malformed line is an environment
    // error naming the file and its line, never a run that is left out.
    #[test]
    fn a_line_that_cannot_run_is_an_environment_error_with_its_line() {
        let bad = [
            (
                "valgrind\taarch64-apple-darwin\tpdf-env\t-\t-\t-\t-",
                "valgrind",
            ),
            (
                "miri\tx86_64-apple-darwin\tpdf-env\t-\t-\t-\t-",
                "x86_64-apple-darwin",
            ),
            (
                "asan\taarch64-unknown-linux-gnu\tpdf-env\t-\t-\t-\t-",
                "aarch64-unknown-linux-gnu",
            ),
            ("miri\taarch64-apple-darwin\t\t-\t-\t-\t-", "package"),
            (
                &format!(
                    "asan\taarch64-apple-darwin\tpdf-env\t-\t-Zmiri-ignore-leaks\t-\t{REASON}"
                ),
                "Miri flags",
            ),
            (
                &format!("miri\taarch64-apple-darwin\tpdf-env\t-\t-Cdebug\t-\t{REASON}"),
                "-Cdebug",
            ),
            (
                &format!("miri\taarch64-apple-darwin\tpdf-env\t-\t-\ta,,b\t{REASON}"),
                "skip",
            ),
            (
                "miri\taarch64-apple-darwin\tpdf-env\t--lib\t-\t-\t-",
                "reason",
            ),
            (
                "miri\taarch64-apple-darwin\tpdf-env\t-\t-\tinstr::\ttoo short",
                "reason",
            ),
            (
                "miri\taarch64-apple-darwin\tpdf-env\t-\t-\t-\ta reason where nothing is left out",
                "reason",
            ),
            ("miri\taarch64-apple-darwin\tpdf-env\t-\t-\t-", "7 fields"),
        ];
        for (row, word) in bad {
            let error = parse(&file(&[row])).unwrap_err();
            assert!(matches!(error, XtaskError::Environment(_)), "{row}");
            let text = error.to_string();
            assert!(
                text.contains(&format!("{RUNS_FILE}:2")) && text.contains(word),
                "{row}: {text}"
            );
        }
        let header = parse("tool\ttarget\n").unwrap_err().to_string();
        assert!(header.contains(&format!("{RUNS_FILE}:1")), "{header}");
    }

    // spec: rules:conventions:9
    // CLAUDE.md, "Code conventions": "a pinned nightly is a listed test tool
    // for Miri and sanitisers only"; what it builds goes to target/miri,
    // target/asan and target/tsan, never to the build the gate ships or
    // checks. Phase plan E0, 2.1: every cargo command a gate starts
    // carries `--locked --offline`; A11's result: ASan is
    // `-Zsanitizer=address`, TSan `-Zsanitizer=thread -Zbuild-std`, and
    // the doctests need the flag in `RUSTDOCFLAGS` as well (seen in A19:
    // without it they fail with "mixing `-Zsanitizer` will cause an ABI
    // mismatch"). Each sanitizer builds in its own directory, so the
    // ordinary build under target/ is not thrown away.
    #[test]
    fn a_run_becomes_the_cargo_command_of_its_tool() {
        let mut miri = Run {
            line: 2,
            tool: Tool::Miri,
            target: "aarch64-unknown-linux-gnu".to_string(),
            package: "testrt".to_string(),
            select: words("--lib"),
            miri_flags: words("-Zmiri-ignore-leaks"),
            skip: words("instr:: fuzz::a"),
        };
        assert_eq!(
            command(&miri),
            (
                words(
                    "miri test --locked --offline --no-fail-fast -p testrt --target aarch64-unknown-linux-gnu --lib -- --skip instr:: --skip fuzz::a"
                ),
                vec![(
                    "MIRIFLAGS".to_string(),
                    "-Zmiri-disable-isolation -Zmiri-ignore-leaks".to_string()
                )]
            )
        );
        miri.select.clear();
        miri.miri_flags.clear();
        miri.skip.clear();
        assert_eq!(
            command(&miri),
            (
                words(
                    "miri test --locked --offline --no-fail-fast -p testrt --target aarch64-unknown-linux-gnu"
                ),
                vec![("MIRIFLAGS".to_string(), MIRI_ALWAYS.to_string())]
            )
        );
        for (tool, flag, dir) in [
            (Tool::Asan, "-Zsanitizer=address", "target/asan"),
            (Tool::Tsan, "-Zsanitizer=thread", "target/tsan"),
        ] {
            let run = Run {
                line: 3,
                tool,
                target: SANITIZER_TARGET.to_string(),
                package: "pdf-env".to_string(),
                select: Vec::new(),
                miri_flags: Vec::new(),
                skip: words("x"),
            };
            assert_eq!(
                command(&run),
                (
                    words(
                        "test --locked --offline --no-fail-fast -Zbuild-std -p pdf-env --target aarch64-apple-darwin -- --skip x"
                    ),
                    vec![
                        ("RUSTFLAGS".to_string(), flag.to_string()),
                        ("RUSTDOCFLAGS".to_string(), flag.to_string()),
                        ("CARGO_TARGET_DIR".to_string(), dir.to_string()),
                    ]
                ),
                "{tool:?}"
            );
            assert!(crate::tiers::is_locked_and_offline(&command(&run).0));
        }
    }

    // spec: none - phase plan E0, 2.1: the finding names the run; cargo
    // killed by a signal (the memory guard) is a finding as well.
    #[test]
    fn a_failed_run_is_ur001_at_its_line() {
        let run = Run {
            line: 5,
            tool: Tool::Tsan,
            target: SANITIZER_TARGET.to_string(),
            package: "pdf-env".to_string(),
            select: Vec::new(),
            miri_flags: Vec::new(),
            skip: Vec::new(),
        };
        assert_eq!(
            failed(&run, Some(101)).to_string(),
            format!("UR001 {RUNS_FILE}:5: tsan of pdf-env on aarch64-apple-darwin exits 101")
        );
        assert_eq!(
            failed(&run, None).to_string(),
            format!(
                "UR001 {RUNS_FILE}:5: tsan of pdf-env on aarch64-apple-darwin was killed by a signal"
            )
        );
    }

    // spec: plan:3.14:40 plan:3.14:76
    // docs/plan.md, 3.14: the parts the simulator cannot reach "are covered
    // by running the real thread pool under ThreadSanitizer and Miri on"
    // the host. Phase plan E0, 2.1: the repository's list holds Miri for
    // `pdf-env` (whose library tests run the real pool) and `testrt` on the
    // three targets and both sanitisers for both crates on H.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn the_repository_runs_both_crates_under_every_tool() {
        let text =
            std::fs::read_to_string(format!("{}/{RUNS_FILE}", crate::fixture_root())).unwrap();
        let runs = parse(&text).unwrap();
        for package in ["pdf-env", "testrt"] {
            for target in MIRI_TARGETS {
                assert!(
                    runs.iter().any(|r| r.tool == Tool::Miri
                        && r.package == package
                        && r.target == target),
                    "miri {package} {target}"
                );
            }
            for tool in [Tool::Asan, Tool::Tsan] {
                assert!(
                    runs.iter().any(|r| r.tool == tool && r.package == package),
                    "{tool:?} {package}"
                );
            }
        }
    }

    // spec: none - phase plan E0, 2.1, as for equivalent mutants (6.10): a
    // reason has at least `MIN_REASON` characters; one of exactly that
    // many is enough.
    #[test]
    fn a_reason_of_the_least_length_is_enough() {
        let row =
            |reason: &str| format!("miri\taarch64-apple-darwin\tpdf-env\t--lib\t-\t-\t{reason}");
        let least = "é".repeat(MIN_REASON);
        assert_eq!(parse(&file(&[&row(&least)])).unwrap().len(), 1);
        let short = "é".repeat(MIN_REASON - 1);
        assert!(parse(&file(&[&row(&short)])).is_err());
    }

    // spec: none - phase plan E0, 2.1, the nightly tier: each run is the
    // cargo of the pinned nightly, whose directory comes first on `PATH`
    // with the rest of `PATH` after it, so the programs cargo starts are
    // found; a run that passes is one line.
    #[test]
    #[cfg(unix)]
    fn a_run_finds_the_programs_of_path() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("xtask-unsafe-runs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        std::fs::create_dir_all(root.join("tools/xtask")).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            root.join(RUNS_FILE),
            file(&["miri\taarch64-apple-darwin\tpdf-env\t-\t-\t-\t-"]),
        )
        .unwrap();
        let cargo = bin.join("cargo");
        std::fs::write(&cargo, "#!/bin/sh\nexec ls / >/dev/null\n").unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            run_all(&root, &bin).unwrap(),
            (
                vec!["miri of pdf-env on aarch64-apple-darwin: passed".to_string()],
                Vec::new()
            )
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
