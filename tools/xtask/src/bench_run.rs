//! The part of `xtask bench`, `size` and `ledger check` that touches the
//! world: it finds the benchmarks of the tree, has `cargo` build them, runs
//! them (on Linux arm64 also under Callgrind) and reads the ledger. What
//! the figures mean is decided in [`crate::bench`] and [`crate::ledger`];
//! the tests of this module are `tests/bench.rs`.
//!
//! No command here writes a tracked file (phase plan E0, 2.1): `bench
//! --record` and `bench --reference` print the rows, and a person enters
//! them into `docs/resource-ledger.md`. `--record` prints no row for a
//! counter over its budget and fails with `BN002` (decision U17-E1).

use crate::bench::{self, Probe, Recorded};
use crate::cli::BenchMode;
use crate::error::{Finding, XtaskError};
use crate::ledger::{self, BenchFile, LEDGER_FILE, Ledger, Plan, Row, SizeRow, target_name};
use crate::process::environment;
use crate::run::{Programs, cargo, read};
use crate::tiers::Target;
use std::path::{Path, PathBuf};
use std::process::Command;
use testkit::bench::Report;

/// Resolve the CLI package for workspaces with a single renderer.
pub(crate) fn cli_package(root: &Path) -> Result<String, XtaskError> {
    let mut packages = members(root)?
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| name.ends_with("-cli"));
    match (packages.next(), packages.next()) {
        (Some(name), None) => Ok(name),
        _ => Err(environment(
            "expected one workspace package ending in -cli".into(),
        )),
    }
}

/// A benchmark of the tree: `<member>/benches/<name>.rs` (phase plan E0,
/// 2.10).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Bench {
    /// The package of the member.
    package: String,
    /// The file's name without `.rs`, which is the benchmark's name.
    name: String,
    /// The file, from the root, with `/`.
    path: String,
}

/// The package names of the workspace's members, each with its directory.
fn members(root: &Path) -> Result<Vec<(String, String)>, XtaskError> {
    let manifest = crate::manifest::parse(&read(root, "Cargo.toml")?)
        .map_err(|e| environment(format!("Cargo.toml:{}: {}", e.line, e.text)))?;
    let Some(workspace) = manifest.workspace else {
        return Err(environment("Cargo.toml has no [workspace]".to_string()));
    };
    let mut members = Vec::new();
    for member in workspace.members {
        if member.contains(['*', '?', '[']) {
            return Err(environment(format!(
                "Cargo.toml: the member {member:?} is a pattern; the benchmarks are looked for in members that are written out"
            )));
        }
        let path = format!("{member}/Cargo.toml");
        let manifest = crate::manifest::parse(&read(root, &path)?)
            .map_err(|e| environment(format!("{path}:{}: {}", e.line, e.text)))?;
        let Some(package) = manifest.name else {
            return Err(environment(format!("{path} names no package")));
        };
        members.push((package, member));
    }
    Ok(members)
}

/// The benchmarks of the tree, in the order of their paths.
fn benches(root: &Path) -> Result<Vec<Bench>, XtaskError> {
    let mut found = Vec::new();
    for (package, member) in members(root)? {
        let directory = format!("{member}/benches");
        let entries = match std::fs::read_dir(root.join(&directory)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(environment(format!("{directory}: {e}"))),
        };
        for entry in entries {
            let entry = entry.map_err(|e| environment(format!("{directory}: {e}")))?;
            let file = entry.file_name();
            let Some(name) = file.to_str().and_then(|file| file.strip_suffix(".rs")) else {
                continue;
            };
            found.push(Bench {
                package: package.clone(),
                name: name.to_string(),
                path: format!("{directory}/{name}.rs"),
            });
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

/// Where build output of the tree goes: `CARGO_TARGET_DIR`, else `target`
/// in the root.
fn target_dir(root: &Path) -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => root.join(dir),
        None => root.join("target"),
    }
}

/// What a program printed on standard output, when it ended well.
fn output_of(command: Command, what: &str) -> Result<String, XtaskError> {
    output_when(command, what, |code| code == 0)
}

/// What a benchmark printed on standard output. A benchmark that is over
/// its own budget ends with 1 after its line (`testrt::bench_finish`); the
/// line is read all the same and the comparison reports it.
fn output_of_bench(command: Command, what: &str) -> Result<String, XtaskError> {
    output_when(command, what, |code| code == 0 || code == 1)
}

/// What a program printed on standard output, when `accepted` takes the
/// code it ended with.
fn output_when(
    mut command: Command,
    what: &str,
    accepted: fn(i32) -> bool,
) -> Result<String, XtaskError> {
    let output = command
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| environment(format!("{what}: {e}")))?;
    if !output.status.code().is_some_and(accepted) {
        return Err(environment(format!(
            "{what} ended with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    // Mutation: the digit in this message is text.
    String::from_utf8(output.stdout)
        .map_err(|_| environment(format!("{what} printed text that is not UTF-8")))
}

/// The command that has `cargo` build the benchmarks `benches` and print
/// where it put each program.
fn build_command(root: &Path, programs: &Programs, benches: &[Bench]) -> Command {
    let mut command = cargo(programs, root);
    command.args([
        "bench",
        "--no-run",
        "--locked",
        "--offline",
        "--message-format=json",
    ]);
    // A package named twice is one package to `cargo`.
    for bench in benches {
        command.args(["-p", &bench.package]);
    }
    for bench in benches {
        command.args(["--bench", &bench.name]);
    }
    command
}

/// Has `cargo` build the benchmarks and returns the program of each, in
/// the order given.
fn build(root: &Path, programs: &Programs, benches: &[Bench]) -> Result<Vec<PathBuf>, XtaskError> {
    if benches.is_empty() {
        return Ok(Vec::new());
    }
    let command = build_command(root, programs, benches);
    let messages = output_of(command, "cargo bench --no-run")?;
    benches
        .iter()
        .map(|bench| {
            bench::executable(&messages, &bench.name)
                .map(PathBuf::from)
                .ok_or_else(|| {
                    environment(format!(
                        "cargo built no program for the benchmark {}",
                        bench.name
                    ))
                })
        })
        .collect()
}

/// Runs a benchmark's program in the root and reads its line. The program
/// ends with 1 when it is over its own budget; its line is read all the
/// same, and the comparison reports it.
fn report(root: &Path, program: &Path, bench: &Bench) -> Result<Report, XtaskError> {
    let mut command = Command::new(program);
    command.current_dir(root);
    let printed = output_of_bench(command, &bench.name)?;
    let line = printed.lines().last().unwrap_or_default();
    let report = Report::parse_line(line)
        .map_err(|e| environment(format!("{}: its line is not a report: {}", bench.name, e.0)))?;
    if report.name != bench.name {
        return Err(environment(format!(
            "{} reports as {:?}; a benchmark is named as its file",
            bench.path, report.name
        )));
    }
    Ok(report)
}

/// One run under Callgrind with `calls` calls of the workload: the count
/// of instructions. The program gets an empty environment, fixed arguments
/// and the root as its directory (phase plan E0, 5.1).
// mutant-equivalent: not equivalent, but out of reach: valgrind is
// installed only in the Linux arm64 container, where the unit tests of a
// mutant do not run; `the_gate_counts_instructions_under_callgrind` in
// tests/bench.rs checks the count there.
fn callgrind_run(
    root: &Path,
    program: &Path,
    bench: &Bench,
    calls: u64,
) -> Result<u64, XtaskError> {
    let directory = target_dir(root).join("bench");
    std::fs::create_dir_all(&directory)
        .map_err(|e| environment(format!("{}: {e}", directory.display())))?;
    let out = directory.join(format!("callgrind.{}.out", bench.name));
    let _ = std::fs::remove_file(&out);
    let valgrind = ["/usr/bin/valgrind", "/usr/local/bin/valgrind"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .ok_or_else(|| {
            environment(
                "valgrind is not installed; the instruction gate runs in the Linux arm64 container (`cargo xtask linux --arch arm64 -- bench --compare`)"
                    .to_string(),
            )
        })?;
    let mut command = Command::new(valgrind);
    // mutant-equivalent: not equivalent, but out of reach: valgrind is
    // installed only in the Linux arm64 container, where the unit tests of a
    // mutant do not run; `the_gate_counts_instructions_under_callgrind` in
    // tests/bench.rs checks the count there.
    command
        .env_clear()
        .current_dir(root)
        .arg("--tool=callgrind")
        // `valgrind --help` (3.24.0) lists the hint `fallback-llsc` among
        // the "unusual sim behaviours"; what it does is stated here from
        // measurement, not from its manual, which the image does not
        // hold, and the mechanism is assumed from its name: the load-linked and store-conditional pair of arm64 is
        // then emulated instead of being run on the processor. Run on
        // the processor, a store-conditional fails now and then for no
        // reason of the program's (the instrumented code between the two
        // is long), and every failure is one more turn of the retry loop
        // of an atomic: measured on 2026-12-08 in the arm64 container,
        // `json_parse_1mib --repeat 2` gave 200297692 once and 200297686
        // three times without the hint and 200295058 four times with it;
        // `arlington_load_all` differed by 10 without it and gave
        // 1098376685 four times with it. The counting allocator is such
        // an atomic, so without the hint no benchmark that allocates
        // could pass `BN003`.
        .arg("--sim-hints=fallback-llsc")
        .arg(format!("--callgrind-out-file={}", out.display()))
        .arg(program)
        .args(["--repeat", &calls.to_string()]);
    let what = format!("{} under Callgrind", bench.name);
    output_of_bench(command, &what)?;
    let text = std::fs::read_to_string(&out)
        .map_err(|e| environment(format!("{}: {e}", out.display())))?;
    bench::callgrind_total(&text).ok_or_else(|| {
        environment(format!(
            "{}: no count of instructions (`events: Ir` and `summary:`)",
            out.display()
        ))
    })
}

/// The instructions of one call of the workload under Callgrind: two runs
/// with one call and two with two; a pair that differs is `BN003`.
// mutant-equivalent: not equivalent, but out of reach: valgrind is
// installed only in the Linux arm64 container, where the unit tests of a
// mutant do not run; `the_gate_counts_instructions_under_callgrind` in
// tests/bench.rs checks the count there.
fn callgrind(
    root: &Path,
    program: &Path,
    bench: &Bench,
    line: usize,
) -> Result<Result<u64, Finding>, XtaskError> {
    let run = |calls| callgrind_run(root, program, bench, calls);
    // mutant-equivalent: not equivalent, but out of reach: valgrind is
    // installed only in the Linux arm64 container, where the unit tests of a
    // mutant do not run; `the_gate_counts_instructions_under_callgrind` in
    // tests/bench.rs checks the count there.
    let once = [run(1)?, run(1)?];
    // mutant-equivalent: not equivalent, but out of reach: valgrind is
    // installed only in the Linux arm64 container, where the unit tests of a
    // mutant do not run; `the_gate_counts_instructions_under_callgrind` in
    // tests/bench.rs checks the count there.
    let twice = [run(2)?, run(2)?];
    Ok(bench::callgrind_instructions(
        &bench.name,
        line,
        once,
        twice,
    ))
}

/// The machine, asked of the operating system.
struct Machine;

impl Probe for Machine {
    fn model(&self) -> Result<String, String> {
        let mut command = Command::new("/usr/sbin/sysctl");
        command.args(["-n", "hw.model"]);
        output_of(command, "sysctl -n hw.model")
            .map(|model| model.trim().to_string())
            .map_err(|e| e.to_string())
    }

    // mutant-equivalent: (replace with Ok(false), Ok(true)) not equivalent,
    // but out of reach: the answer is the machine's power state when the
    // test runs, which no test sets.
    fn on_battery(&self) -> Result<bool, String> {
        let mut command = Command::new("/usr/bin/pmset");
        command.args(["-g", "batt"]);
        let printed = output_of(command, "pmset -g batt").map_err(|e| e.to_string())?;
        bench::drawing_from_battery(&printed)
            .ok_or_else(|| format!("`pmset -g batt` printed {printed:?}"))
    }
}

/// The name of the machine for a row: the model on macOS; in the Linux
/// container, which cannot see what it runs on, `container`.
fn machine() -> String {
    if cfg!(target_os = "macos") {
        Machine.model().unwrap_or_else(|_| "unknown".to_string())
    } else {
        "container".to_string()
    }
}

/// What every row of a run says: target, machine, toolchain and commit.
struct Run {
    target: Target,
    machine: String,
    toolchain: String,
    commit: String,
}

impl Run {
    fn new(root: &Path) -> Result<Run, XtaskError> {
        let target = match Target::host() {
            Some(target @ (Target::H | Target::La)) => target,
            Some(other) => {
                return Err(environment(format!(
                    "benchmarks are not run on {}: it is translated or emulated here, and its counters would describe the translator (phase plan E0, 2.2)",
                    target_name(other)
                )));
            }
            None => {
                return Err(environment(
                    "this platform is not one of the four gate targets".to_string(),
                ));
            }
        };
        let file = crate::pin::parse_toolchain_file(&read(root, "rust-toolchain.toml")?)
            .map_err(|e| environment(format!("rust-toolchain.toml: {e}")))?;
        let passed_in = std::env::var(crate::linux::HEAD_VARIABLE).ok();
        let head = crate::gate::resolve_head(passed_in.as_deref(), || {
            output_of(git(root, &["rev-parse", "HEAD"]), "git rev-parse HEAD")
                .map_err(|e| e.to_string())
        })?;
        Ok(Run {
            target,
            machine: machine(),
            toolchain: file.channel,
            // Twelve digits name a commit of this repository and keep the
            // table readable.
            commit: head.chars().take(12).collect(),
        })
    }

    fn recorded(&self, callgrind: Option<u64>) -> Recorded<'_> {
        Recorded {
            target: self.target,
            machine: &self.machine,
            toolchain: &self.toolchain,
            commit: &self.commit,
            callgrind,
        }
    }
}

/// `git` with `arguments`, on the repository of `root`.
fn git(root: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(root).args(arguments);
    command
}

/// Whether `xtask bench` counts a benchmark's instructions under Callgrind:
/// only on LA, and there as [`bench::under_callgrind`] says for its row
/// (phase plan E0, 5.3); `record` for `--record`.
fn counts_instructions(target: Target, row: Option<&Row>, record: bool) -> bool {
    target == Target::La && bench::under_callgrind(row, record)
}

/// The line of the ledger a finding about a benchmark names: that of its
/// row, or line 1 when it has none, as [`bench::no_row`].
fn line_of(row: Option<&Row>) -> usize {
    row.map_or(1, |row| row.line)
}

/// `--record` for one benchmark: its row for the ledger, or none when a
/// counter is over its budget; that finding goes to `findings` (decision
/// U17-E1).
fn record_bench(
    report: &Report,
    row: Option<&Row>,
    with: &Recorded<'_>,
    ledger: &Ledger,
    findings: &mut Vec<Finding>,
) -> Option<String> {
    let over = bench::over_budget(report, with.callgrind, line_of(row));
    let printed = over
        .is_empty()
        .then(|| bench::record_row(report, with, ledger));
    findings.extend(over);
    printed
}

/// `--record` for one size or count: its row for the ledger, or none when
/// it is over the budget of its row; that finding goes to `findings`.
fn record_size(
    size: &Size,
    row: Option<&SizeRow>,
    with: &Recorded<'_>,
    findings: &mut Vec<Finding>,
) -> Option<String> {
    let over = row.map_or_else(Vec::new, |row| bench::size_over_budget(row, size.value));
    let printed = over
        .is_empty()
        .then(|| bench::record_size(&size.what, size.profile, with, size.value, row));
    findings.extend(over);
    printed
}

/// The ledger of the tree; a ledger that cannot be read gives nothing to
/// compare with, so its `LG001` findings end the run.
fn ledger_of(root: &Path) -> Result<Ledger, XtaskError> {
    let (ledger, findings) = ledger::parse(&read(root, LEDGER_FILE)?);
    if findings.is_empty() {
        Ok(ledger)
    } else {
        Err(XtaskError::Findings(findings))
    }
}

/// A measured size or count: its name in the ledger, the build profile it
/// belongs to (`-` for a count), and the value.
struct Size {
    what: String,
    profile: &'static str,
    value: u64,
}

/// The command that builds the program `program` of the package `package` of
/// `root` whose size is measured, with build output below `target`, and the
/// program it leaves.
///
/// The build goes into `size/<key>`, one directory per checkout, the key
/// being the 64-bit FNV-1a hash (Fowler, Noll and Vo) of the root's path,
/// as in `linux::volume_name`. Cargo names the build of a workspace member
/// by its path inside the workspace, and decides freshness by comparing
/// file times; so with one directory for all checkouts that share a target
/// directory, a checkout whose files are older than another checkout's
/// build takes that build for its own, and its size is the other one's.
fn size_build(
    programs: &Programs,
    root: &Path,
    target: &Path,
    package: &str,
    program: &str,
) -> (Command, PathBuf) {
    let mut key: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in root.as_os_str().as_encoded_bytes() {
        key = (key ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    let directory = target.join("size").join(format!("{key:016x}"));
    let mut command = cargo(programs, root);
    command
        .args(["build", "--release", "--locked", "--offline", "-p", package])
        .args(["--config", "profile.release.strip=true", "--target-dir"])
        .arg(&directory);
    (command, directory.join("release").join(program))
}

/// The size of the stripped release program (phase plan E0, 5.1: "`xtask
/// size`: stripped release binary"), built into a directory of its own so
/// that the program that runs is not replaced.
fn program_size(
    root: &Path,
    programs: &Programs,
    package: &str,
    program: &str,
) -> Result<u64, XtaskError> {
    let (command, program) = size_build(programs, root, &target_dir(root), package, program);
    output_of(command, &format!("cargo build --release -p {package}"))?;
    std::fs::metadata(&program)
        .map(|metadata| metadata.len())
        .map_err(|e| environment(format!("{}: {e}", program.display())))
}

/// The sizes and counts of the tree: the two crate counts of the lock
/// file, and the size of each CLI program whose package
/// the workspace has.
fn sizes(root: &Path, programs: &Programs) -> Result<Vec<Size>, XtaskError> {
    let lock = crate::lock::parse(&read(root, crate::lock::LOCK_FILE)?)
        .map_err(|e| environment(format!("{}: {e}", crate::lock::LOCK_FILE)))?;
    let count = |packages: usize| u64::try_from(packages).unwrap_or(u64::MAX);
    let external = lock
        .packages
        .iter()
        .filter(|package| package.source.is_some())
        .count();
    let mut sizes = vec![
        Size {
            what: bench::CRATES_ALL.into(),
            profile: "-",
            value: count(lock.packages.len()),
        },
        Size {
            what: bench::CRATES_EXTERNAL.into(),
            profile: "-",
            value: count(external),
        },
    ];
    for (package, _) in members(root)? {
        let Some(what) = package
            .strip_suffix("-cli")
            .or_else(|| (package == "xtask").then_some("xtask"))
        else {
            continue;
        };
        sizes.push(Size {
            what: what.to_string(),
            profile: "release",
            value: program_size(root, programs, &package, what)?,
        });
    }
    Ok(sizes)
}

/// `xtask bench`: measures every benchmark of the tree and, by `mode`,
/// prints its line, prints the rows for the ledger, holds the figures
/// against the ledger, or prints the rows of reference times. With `only`
/// it measures the benchmark of that name, and no size.
pub fn bench(root: &Path, mode: BenchMode, only: Option<&str>) -> Result<(), XtaskError> {
    let run = Run::new(root)?;
    let toolchain = Programs::from_environment();
    let ledger = match mode {
        BenchMode::Print | BenchMode::Reference => Ledger::default(),
        BenchMode::Record | BenchMode::Compare => ledger_of(root)?,
    };
    let mut benches = benches(root)?;
    if let Some(name) = only {
        benches.retain(|bench| bench.name == name);
        if benches.is_empty() {
            return Err(XtaskError::Usage(format!(
                "no benchmark is called {name:?}"
            )));
        }
    }
    let programs = build(root, &toolchain, &benches)?;
    let mut findings = Vec::new();
    for (bench, program) in benches.iter().zip(&programs) {
        let report = report(root, program, bench)?;
        let row = ledger.row(&bench.name, run.target);
        match mode {
            BenchMode::Print => println!("{}", report.to_json_line()),
            BenchMode::Reference => {
                let time = bench::reference(&report, &Machine)?;
                println!(
                    "| {} | <phase> | {} | {} | ac | {} | {} | {} |",
                    time.benchmark,
                    time.machine,
                    report.profile,
                    time.runs,
                    time.median_ns,
                    run.commit
                );
            }
            BenchMode::Record => {
                let counted = if counts_instructions(run.target, row, true) {
                    callgrind(root, program, bench, line_of(row))?
                        .map_err(|finding| findings.push(finding))
                        .ok()
                } else {
                    None
                };
                let with = run.recorded(counted);
                if let Some(text) = record_bench(&report, row, &with, &ledger, &mut findings) {
                    println!("{text}");
                }
            }
            BenchMode::Compare => {
                let Some(row) = row else {
                    findings.push(bench::no_row(&bench.name, run.target));
                    continue;
                };
                // Callgrind where the row holds something to compare an
                // instruction count with: a baseline or a budget.
                let mut found = Vec::new();
                let counted = if counts_instructions(run.target, Some(row), false) {
                    callgrind(root, program, bench, row.line)?
                        .map_err(|finding| found.push(finding))
                        .ok()
                } else {
                    None
                };
                found.extend(bench::compare(row, &report, counted));
                println!(
                    "{}: allocations {}, peak live bytes {}, instructions {}: {}",
                    bench.name,
                    report.allocations,
                    report.peak_live,
                    counted.map_or("-".to_string(), |counted| counted.to_string()),
                    if found.is_empty() {
                        "inside"
                    } else {
                        "outside"
                    }
                );
                findings.extend(found);
            }
        }
    }
    if only.is_none() && matches!(mode, BenchMode::Record | BenchMode::Compare) {
        for size in sizes(root, &toolchain)? {
            let row = ledger.size(&size.what, run.target);
            if mode == BenchMode::Record {
                if let Some(text) = record_size(&size, row, &run.recorded(None), &mut findings) {
                    println!("{text}");
                }
                continue;
            }
            println!("{} {}", size.what, size.value);
            match row {
                Some(row) => findings.extend(bench::compare_size(row, size.value)),
                None => findings.push(bench::no_row(&size.what, run.target)),
            }
        }
    }
    if findings.is_empty() {
        Ok(())
    } else {
        Err(XtaskError::Findings(findings))
    }
}

/// `xtask size`: prints the sizes and counts of the tree, one a line.
pub fn size(root: &Path) -> Result<(), XtaskError> {
    for size in sizes(root, &Programs::from_environment())? {
        println!("{} {}", size.what, size.value);
    }
    Ok(())
}

/// The phase plans of the tree: `docs/phases/<phase>-plan.md`.
fn plans(root: &Path) -> Result<Vec<Plan>, XtaskError> {
    let directory = "docs/phases";
    let entries = match std::fs::read_dir(root.join(directory)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(environment(format!("{directory}: {e}"))),
    };
    let mut plans = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| environment(format!("{directory}: {e}")))?;
        let file = entry.file_name();
        let Some(phase) = file.to_str().and_then(|file| file.strip_suffix("-plan.md")) else {
            continue;
        };
        plans.push(Plan {
            phase: phase.to_string(),
            text: read(root, &format!("{directory}/{phase}-plan.md"))?,
        });
    }
    plans.sort_by(|a, b| a.phase.cmp(&b.phase));
    Ok(plans)
}

/// The ledger of the last commit, for [`ledger::grown`]. None where the
/// head commit is passed in, which is the container, where there is no
/// git: the comparison is the host's (phase plan E0, 2.1: `ledger check`
/// runs on H). None also when the last commit has no ledger, or one that
/// cannot be read as a whole: then there is no earlier baseline to have
/// grown from, and a line on standard error says so.
// mutant-equivalent: not equivalent, but out of reach of the cap: it runs
// `git` on the repository; `ledger_check_asks_for_an_entry_when_a_baseline_was_raised`
// in tests/bench.rs fails on both replacements (checked by hand,
// 2026-12-16).
fn committed_ledger(root: &Path) -> Result<Option<ledger::Ledger>, XtaskError> {
    if std::env::var_os(crate::linux::HEAD_VARIABLE).is_some() {
        return Ok(None);
    }
    output_of(git(root, &["rev-parse", "HEAD"]), "git rev-parse HEAD")?;
    let shown = git(root, &["show", &format!("HEAD:{LEDGER_FILE}")])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| environment(format!("git show: {e}")))?;
    let text = String::from_utf8_lossy(&shown.stdout);
    let (before, unread) = ledger::parse(&text);
    if !shown.status.success() || !unread.is_empty() {
        eprintln!(
            "ledger check: the last commit has no {LEDGER_FILE} that can be read; no growth is looked for"
        );
        return Ok(None);
    }
    Ok(Some(before))
}

/// `xtask ledger check [--phase <p>]`: the ledger against the benchmarks
/// and the phase plans of the tree, and against the ledger of the last
/// commit.
pub fn ledger_check(root: &Path, phase: Option<&str>) -> Result<(), XtaskError> {
    let (ledger, mut findings) = ledger::parse(&read(root, LEDGER_FILE)?);
    let files: Vec<BenchFile> = benches(root)?
        .into_iter()
        .map(|bench| BenchFile {
            name: bench.name,
            path: bench.path,
        })
        .collect();
    let crates = match phase {
        Some(phase) => {
            crate::process::crates_at_end_of(&read(root, crate::process::PHASES_FILE)?, phase)?
        }
        None => Vec::new(),
    };
    let closing = phase.map(|phase| ledger::Closing {
        phase,
        crates: &crates,
    });
    findings.extend(ledger::check(&ledger, &files, &plans(root)?, closing));
    if let Some(before) = committed_ledger(root)? {
        findings.extend(ledger::grown(&before, &ledger));
    }
    if findings.is_empty() {
        Ok(())
    } else {
        Err(XtaskError::Findings(findings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: none - the size of `xtask` is a gated counter (design plan
    // 3.7; phase plan E0, 5.1, "Binary size"), and two checkouts that share
    // a target directory must not measure each other's program: cargo names
    // the build of a workspace member by its path inside the workspace, so
    // a second checkout found the first one's build fresh and its size was
    // reported (seen on 2026-12-13, 2,603,488 bytes for a tree whose own
    // build is 2,637,472). Each checkout therefore builds into
    // `size/<key>`, the key being the 64-bit FNV-1a hash of the root's path
    // (as `volume_name` in linux.rs keys the container's build volume).
    // The keys were computed outside this program: FNV-1a of "/a/tree" is
    // cebb33b9f0106e2a, of "/b/tree" 5ca57b1625c1d019.
    #[test]
    fn size_build_gives_each_checkout_its_own_directory() {
        let programs = Programs::from_environment();
        let target = Path::new("/shared/target");
        for (root, key, package, binary) in [
            ("/a/tree", "cebb33b9f0106e2a", "xtask", "xtask"),
            ("/b/tree", "5ca57b1625c1d019", "example-cli", "example"),
        ] {
            let (command, program) =
                size_build(&programs, Path::new(root), target, package, binary);
            let directory = format!("/shared/target/size/{key}");
            let arguments: Vec<&std::ffi::OsStr> = command.get_args().collect();
            assert_eq!(
                arguments,
                [
                    "build",
                    "--release",
                    "--locked",
                    "--offline",
                    "-p",
                    package,
                    "--config",
                    "profile.release.strip=true",
                    "--target-dir",
                    directory.as_str(),
                ]
            );
            assert_eq!(command.get_current_dir(), Some(Path::new(root)));
            assert_eq!(program, Path::new(&directory).join("release").join(binary));
        }
    }

    /// A temporary directory of this test process, empty.
    fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap_or_else(|e| panic!("{e}"));
        directory
    }

    fn write(root: &Path, path: &str, text: &str) {
        let file = root.join(path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).unwrap_or_else(|e| panic!("{e}"));
        }
        std::fs::write(&file, text).unwrap_or_else(|e| panic!("{e}"));
    }

    fn bench(package: &str, name: &str) -> Bench {
        Bench {
            package: package.to_string(),
            name: name.to_string(),
            path: format!("{package}/benches/{name}.rs"),
        }
    }

    fn with() -> Recorded<'static> {
        Recorded {
            target: Target::H,
            machine: "m",
            toolchain: "t",
            commit: "c",
            callgrind: None,
        }
    }

    // spec: none - phase plan E0, 5.1: `xtask bench` builds every benchmark
    // in one `cargo bench --no-run`, naming each package with `-p` and each
    // benchmark with `--bench`, and reads where cargo put them from its JSON
    // messages.
    #[test]
    fn the_build_names_each_package_and_each_benchmark() {
        let programs = Programs::from_environment();
        let command = build_command(
            Path::new("/r"),
            &programs,
            &[bench("a", "x"), bench("b", "y")],
        );
        let arguments: Vec<&std::ffi::OsStr> = command.get_args().collect();
        assert_eq!(
            arguments,
            [
                "bench",
                "--no-run",
                "--locked",
                "--offline",
                "--message-format=json",
                "-p",
                "a",
                "-p",
                "b",
                "--bench",
                "x",
                "--bench",
                "y",
            ]
        );
        assert_eq!(command.get_current_dir(), Some(Path::new("/r")));
    }

    // spec: none - phase plan E0, 2.1: the commit of a row and the ledger
    // of the last commit are asked of `git` on the repository of the root,
    // wherever `xtask` was started.
    #[test]
    fn git_runs_on_the_repository_of_the_root() {
        let command = git(Path::new("/r"), &["rev-parse", "HEAD"]);
        assert_eq!(command.get_program(), "git");
        let arguments: Vec<&std::ffi::OsStr> = command.get_args().collect();
        assert_eq!(arguments, ["-C", "/r", "rev-parse", "HEAD"]);
    }

    // spec: none - phase plan E0, 5.1 and 5.3: instructions are counted
    // under Callgrind on LA only; there `--record` counts them for a
    // benchmark without a row, and `--compare` does not.
    #[test]
    fn instructions_are_counted_on_la_only() {
        assert!(!counts_instructions(Target::H, None, true));
        assert!(counts_instructions(Target::La, None, true));
        assert!(!counts_instructions(Target::La, None, false));
    }

    // spec: none - U17-E1: `--record` prints no row for a benchmark over its
    // budget and reports `BN002` instead, on the line of its row, or on
    // line 1 of the ledger when it has none; within its budget it prints
    // the row.
    #[test]
    fn record_prints_a_row_only_within_the_budget() {
        let mut report = Report {
            name: "b".to_string(),
            input: "i".to_string(),
            profile: "release".to_string(),
            calls: 1,
            allocations: 5,
            frees: 5,
            bytes: 0,
            peak_live: 0,
            instructions: None,
            time_ns: None,
            runs: 1,
            budget: testkit::bench::Budget {
                allocations: Some(4),
                peak_live: None,
                instructions: None,
            },
        };
        let ledger = Ledger::default();
        let mut findings = Vec::new();
        assert_eq!(
            record_bench(&report, None, &with(), &ledger, &mut findings),
            None
        );
        let said: Vec<String> = findings.iter().map(Finding::to_string).collect();
        assert_eq!(
            said,
            [format!(
                "BN002 {LEDGER_FILE}:1: b: allocations is 5, the budget is 4"
            )]
        );
        let row = crate::bench::tests::row();
        let mut findings = Vec::new();
        assert_eq!(
            record_bench(&report, Some(&row), &with(), &ledger, &mut findings),
            None
        );
        let said: Vec<String> = findings.iter().map(Finding::to_string).collect();
        assert_eq!(
            said,
            [format!(
                "BN002 {LEDGER_FILE}:12: b: allocations is 5, the budget is 4"
            )]
        );
        report.budget.allocations = Some(5);
        let mut findings = Vec::new();
        assert!(record_bench(&report, None, &with(), &ledger, &mut findings).is_some());
        assert!(findings.is_empty(), "{findings:?}");
    }

    // spec: none - U17-E1: a size over the budget of its row is `BN002` on
    // that row's line, and no row is printed for it; without a row there is
    // no budget, and the row is printed.
    #[test]
    fn record_prints_a_size_only_within_the_budget_of_its_row() {
        let size = Size {
            what: "s".into(),
            profile: "-",
            value: 1,
        };
        let row = SizeRow {
            line: 7,
            what: "s".to_string(),
            target: Target::H,
            value: ledger::Cell::Absent,
            budget: Some(0),
            per: None,
            measured: false,
        };
        let mut findings = Vec::new();
        assert_eq!(record_size(&size, Some(&row), &with(), &mut findings), None);
        let said: Vec<String> = findings.iter().map(Finding::to_string).collect();
        assert_eq!(
            said,
            [format!("BN002 {LEDGER_FILE}:7: s is 1, the budget is 0")]
        );
        let mut findings = Vec::new();
        assert!(record_size(&size, None, &with(), &mut findings).is_some());
        assert!(findings.is_empty(), "{findings:?}");
    }

    // spec: none - phase plan E0, 5.1: the benchmarks are the `.rs` files in
    // `benches` of each member, in the order of their paths; a member
    // without `benches` has none, and one whose `benches` cannot be read
    // stops the run.
    #[test]
    fn benchmarks_are_the_files_of_each_member_in_order() {
        let root = scratch("bench-run-benches");
        write(
            &root,
            "Cargo.toml",
            "[workspace]\nmembers = [\"b\", \"a\", \"c\"]\n",
        );
        write(&root, "a/Cargo.toml", "[package]\nname = \"pa\"\n");
        write(&root, "b/Cargo.toml", "[package]\nname = \"pb\"\n");
        write(&root, "c/Cargo.toml", "[package]\nname = \"pc\"\n");
        write(&root, "b/benches/z.rs", "");
        write(&root, "a/benches/y.rs", "");
        write(&root, "a/benches/x.rs", "");
        write(&root, "a/benches/notes.txt", "");
        let found = benches(&root).map(|found| {
            found
                .iter()
                .map(|b| format!("{} {} {}", b.package, b.name, b.path))
                .collect::<Vec<_>>()
        });
        assert_eq!(
            found.ok(),
            Some(vec![
                "pa x a/benches/x.rs".to_string(),
                "pa y a/benches/y.rs".to_string(),
                "pb z b/benches/z.rs".to_string(),
            ])
        );
        write(&root, "c/benches", "a file");
        assert!(benches(&root).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    // spec: none - phase plan E0, 5.2: the phase plans are the files
    // `docs/phases/<phase>-plan.md`, in the order of their phases; a tree
    // without `docs/phases` has none, and one that cannot be read stops the
    // check.
    #[test]
    fn plans_are_read_in_the_order_of_their_phases() {
        let root = scratch("bench-run-plans");
        assert_eq!(plans(&root).ok().map(|p| p.len()), Some(0));
        write(&root, "docs/phases/E1-plan.md", "one");
        write(&root, "docs/phases/E0-plan.md", "zero");
        write(&root, "docs/phases/E0-review.md", "review");
        let found = plans(&root).map(|plans| {
            plans
                .into_iter()
                .map(|plan| (plan.phase, plan.text))
                .collect::<Vec<_>>()
        });
        assert_eq!(
            found.ok(),
            Some(vec![
                ("E0".to_string(), "zero".to_string()),
                ("E1".to_string(), "one".to_string()),
            ])
        );
        let _ = std::fs::remove_dir_all(root.join("docs"));
        write(&root, "docs/phases", "a file");
        assert!(plans(&root).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    // spec: none - phase plan E0, 5.1: on macOS a row names the machine by
    // its model (`sysctl -n hw.model`, one word such as `MacBookPro18,2`),
    // and the power state is read from `pmset -g batt`.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_machine_is_named_by_its_model() {
        let model = machine();
        assert!(model.starts_with("Mac"), "{model:?}");
        assert!(!model.contains(char::is_whitespace), "{model:?}");
        assert!(Machine.on_battery().is_ok());
    }
}
