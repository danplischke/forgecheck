//! `cargo xtask mutants`: the run. Everything that starts a program or
//! touches a file of the run is here; what is decided is decided in the
//! sibling modules, which have unit tests. This file is process glue: it
//! is on the committed list of what is not mutated
//! ([`super::exclude::EXCLUDE_FILE`]) and is covered by the tests of the
//! program in `tests/mutants.rs` (phase plan E0, 6.10 "Excluded").
//!
//! No tracked file is changed: the mutants live in a rewritten copy of the
//! tree below `target/mutants/` (plan 6.10, "Two trees"), built once with
//! every mutant behind its switch, and the tests run in the plain copy
//! through the pool of `testrt-limit` workers (6.10, "Mutant runs").

use super::build::Executable;
use super::coverage::{self, Cover};
use super::exclude::{EXCLUDE_FILE, Exclusions};
use super::files;
use super::judge::{self, FileFacts, Outcome, Verdict};
use super::metadata::{self, Package};
use super::outcome::Baseline;
use super::runner::{self, Program, Setup, Watch};
use super::schedule::{self, Fate};
use super::scope::{self, Member};
use super::tree::{self, BUILD, Run};
use super::{base, costs, diff, environment as env, report, select, suite, watch};
use crate::cli::MutantsMode;
use crate::error::{Finding, XtaskError};
use crate::repo::{git, git_text};
use crate::{manifest, nightly};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

/// Where the run keeps its own files, below the tree.
pub(super) const WORK: &str = "target/mutants";

/// Where the limiter is built, below the checkout of `xtask` itself: its
/// own target directory, so that its lock is not that of a `cargo test`
/// running `xtask`, and outside the run's directory, so that a sweep
/// never takes it for an orphan of a test (plan 6.10, as built in A19a
/// sub-step 7b).
const LIMITER_TARGET: &str = "target/limiter";

/// The `git ls-files` arguments that list every file of the tree, tracked
/// or not, but for what it ignores.
pub(super) const TRACKED_AND_UNTRACKED: [&str; 5] = [
    "ls-files",
    "-z",
    "--cached",
    "--others",
    "--exclude-standard",
];

/// What `tool` says in the report.
const TOOL: &str = "xtask schemata";

/// The most workers of the pool (plan 6.10, "Concurrency and memory").
const MOST_JOBS: usize = 5;

/// The workers of the pool on a machine with `cores`: half of them, at
/// most [`MOST_JOBS`]. Eight workers on the M1 Max made every run slower
/// and the whole no faster (plan 6.10, "Budget").
fn jobs(cores: usize) -> usize {
    (cores / 2).clamp(1, MOST_JOBS)
}

fn environment(text: String) -> XtaskError {
    XtaskError::Environment(text)
}

fn read(root: &Path, path: &str) -> Result<String, XtaskError> {
    std::fs::read_to_string(root.join(path)).map_err(|e| environment(format!("{path}: {e}")))
}

/// The content of a file that may be absent.
fn read_optional(root: &Path, path: &str) -> Result<Option<Vec<u8>>, XtaskError> {
    match std::fs::read(root.join(path)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(environment(format!("{path}: {error}"))),
    }
}

fn write(root: &Path, path: &str, text: &str) -> Result<(), XtaskError> {
    let full = root.join(path);
    let made = match full.parent() {
        Some(parent) => std::fs::create_dir_all(parent),
        None => Ok(()),
    };
    made.and_then(|()| std::fs::write(&full, text))
        .map_err(|e| environment(format!("{path}: {e}")))
}

/// `mutants --changed`, `--full`, `--record` and `--costs` on the tree `root`, with
/// `--unit` as `unit` says. `cargo` is the toolchain's cargo and
/// `search_path` the `PATH` that has its directory first.
///
/// # Errors
///
/// The findings of the run (`MU001` to `MU010`), or what the run needs
/// and lacks: git, the memory guard, a build of the tree.
pub fn run(
    root: &Path,
    mode: &MutantsMode,
    unit: bool,
    cargo: &Path,
    search_path: Option<OsString>,
) -> Result<(), XtaskError> {
    let started = Instant::now();
    let head = git_text(root, &["rev-parse", "HEAD"])?.trim().to_string();
    let clean_tree = git_text(root, &["status", "--porcelain"])?.is_empty();
    if *mode == MutantsMode::Record {
        let last = read_optional(root, report::REPORT_FILE)?;
        let text = report::record(last.as_deref(), &head, clean_tree)
            .map_err(|why| environment(format!("mutants --record: {why}")))?;
        return write(root, base::CLEAN_FILE, &text);
    }
    if *mode == MutantsMode::Costs {
        return record_costs(root);
    }
    let members = members(root)?;
    let exclusions = match read_optional(root, EXCLUDE_FILE)? {
        Some(bytes) => Exclusions::parse(&String::from_utf8_lossy(&bytes))
            .map_err(|e| environment(format!("{EXCLUDE_FILE}: {e}")))?,
        None => Exclusions::default(),
    };
    let (package, file, changed, base) = match mode {
        MutantsMode::Full { package, file } => {
            if let Some(name) = package
                && !members.iter().any(|member| &member.package == name)
            {
                return Err(environment(format!(
                    "mutants: the workspace has no crate `{name}`"
                )));
            }
            let package = match file {
                Some(path) => Some(file_owner(root, &members, path, package.as_deref())?),
                None => package.clone(),
            };
            (package, file.as_deref(), None, String::new())
        }
        _ => {
            let base = base_revision(root)?;
            let changed = changed_lines(root, &base)?;
            (None, None, Some(changed), base)
        }
    };
    // The files that a target compiles on H outside test code, found as
    // the rewriting finds them (plan 6.10, "Where nothing is mutated").
    let roots = metadata::roots(&tree::packages(root, cargo)?);
    let reached = files::reach(&roots, &|path: &str| {
        std::fs::read_to_string(root.join(path)).ok()
    })
    .map_err(|why| environment(format!("mutants: {why}")))?;
    let files = files(
        root,
        &members,
        &scope::compiled(&reached),
        package.as_deref(),
        file,
        changed.as_ref(),
        &exclusions,
    )?;
    let jobs = std::thread::available_parallelism().map_or(1, |cores| jobs(cores.get()));
    let mut report = report::Report {
        mode: if changed.is_some() { "changed" } else { "full" },
        package: package.as_deref().unwrap_or(""),
        unit,
        head: &head,
        base: &base,
        clean_tree,
        tool: TOOL,
        jobs,
        seconds: 0,
    };
    if changed.is_some() && files.is_empty() {
        println!("mutants: no changed logic files");
        return finish(root, &report, &Verdict::default());
    }
    let tools = super::tools_dir(root, std::env::var_os(super::TOOLS_VARIABLE));
    let pidfile = tools.join("memguard.pid");
    let guard = || runner::guard_running(&pidfile).map_err(environment);
    guard()?;
    let run = Run::start(root)?;
    let result = mutate(
        &run,
        &Asked {
            root,
            cargo,
            search_path,
            unit,
            whole: package.is_none() && changed.is_none(),
            jobs,
            tools: &tools,
            guard: &guard,
        },
        &files,
    );
    // The copies get their own names again, whatever happened.
    run.settle()?;
    let (tested, mut findings) = match result {
        Ok(found) => found,
        // Findings that stopped the run fail it like any others: the report
        // says so, so that `--record` cannot take an older passing one.
        Err(XtaskError::Findings(stops)) => {
            report.seconds = started.elapsed().as_secs();
            let verdict = Verdict {
                findings: stops,
                ..Verdict::default()
            };
            return finish(root, &report, &verdict);
        }
        Err(error) => return Err(error),
    };
    let facts: BTreeMap<String, FileFacts> = files
        .into_iter()
        .map(|file| (file.path, file.facts))
        .collect();
    // `MU004` judges the unviable share of a whole crate, which one file
    // does not show.
    let mut verdict = judge::judge(&tested, &facts, changed.is_none() && file.is_none());
    verdict.findings.append(&mut findings);
    for line in verdict.lines() {
        println!("{line}");
    }
    report.seconds = started.elapsed().as_secs();
    finish(root, &report, &verdict)
}

/// What the part of a run that builds and tests needs.
struct Asked<'a> {
    root: &'a Path,
    cargo: &'a Path,
    search_path: Option<OsString>,
    unit: bool,
    /// Whether every package is in scope, so that every test is asked.
    whole: bool,
    jobs: usize,
    /// The directory of the memory guard's pidfile and log.
    tools: &'a Path,
    guard: &'a dyn Fn() -> Result<(), XtaskError>,
}

/// Builds the rewritten copy, runs the coverage pass and the mutant runs,
/// and gives what became of each mutant in scope, with the findings that
/// stop the run or come from the runs themselves (`MU003`, `MU007`,
/// `MU008`).
fn mutate(
    run: &Run,
    asked: &Asked<'_>,
    files: &[File],
) -> Result<(Vec<judge::Tested>, Vec<Finding>), XtaskError> {
    let (root, cargo) = (asked.root, asked.cargo);
    // The whole workspace is rewritten and built, whatever the scope: one
    // build serves every run and the cache of unviable mutants (plan 6.10,
    // as built in A19a sub-step 7b); only the mutants in scope are run.
    let viable = run.viable(cargo)?;
    let packages = &viable.packages;
    eprintln!(
        "mutants: built; unviable {} (searched {}, site {})",
        viable.removals.len(),
        viable.searched,
        viable.site
    );
    let limiter = runner::build_limiter(
        cargo,
        root,
        &root.join(LIMITER_TARGET),
        // Beside the run's directory, not in it: the sweep would take the
        // limiter for an orphan.
        &root.join("target"),
    )
    .map_err(|why| environment(format!("mutants: {why}")))?;
    let limiter = text(&limiter)?;
    let work = root.join(WORK);
    // `viable` leaves each copy under its own name: the rewritten one goes
    // to `tree` and back, so that the plain one takes its place.
    run.build_tree()?;
    let tree = run.test_tree()?;
    let build = run.dir(BUILD);
    let mut inherited: Vec<(String, String)> = std::env::vars()
        .filter(|(name, _)| name != "PATH" && name != "CARGO")
        .collect();
    let path = asked
        .search_path
        .clone()
        .or_else(|| std::env::var_os("PATH"));
    if let Some(path) = path {
        inherited.push(("PATH".to_string(), path.to_string_lossy().into_owned()));
    }
    inherited.push(("CARGO".to_string(), text(cargo)?));
    let setup = Setup {
        limiter,
        args: vec![
            "serve".to_string(),
            "--tmp".to_string(),
            text(&work.join("tmp"))?,
            "--write".to_string(),
            text(&build.join("tmp"))?,
            "--git-ceiling".to_string(),
            text(&work)?,
        ],
        inherited,
        jobs: asked.jobs,
        out: work.join("out"),
        traces: work.join("tmp/cover"),
    };
    let askers = (!asked.whole).then(|| {
        let names: BTreeSet<&str> = files.iter().map(|file| file.package.as_str()).collect();
        let dirs: BTreeSet<String> = packages
            .iter()
            .filter(|package| names.contains(package.name.as_str()))
            .map(|package| package.dir.clone())
            .collect();
        scope::askers(packages, &dirs)
    });
    let chosen = select::programs(&viable.outcome.tests, packages, askers.as_ref(), asked.unit)
        .map_err(|why| environment(format!("mutants: {why}")))?;
    let programs = programs(
        &chosen,
        packages,
        &viable.outcome.binaries,
        &tree,
        &build,
        &setup,
        cargo,
    )?;
    let named: Vec<(&str, &Executable)> = chosen
        .iter()
        .map(|(index, program)| {
            let name = packages
                .get(*index)
                .map_or("", |package| package.name.as_str());
            (name, *program)
        })
        .collect();
    let prefixes = suite::prefixes(&named).map_err(|why| environment(format!("mutants: {why}")))?;
    let mut listed = Vec::new();
    for program in &programs {
        listed.push(runner::list(program).map_err(|why| environment(format!("mutants: {why}")))?);
    }
    let specials = match read_optional(root, suite::TESTS_FILE)? {
        Some(bytes) => suite::special(&String::from_utf8_lossy(&bytes))
            .map_err(|why| environment(format!("{}: {why}", suite::TESTS_FILE)))?,
        None => Vec::new(),
    };
    let tests = select::tests(&prefixes, &listed, &specials)
        .map_err(|why| environment(format!("mutants: {why}")))?;
    let name = |test: usize| {
        tests.get(test).map_or_else(String::new, |planned| {
            let prefix = prefixes.get(planned.program).map_or("", String::as_str);
            format!("{prefix}::{}", planned.path)
        })
    };
    eprintln!(
        "mutants: coverage pass: {} tests of {} programs, {} workers",
        tests.len(),
        programs.len(),
        asked.jobs
    );
    (asked.guard)()?;
    let covered = runner::cover(&setup, &programs, &tests, &coverage::LIMITS, true)
        .map_err(|why| environment(format!("mutants: {why}")))?;
    // Without a mutant, a process that outlives its test is the test's
    // leak (`MU008`); in the mutant runs it may be the mutant's, which
    // breaks the cleanup a test checks, and is only counted.
    let mut swept: Vec<Finding> = runner::sweep(&setup.limiter, &work)
        .map_err(|why| environment(format!("mutants: {why}")))?
        .iter()
        .map(|process| Finding {
            code: "MU008",
            location: process.executable.clone(),
            text: format!(
                "the process {} ({}, in {}) outlived its test without a mutant and was killed",
                process.pid, process.executable, process.dir
            ),
        })
        .collect();
    let mut stops = Vec::new();
    let mut baselines = Vec::new();
    for (test, found) in covered.iter().enumerate() {
        match &found.cover {
            Cover::Ran(baseline) => baselines.push(*baseline),
            Cover::Failed(why) => {
                stops.push(Finding {
                    code: "MU003",
                    location: suite::TESTS_FILE.to_string(),
                    text: format!(
                        "the test `{}` fails without a mutant ({why}); its output is in {}",
                        name(test),
                        found.output.display()
                    ),
                });
            }
            Cover::Costly(why) => {
                stops.push(Finding {
                    code: "MU007",
                    location: suite::TESTS_FILE.to_string(),
                    text: format!(
                        "the test `{}` {why}: list it with its reason or make it cheaper",
                        name(test)
                    ),
                });
            }
        }
    }
    let scope: BTreeMap<String, (String, Option<BTreeSet<usize>>)> = files
        .iter()
        .map(|file| {
            (
                file.path.clone(),
                (file.package.clone(), file.facts.changed.clone()),
            )
        })
        .collect();
    let reached: Vec<BTreeSet<coverage::Id>> =
        covered.iter().map(|found| found.reached.clone()).collect();
    let (mut tested, targets) = select::mutants(&viable.all, &scope, &viable.removals, &reached);
    // A suite that fails or costs too much without a mutant says nothing
    // of the mutants: the run stops before them (plan 6.10, as built in
    // A19a sub-step 7b).
    if !stops.is_empty() {
        stops.append(&mut swept);
        return Err(XtaskError::Findings(stops));
    }
    let reaching: Vec<runner::Target> = targets.iter().map(|(_, target)| target.clone()).collect();
    let names: Vec<String> = (0..tests.len()).map(name).collect();
    // What a test costs is measured in a second pass, without the traces,
    // whose writes cost more than most tests (decision U77-E1); one that
    // does not pass it keeps its time in the first. After the tests, each
    // program runs `STARTS` times with no test, so that the cap counts the
    // tests' own CPU time (plan 6.10, "Cost").
    let mut runs = tests.clone();
    runs.extend(select::starts(programs.len()));
    let timed: Vec<Option<u64>> = runner::cover(&setup, &programs, &runs, &coverage::LIMITS, false)
        .map_err(|why| environment(format!("mutants: {why}")))?
        .iter()
        .map(|found| match &found.cover {
            Cover::Ran(baseline) => Some(baseline.cpu_us),
            Cover::Failed(_) | Cover::Costly(_) => None,
        })
        .collect();
    let started: Vec<(usize, u64)> = runs
        .iter()
        .zip(&timed)
        .skip(tests.len())
        .filter_map(|(run, cpu_us)| Some((run.program, (*cpu_us)?)))
        .collect();
    eprintln!("{}", select::start_line(&started));
    let whole: Vec<u64> = baselines
        .iter()
        .zip(&timed)
        .map(|(baseline, cpu_us)| cpu_us.unwrap_or(baseline.cpu_us))
        .collect();
    let measured = select::own_cpu(&tests, &whole, &started);
    // The table and the recorded costs hold the tests' own CPU time; the
    // limits of a batch keep the whole, start included.
    let own: Vec<Baseline> = baselines
        .iter()
        .zip(&measured)
        .map(|(baseline, &cpu_us)| Baseline {
            cpu_us,
            ..*baseline
        })
        .collect();
    let table = work.join("coverage.tsv");
    std::fs::write(&table, select::table(&names, &own, &reaching))
        .map_err(|error| environment(format!("{}: {error}", table.display())))?;
    // Each mutant runs only its cheapest covering tests (plan 6.10, "Cost"),
    // by their recorded costs, so that the choice is the tree's and not the
    // run's (step A20); a test without one is chosen by its measured cost
    // and named (`MU010`). A tree without the list (a fixture workspace)
    // chooses by the measured costs and names none, as a tree without
    // `mutants-exclude.tsv` excludes nothing.
    let (cpu, missing) = match recorded_costs(root)? {
        Some(recorded) => costs::chosen(&names, &measured, &recorded),
        None => (measured.clone(), Vec::new()),
    };
    swept.extend(
        costs::reaching(&names, &missing, &reaching)
            .into_iter()
            .map(|test| Finding {
                code: "MU010",
                location: costs::COSTS_FILE.to_string(),
                text: format!(
                    "the test `{test}` reaches a mutant and has no recorded cost: run `cargo xtask mutants --costs` after this run"
                ),
            }),
    );
    // The unit tests of a mutant's own file come first (decision U19-E1).
    let owners: BTreeMap<u64, (&str, &str)> = files
        .iter()
        .map(|file| {
            (
                super::switch::key(&file.path),
                (file.path.as_str(), file.package.as_str()),
            )
        })
        .collect();
    let only = select::capped_by(&reaching, &cpu, select::MUTANT_CPU_US, &|target, test| {
        owners.get(&target.id.0).is_some_and(|(path, package)| {
            names
                .get(test)
                .is_some_and(|name| select::own_test(path, package, name))
        })
    });
    let (least, most) = select::bounds(&only, &cpu);
    let workers = u64::try_from(asked.jobs.max(1)).unwrap_or(1);
    eprintln!(
        "mutants: {} mutants in scope, {} to run; their tests take {} to {} s of CPU, \
         at least {} s with {} workers (each test's cost in {})",
        tested.len(),
        targets.len(),
        least / 1_000_000,
        most / 1_000_000,
        least / 1_000_000 / workers,
        asked.jobs,
        table.display()
    );
    let log = asked.tools.join("memguard.log");
    let log_start = std::fs::metadata(&log).map_or(0, |found| found.len());
    let watch = Watch {
        log: Some(log),
        log_start,
        run: work.clone(),
        scratch: build.join("tmp"),
        guard: Some(asked.tools.join("memguard.pid")),
        every: watch::SWEEP_EVERY,
    };
    (asked.guard)()?;
    let mutated = runner::mutate(&setup, &programs, &tests, &baselines, &only, &watch)
        .map_err(|why| environment(format!("mutants: {why}")))?;
    for ((index, _), fate) in targets.iter().zip(&mutated.fates) {
        if let Some(entry) = tested.get_mut(*index) {
            entry.outcome = match fate {
                Fate::Unreached => Outcome::Unreached,
                Fate::Survived => Outcome::Survived,
                Fate::Killed => Outcome::Killed,
                Fate::TimedOut => Outcome::TimedOut,
                Fate::Undecided => Outcome::Undecided,
            };
        }
    }
    for target in &mutated.rerun {
        if let Some(entry) = targets
            .get(*target)
            .and_then(|(index, _)| tested.get_mut(*index))
        {
            entry.rerun = true;
        }
    }

    eprintln!(
        "mutants: {} test runs, {} sweeps, {} processes left by mutant runs killed",
        mutated.runs,
        mutated.sweeps,
        mutated.swept.len()
    );
    let [passed, killed, timed_out, machine] = mutated.spent;
    let seconds = |spent: runner::Spent| spent.wall_us / 1_000_000;
    eprintln!(
        "mutants: worker time: passed {} runs, {} s; killed {}, {} s; timed out {}, {} s; ended by the machine {}, {} s",
        passed.runs,
        seconds(passed),
        killed.runs,
        seconds(killed),
        timed_out.runs,
        seconds(timed_out),
        machine.runs,
        seconds(machine)
    );
    Ok((tested, swept))
}

/// The test programs `chosen` as the pool starts them: in their package's
/// directory of the plain copy `tree`, with the environment `cargo test`
/// would give them there.
fn programs(
    chosen: &[(usize, &Executable)],
    packages: &[Package],
    binaries: &[Executable],
    tree: &Path,
    build: &Path,
    setup: &Setup,
    cargo: &Path,
) -> Result<Vec<Program>, XtaskError> {
    let rustc = tree::rustc(cargo);
    let printed = |arguments: &[&str]| -> Result<String, XtaskError> {
        let output = Command::new(&rustc)
            .args(arguments)
            .output()
            .map_err(|error| environment(format!("{}: {error}", rustc.display())))?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let toolchain = env::toolchain(&printed(&["-vV"])?, &printed(&["--print", "sysroot"])?)
        .map_err(|why| environment(format!("mutants: {why}")))?;
    let tree_text = text(tree)?;
    let artifacts = text(&build.join("debug"))?;
    let mut programs = Vec::new();
    for (index, program) in chosen {
        let Some(package) = packages.get(*index) else {
            continue;
        };
        let own: Vec<(String, String)> = binaries
            .iter()
            .filter(|binary| binary.package == package.dir)
            .map(|binary| (binary.target.clone(), binary.path.clone()))
            .collect();
        let dir = if package.dir.is_empty() {
            tree.to_path_buf()
        } else {
            tree.join(&package.dir)
        };
        programs.push(Program {
            path: program.path.clone(),
            dir: text(&dir)?,
            env: env::environment(
                &setup.inherited,
                env::Program {
                    package,
                    integration: program.kind == "test",
                    binaries: &own,
                },
                &tree_text,
                &artifacts,
                &toolchain,
            ),
            schedule: schedule::Program {
                package: *index,
                shared: program.kind == "test",
            },
        });
    }
    Ok(programs)
}

/// A path as text, which every path of the run must be.
fn text(path: &Path) -> Result<String, XtaskError> {
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| environment(format!("{}: not UTF-8", path.display())))
}

/// `mutants --costs`: brings the recorded costs up to the coverage table of
/// the last run (plan 6.10, "Cost", step A20).
fn record_costs(root: &Path) -> Result<(), XtaskError> {
    let table_path = format!("{WORK}/coverage.tsv");
    let Some(table) = read_optional(root, &table_path)? else {
        return Err(environment(format!(
            "mutants --costs: no {table_path}; run `cargo xtask mutants --full` first"
        )));
    };
    let measured = costs::measured(&String::from_utf8_lossy(&table))
        .map_err(|why| environment(format!("{table_path}: {why}")))?;
    let recorded = recorded_costs(root)?.unwrap_or_default();
    let merged = costs::merge(&recorded, &measured);
    println!(
        "mutants: costs: {} tests, {} added, {} changed, {} dropped",
        merged.costs.len(),
        merged.added,
        merged.changed,
        merged.dropped
    );
    write(root, costs::COSTS_FILE, &costs::write(&merged.costs))
}

/// The recorded test costs of the tree, if it has the list.
fn recorded_costs(root: &Path) -> Result<Option<BTreeMap<String, u64>>, XtaskError> {
    read_optional(root, costs::COSTS_FILE)?
        .map(|bytes| {
            costs::read(&String::from_utf8_lossy(&bytes))
                .map_err(|why| environment(format!("{}: {why}", costs::COSTS_FILE)))
        })
        .transpose()
}

/// Writes the report and turns the findings into the result.
fn finish(root: &Path, report: &report::Report<'_>, verdict: &Verdict) -> Result<(), XtaskError> {
    let text = report.to_json(verdict);
    write(root, report::REPORT_FILE, &text)?;
    if verdict.findings.is_empty() {
        Ok(())
    } else {
        Err(XtaskError::Findings(verdict.findings.clone()))
    }
}

/// The members of the workspace with the names of their packages.
fn members(root: &Path) -> Result<Vec<Member>, XtaskError> {
    let parse = |path: &str| {
        manifest::parse(&read(root, path)?)
            .map_err(|e| environment(format!("{path}:{}: {}", e.line, e.text)))
    };
    let workspace = parse("Cargo.toml")?
        .workspace
        .ok_or_else(|| environment("Cargo.toml: no [workspace]".to_string()))?;
    let mut members = Vec::new();
    for dir in workspace.members {
        let path = format!("{dir}/Cargo.toml");
        let package = parse(&path)?
            .name
            .ok_or_else(|| environment(format!("{path}: no package name")))?;
        members.push(Member { dir, package });
    }
    Ok(members)
}

/// The revision `--changed` compares with, or `MU005`.
fn base_revision(root: &Path) -> Result<String, XtaskError> {
    let clean = read_optional(root, base::CLEAN_FILE)?;
    let report = read_optional(root, nightly::REPORT)?;
    let mut ancestor = |revision: &str| {
        git(root, &["merge-base", "--is-ancestor", revision, "HEAD"])
            .is_ok_and(|output| output.status.success())
    };
    base::base(clean.as_deref(), report.as_deref(), &mut ancestor)
        .map_err(|finding| XtaskError::Findings(vec![finding]))
}

/// The lines of the working tree that differ from the revision `base`,
/// per file; a file git does not track yet differs as a whole.
fn changed_lines(root: &Path, base: &str) -> Result<diff::Changed, XtaskError> {
    let text = git_text(
        root,
        &[
            "-c",
            "core.quotePath=false",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            "--unified=0",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            base,
            // Sources only: a fuzz input need not be UTF-8.
            "--",
            "*.rs",
        ],
    )?;
    let mut changed =
        diff::changed_lines(&text).map_err(|e| environment(format!("git diff {base}: {e}")))?;
    for path in listed(root, &["ls-files", "-z", "--others", "--exclude-standard"])? {
        if path.ends_with(".rs")
            && let Ok(text) = std::fs::read_to_string(root.join(&path))
        {
            changed.insert(path, diff::whole(&text));
        }
    }
    Ok(changed)
}

/// The paths a git command prints with `-z`.
fn listed(root: &Path, arguments: &[&str]) -> Result<Vec<String>, XtaskError> {
    Ok(git_text(root, arguments)?
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect())
}

/// One logic file in the scope of the run.
struct File {
    path: String,
    package: String,
    facts: FileFacts,
}

/// The package that owns `path`, given with `--file`: the path must be a
/// logic file of a member, exist, and belong to `package` if one is named.
fn file_owner(
    root: &Path,
    members: &[Member],
    path: &str,
    package: Option<&str>,
) -> Result<String, XtaskError> {
    let Some(owner) = scope::owner(members, path) else {
        return Err(environment(format!(
            "mutants: `{path}` is no logic file of a crate of the workspace"
        )));
    };
    if !root.join(path).is_file() {
        return Err(environment(format!("mutants: `{path}` does not exist")));
    }
    match package {
        Some(name) if name != owner.package => Err(environment(format!(
            "mutants: `{path}` belongs to the crate `{}`, not `{name}`",
            owner.package
        ))),
        _ => Ok(owner.package.clone()),
    }
}

/// The logic files of the run, among those in `compiled`: in
/// `--changed` those with lines in `changed`, otherwise all of the
/// workspace or of the crate `package`, or the one file `only`.
fn files(
    root: &Path,
    members: &[Member],
    compiled: &BTreeSet<String>,
    package: Option<&str>,
    only: Option<&str>,
    changed: Option<&diff::Changed>,
    exclusions: &Exclusions,
) -> Result<Vec<File>, XtaskError> {
    let paths: Vec<String> = match changed {
        Some(changed) => changed.keys().cloned().collect(),
        None => listed(root, &TRACKED_AND_UNTRACKED)?,
    };
    let mut files = Vec::new();
    for path in paths {
        let Some(member) = scope::owner(members, &path) else {
            continue;
        };
        if !compiled.contains(&path)
            || package.is_some_and(|package| package != member.package)
            || only.is_some_and(|only| only != path)
        {
            continue;
        }
        let lines = changed.and_then(|changed| changed.get(&path));
        if changed.is_some() && lines.is_none_or(BTreeSet::is_empty) {
            continue;
        }
        // A file that the working tree no longer has is not mutated.
        let Some(bytes) = read_optional(root, &path)? else {
            continue;
        };
        let text = String::from_utf8(bytes)
            .map_err(|_| environment(format!("{path}: the file is not UTF-8")))?;
        let facts = scope::scoped(&path, &text, lines, exclusions).map_err(environment)?;
        files.push(File {
            path,
            package: member.package.clone(),
            facts,
        });
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: none - phase plan E0, 6.10, "Concurrency and memory": a pool of
    // workers, "default and at most half the cores (5 on the M1 Max)".
    #[test]
    fn the_pool_has_half_the_cores_and_at_most_five_workers() {
        assert_eq!(jobs(10), 5);
        assert_eq!(jobs(12), 5);
        assert_eq!(jobs(9), 4);
        assert_eq!(jobs(3), 1);
        assert_eq!(jobs(1), 1);
    }
}
