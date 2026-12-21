//! The runs of `cargo xtask mutants`: the test programs asked for their
//! tests, and the tests run through one `testrt-limit serve` per worker,
//! in the order [`super::schedule::Pool`] gives. Phase plan E0, 6.10,
//! "Coverage pass", "Mutant runs" and "Concurrency and memory". This file
//! is process glue: it is on the committed list of what is not mutated
//! ([`super::exclude::EXCLUDE_FILE`]) and is covered by
//! `tests/mutants_runner.rs`; what it decides is decided in
//! [`super::coverage`], [`super::outcome`] and [`super::schedule`].

use super::coverage::{self, Cover, Id};
use super::environment::{RUN, TRACE};
use super::limiter::{Limiter, Request};
use super::outcome::{self, Answer, Baseline, Context, End, Kill, Limits, Report, SIGKILL};
use super::schedule::{self, Fate, Job, Pool};
use super::select;
use super::suite;
use super::watch::{self, Later, Swept};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// A test program as the runner starts it.
#[derive(Debug, Clone)]
pub struct Program {
    /// Its executable, an absolute path.
    pub path: String,
    /// Its working directory: its package's directory in the tree.
    pub dir: String,
    /// Its environment (`environment::environment`).
    pub env: Vec<(String, String)>,
    /// What the pool needs to know of it.
    pub schedule: schedule::Program,
}

/// A test to run.
#[derive(Debug, Clone)]
pub struct Planned {
    /// Its program, an index into the programs.
    pub program: usize,
    /// Its path in the program, as `--list` gave it.
    pub path: String,
    /// Its `serial:<group>`, numbered from 0.
    pub serial: Option<usize>,
}

/// What the workers need.
#[derive(Debug, Clone)]
pub struct Setup {
    /// The limiter's program.
    pub limiter: String,
    /// Its arguments: `serve` and its options.
    pub args: Vec<String>,
    /// The run's own environment, which the limiter is started with.
    pub inherited: Vec<(String, String)>,
    /// How many workers, each with its limiter.
    pub jobs: usize,
    /// The directory the tests' output files go to.
    pub out: PathBuf,
    /// The directory the coverage traces go to, writable by the tests.
    pub traces: PathBuf,
}

/// What the coverage pass learnt of one test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Covered {
    /// How it ran.
    pub cover: Cover,
    /// The mutants whose switch it reached.
    pub reached: BTreeSet<Id>,
    /// The file its standard output went to.
    pub output: PathBuf,
}

/// Builds the limiter from the checkout `root` into `target`, never from
/// the rewritten tree (plan 6.10), and gives the copy of it in `keep`
/// that the run starts. Cargo replaces the binaries of its target
/// directory on every build, even an unchanged one, so a run that
/// started them there would fail while another run builds; the build
/// and the copy hold an exclusive lock on `target/xtask.lock`.
///
/// # Errors
///
/// Cargo cannot be started or the build fails; the lock or the copy
/// fails.
pub fn build_limiter(
    cargo: &Path,
    root: &Path,
    target: &Path,
    keep: &Path,
) -> Result<PathBuf, String> {
    for dir in [target, keep] {
        std::fs::create_dir_all(dir)
            .map_err(|error| format!("cannot make {}: {error}", dir.display()))?;
    }
    let lock_path = target.join("xtask.lock");
    let lock = std::fs::File::create(&lock_path)
        .map_err(|error| format!("cannot open {}: {error}", lock_path.display()))?;
    lock.lock()
        .map_err(|error| format!("cannot lock {}: {error}", lock_path.display()))?;
    let output = Command::new(cargo)
        .args([
            "build",
            "--release",
            "--locked",
            "--offline",
            "-p",
            "testrt",
            "--bin",
            "testrt-limit",
            "--target-dir",
        ])
        .arg(target)
        .current_dir(root)
        .output()
        .map_err(|error| format!("cannot start {}: {error}", cargo.display()))?;
    if !output.status.success() {
        return Err(format!(
            "the build of testrt-limit failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let built = target.join("release/testrt-limit");
    // Copied beside and renamed into place: macOS may kill a program
    // whose file was overwritten after it had run.
    let copy = keep.join("testrt-limit");
    let fresh = keep.join("testrt-limit.new");
    std::fs::copy(&built, &fresh)
        .and_then(|_| std::fs::rename(&fresh, &copy))
        .map_err(|error| {
            format!(
                "cannot copy {} to {}: {error}",
                built.display(),
                copy.display()
            )
        })?;
    Ok(copy)
}

/// The tests `program` lists.
///
/// # Errors
///
/// The program cannot be started, fails, or prints a line that is no
/// test.
pub fn list(program: &Program) -> Result<Vec<String>, String> {
    let output = Command::new(&program.path)
        .args(["--list", "--format", "terse"])
        .env_clear()
        .envs(program.env.iter().cloned())
        .current_dir(&program.dir)
        .output()
        .map_err(|error| format!("cannot start {}: {error}", program.path))?;
    if !output.status.success() {
        return Err(format!(
            "{} --list failed ({}):\n{}",
            program.path,
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    suite::listed(&String::from_utf8_lossy(&output.stdout))
        .map_err(|error| format!("{} --list: {error}", program.path))
}

/// Runs each test once without a mutant, under `limits`, and if `traced`
/// with a trace of its own; the result of each test, in their order.
/// Without a trace no mutant is reached, and the times are the tests' own:
/// a trace costs a write for each mutant it names, often far more than the
/// test. The pool orders the
/// runs: each test is a mutant of its own that only it covers, so a test
/// never runs beside another of its `serial` group, nor beside another
/// shared program of its package; a program block's unmutated check is
/// passed at once, since nothing in this pass is mutated.
///
/// # Errors
///
/// A limiter cannot be started, cannot start a test or answers wrongly; a
/// directory cannot be made; a trace cannot be read.
pub fn cover(
    setup: &Setup,
    programs: &[Program],
    tests: &[Planned],
    limits: &Limits,
    traced: bool,
) -> Result<Vec<Covered>, String> {
    // The traces are appended to, and a test's number changes from run to
    // run: those of an earlier run would add to this one's coverage.
    match std::fs::remove_dir_all(&setup.traces) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!("cannot remove {}: {error}", setup.traces.display()));
        }
    }
    for dir in [&setup.out, &setup.traces] {
        std::fs::create_dir_all(dir)
            .map_err(|error| format!("cannot make {}: {error}", dir.display()))?;
    }
    let mut pool = Pool::new(
        programs.iter().map(|program| program.schedule).collect(),
        tests
            .iter()
            .map(|test| schedule::Test {
                program: test.program,
                cost_us: 0,
                serial: test.serial,
                members: Vec::new(),
            })
            .collect(),
        (0..tests.len()).map(|test| vec![test]).collect(),
    );
    let mut pass = Coverage {
        setup,
        programs,
        tests,
        limits,
        traced,
        covered: vec![None; tests.len()],
    };
    execute(setup, &mut pool, &mut pass)?;
    pass.covered
        .into_iter()
        .enumerate()
        .map(|(test, found)| found.ok_or_else(|| format!("the test {test} was never run")))
        .collect()
}

/// The coverage pass as the dispatcher sees it.
struct Coverage<'a> {
    setup: &'a Setup,
    programs: &'a [Program],
    tests: &'a [Planned],
    limits: &'a Limits,
    traced: bool,
    covered: Vec<Option<Covered>>,
}

impl Coverage<'_> {
    fn trace(&self, test: usize) -> PathBuf {
        self.setup.traces.join(format!("c{test}"))
    }

    fn output(&self, test: usize) -> PathBuf {
        output(self.setup, &format!("c{test}"))
    }
}

impl Runs for Coverage<'_> {
    fn request(&mut self, job: Job) -> Result<Option<Request>, String> {
        let Job::Run { test, .. } = job else {
            return Ok(None);
        };
        let (planned, program) = planned(self.programs, self.tests, test)?;
        let mut env = program.env.clone();
        if self.traced {
            env.push((TRACE.to_string(), path_text(&self.trace(test))?));
        }
        request(
            self.setup,
            program,
            format!("c{test}"),
            batch(&[planned]),
            env,
            &format!("c{test}"),
            self.limits,
        )
        .map(Some)
    }

    fn answered(
        &mut self,
        pool: &mut Pool,
        job: Job,
        report: Option<&Report>,
        _again: bool,
    ) -> Result<Next, String> {
        match job {
            Job::Check { program } => pool.checked(program, true),
            Job::Run { mutant, test, .. } => {
                pool.ran(mutant, test, End::Passed);
                let Some(report) = report else {
                    return Err(format!("the test {test} ran without a report"));
                };
                let text = match std::fs::read_to_string(self.trace(test)) {
                    Ok(text) => text,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
                    Err(error) => return Err(format!("the trace of test {test}: {error}")),
                };
                let reached = coverage::trace(&text)
                    .map_err(|error| format!("the trace of test {test}: {error}"))?;
                let found = Covered {
                    cover: coverage::judge(report, self.limits),
                    reached,
                    output: self.output(test),
                };
                if let Some(slot) = self.covered.get_mut(test) {
                    *slot = Some(found);
                }
            }
        }
        Ok(Next::Go)
    }
}

/// A mutant to decide: its id and its covering tests (indices into the
/// tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The mutant as its switch names it.
    pub id: Id,
    /// The tests that reached its switch in the coverage pass.
    pub covering: Vec<usize>,
}

/// What the mutant runs watch besides the tests.
#[derive(Debug, Clone)]
pub struct Watch {
    /// The memory guard's log, if there is one.
    pub log: Option<PathBuf>,
    /// The log's length when the run began: only later lines are read.
    pub log_start: u64,
    /// The run's directory, which `testrt-limit sweep` clears of orphans.
    pub run: PathBuf,
    /// The build's `CARGO_TARGET_TMPDIR`, emptied after a failed check.
    pub scratch: PathBuf,
    /// The memory guard's pidfile; its process is checked at each sweep.
    pub guard: Option<PathBuf>,
    /// How many mutant runs lie between two sweeps.
    pub every: usize,
}

/// What the mutant runs found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mutated {
    /// The fate of each mutant, in their order.
    pub fates: Vec<Fate>,
    /// The mutants run again after a failed check, by number.
    pub rerun: Vec<usize>,
    /// The processes the sweeps killed: left by mutant runs, so counted
    /// and not reported as `MU008`.
    pub swept: Vec<Swept>,
    /// How many sweeps ran.
    pub sweeps: usize,
    /// How many test processes ran under a mutant.
    pub runs: usize,
    /// The processes and their wall time by how they ended: passed,
    /// killed, timed out, ended by the machine or by an unexplained
    /// signal.
    pub spent: [Spent; 4],
}

/// Test processes and their wall time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Spent {
    /// How many.
    pub runs: usize,
    /// Their wall time together, in µs.
    pub wall_us: u64,
}

/// The file the standard output of the run of `mutant` whose first test
/// is `test` goes to; its re-run overwrites it. Runs of one test under
/// different mutants may run at once and write files of their own.
pub fn run_output(setup: &Setup, mutant: usize, test: usize) -> PathBuf {
    output(setup, &run_stem(mutant, test))
}

/// The name of the output files of the run of `mutant` whose first test
/// is `test`.
fn run_stem(mutant: usize, test: usize) -> String {
    format!("m{mutant}.{test}")
}

/// The file of the standard output of the run named `stem`.
fn output(setup: &Setup, stem: &str) -> PathBuf {
    setup.out.join(format!("{stem}.out"))
}

/// The arguments that run `tests` of one program, one after another.
fn batch(tests: &[&Planned]) -> Vec<String> {
    let mut args = vec!["--exact".to_string()];
    args.extend(tests.iter().map(|test| test.path.clone()));
    args.push("--test-threads=1".to_string());
    args
}

/// The request that runs `program` with `args` and `env` under `limits`,
/// its output in `<out>/<stem>.out` and `.err`.
fn request(
    setup: &Setup,
    program: &Program,
    token: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
    stem: &str,
    limits: &Limits,
) -> Result<Request, String> {
    Ok(Request {
        token,
        program: program.path.clone(),
        args,
        dir: program.dir.clone(),
        env,
        stdout: path_text(&output(setup, stem))?,
        stderr: path_text(&setup.out.join(format!("{stem}.err")))?,
        cpu_ms: limits.cpu_ms,
        wall_ms: limits.wall_ms,
        mem_mib: limits.mem_mib,
        block_ms: limits.block_ms,
        block_ppm: limits.block_ppm,
    })
}

/// Decides each of `targets` by running its covering tests under it,
/// through the pool, those of one program in one process
/// ([`select::batches`]); `baselines` are the tests' coverage results.
///
/// # Errors
///
/// A limiter cannot be started, cannot start a test or answers wrongly; a
/// directory cannot be made or emptied; the guard's log cannot be read;
/// the sweep fails; the guard has stopped.
pub fn mutate(
    setup: &Setup,
    programs: &[Program],
    tests: &[Planned],
    baselines: &[Baseline],
    targets: &[Target],
    watch: &Watch,
) -> Result<Mutated, String> {
    std::fs::create_dir_all(&setup.out)
        .map_err(|error| format!("cannot make {}: {error}", setup.out.display()))?;
    let of_program: Vec<usize> = tests.iter().map(|test| test.program).collect();
    let serial: Vec<Option<usize>> = tests.iter().map(|test| test.serial).collect();
    let batched = select::batches(targets, &of_program, &serial);
    let joined: Vec<Baseline> = batched
        .batches
        .iter()
        .map(|batch| select::joined(baselines, batch))
        .collect();
    let mut pool = Pool::new(
        programs.iter().map(|program| program.schedule).collect(),
        batched
            .batches
            .iter()
            .zip(&joined)
            .map(|(batch, baseline)| {
                let first = batch.first().and_then(|test| tests.get(*test));
                schedule::Test {
                    program: first.map_or(usize::MAX, |test| test.program),
                    cost_us: baseline.cpu_us,
                    serial: first.and_then(|test| test.serial),
                    members: batch.clone(),
                }
            })
            .collect(),
        batched.of,
    );
    let mut runs = Mutation {
        setup,
        programs,
        tests,
        baselines,
        batches: &batched.batches,
        joined: &joined,
        targets,
        watch,
        failed: Vec::new(),
        sweep_due: false,
        found: Mutated {
            fates: Vec::new(),
            rerun: Vec::new(),
            swept: Vec::new(),
            sweeps: 0,
            runs: 0,
            spent: [Spent::default(); 4],
        },
    };
    execute(setup, &mut pool, &mut runs)?;
    runs.sweep()?;
    let mut found = runs.found;
    found.fates = (0..targets.len())
        .map(|mutant| {
            pool.fate(mutant)
                .ok_or_else(|| format!("the mutant {mutant} was never decided"))
        })
        .collect::<Result<_, _>>()?;
    found.rerun = pool.rerun().to_vec();
    Ok(found)
}

/// Kills, with the limiter's `sweep`, every process whose program or
/// working directory lies under `run`; those it killed.
///
/// # Errors
///
/// The limiter cannot be started, fails or prints what is not a sweep.
pub fn sweep(limiter: &str, run: &Path) -> Result<Vec<Swept>, String> {
    let output = Command::new(limiter)
        .arg("sweep")
        .arg(run)
        .current_dir("/")
        .output()
        .map_err(|error| format!("cannot start {limiter} sweep: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{limiter} sweep failed ({}):\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    watch::swept(&String::from_utf8_lossy(&output.stdout))
}

/// The mutant runs as the dispatcher sees them.
struct Mutation<'a> {
    setup: &'a Setup,
    programs: &'a [Program],
    tests: &'a [Planned],
    baselines: &'a [Baseline],
    /// The tests of each batch.
    batches: &'a [Vec<usize>],
    /// The baseline of each batch.
    joined: &'a [Baseline],
    targets: &'a [Target],
    watch: &'a Watch,
    /// The programs whose check failed, to be answered once drained.
    failed: Vec<usize>,
    /// Whether a sweep waits for the drain.
    sweep_due: bool,
    found: Mutated,
}

impl Mutation<'_> {
    fn baseline(&self, test: usize) -> Result<&Baseline, String> {
        self.baselines
            .get(test)
            .ok_or_else(|| format!("the test {test} has no baseline"))
    }

    /// The baseline of `batch`.
    fn joined(&self, batch: usize) -> Result<&Baseline, String> {
        self.joined
            .get(batch)
            .ok_or_else(|| format!("the batch {batch} has no baseline"))
    }

    /// The guard's kills since the run began.
    fn kills(&self) -> Result<Vec<Kill>, String> {
        let Some(log) = &self.watch.log else {
            return Ok(Vec::new());
        };
        let bytes = match std::fs::read(log) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(format!("cannot read {}: {error}", log.display())),
        };
        let start = usize::try_from(self.watch.log_start).unwrap_or(usize::MAX);
        let since = bytes.get(start..).unwrap_or_default();
        Ok(watch::kills(&String::from_utf8_lossy(since)))
    }

    /// Runs `testrt-limit sweep` over the run's directory and checks the
    /// guard.
    fn sweep(&mut self) -> Result<(), String> {
        self.found
            .swept
            .extend(sweep(&self.setup.limiter, &self.watch.run)?);
        self.found.sweeps += 1;
        if let Some(pidfile) = &self.watch.guard {
            guard_running(pidfile)?;
        }
        Ok(())
    }

    /// Empties the build's `CARGO_TARGET_TMPDIR`.
    fn empty(&self) -> Result<(), String> {
        let dir = &self.watch.scratch;
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("cannot read {}: {error}", dir.display())),
        };
        for entry in entries {
            let path = entry
                .map_err(|error| format!("cannot read {}: {error}", dir.display()))?
                .path();
            let removed = if path.is_dir() && !path.is_symlink() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            removed.map_err(|error| format!("cannot remove {}: {error}", path.display()))?;
        }
        Ok(())
    }
}

impl Runs for Mutation<'_> {
    fn request(&mut self, job: Job) -> Result<Option<Request>, String> {
        match job {
            Job::Run {
                mutant,
                test: index,
                doubled,
            } => {
                let members = self.batches.get(index).ok_or_else(|| {
                    format!("the pool named the batch {index}, which does not exist")
                })?;
                let &first = members
                    .first()
                    .ok_or_else(|| format!("the batch {index} has no test"))?;
                let (_, program) = planned(self.programs, self.tests, first)?;
                let planned = members
                    .iter()
                    .map(|test| planned(self.programs, self.tests, *test).map(|(test, _)| test))
                    .collect::<Result<Vec<_>, _>>()?;
                let target = self.targets.get(mutant).ok_or_else(|| {
                    format!("the pool named the mutant {mutant}, which does not exist")
                })?;
                let limits = outcome::limits(self.joined(index)?, doubled);
                let mut env = program.env.clone();
                env.push((RUN.to_string(), watch::mutant_value(target.id)));
                request(
                    self.setup,
                    program,
                    format!("m{mutant}.{index}"),
                    batch(&planned),
                    env,
                    &run_stem(mutant, first),
                    &limits,
                )
                .map(Some)
            }
            Job::Check { program: index } => {
                let program = self.programs.get(index).ok_or_else(|| {
                    format!("the pool named the program {index}, which does not exist")
                })?;
                let mine: Vec<(usize, &Planned)> = self
                    .tests
                    .iter()
                    .enumerate()
                    .filter(|(_, test)| test.program == index)
                    .collect();
                if mine.is_empty() {
                    return Ok(None);
                }
                let mut args = vec!["--exact".to_string()];
                args.extend(mine.iter().map(|(_, test)| test.path.clone()));
                let baselines = mine
                    .iter()
                    .map(|(test, _)| self.baseline(*test))
                    .collect::<Result<Vec<_>, _>>()?;
                let limits = watch::check_limits(baselines.into_iter());
                request(
                    self.setup,
                    program,
                    format!("k{index}"),
                    args,
                    program.env.clone(),
                    &format!("k{index}"),
                    &limits,
                )
                .map(Some)
            }
        }
    }

    fn answered(
        &mut self,
        pool: &mut Pool,
        job: Job,
        report: Option<&Report>,
        again: bool,
    ) -> Result<Next, String> {
        match job {
            Job::Check { program } => {
                if report.is_none_or(watch::passed) {
                    pool.checked(program, true);
                    return Ok(Next::Go);
                }
                self.failed.push(program);
                Ok(Next::Drain)
            }
            Job::Run {
                mutant,
                test,
                doubled,
            } => {
                let Some(report) = report else {
                    return Err(format!("the batch {test} ran without a report"));
                };
                let baseline = self.joined(test)?;
                let kills = self.kills()?;
                let pressure = again && report.signal == Some(SIGKILL) && pressure()?;
                let context = Context {
                    baseline,
                    limits: outcome::limits(baseline, doubled),
                    kills: &kills,
                    pressure,
                    read_again: again,
                };
                let Some(end) = outcome::end(report, &context) else {
                    return Ok(Next::Later);
                };
                pool.ran(mutant, test, end);
                self.found.runs += 1;
                let kind = match end {
                    End::Passed => 0,
                    End::Killed => 1,
                    End::TimedOut { .. } => 2,
                    End::Environment | End::Unexplained(_) => 3,
                };
                if let Some(spent) = self.found.spent.get_mut(kind) {
                    spent.runs += 1;
                    spent.wall_us = spent.wall_us.saturating_add(report.wall_us);
                }
                if self.found.runs.is_multiple_of(self.watch.every.max(1)) {
                    self.sweep_due = true;
                    return Ok(Next::Drain);
                }
                Ok(Next::Go)
            }
        }
    }

    fn drained(&mut self, pool: &mut Pool) -> Result<(), String> {
        if !self.failed.is_empty() {
            self.empty()?;
            for program in std::mem::take(&mut self.failed) {
                pool.checked(program, false);
            }
        }
        if std::mem::take(&mut self.sweep_due) {
            self.sweep()?;
        }
        Ok(())
    }
}

/// Whether the machine's memory pressure is above normal now.
fn pressure() -> Result<bool, String> {
    let output = Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.memorystatus_vm_pressure_level"])
        .output()
        .map_err(|error| format!("cannot start sysctl: {error}"))?;
    watch::pressure(&String::from_utf8_lossy(&output.stdout))
}

/// Fails unless the process of the guard's pidfile runs and is the guard.
pub(super) fn guard_running(pidfile: &Path) -> Result<(), String> {
    let stopped = |why: String| format!("the memory guard has stopped: {why}");
    let text = std::fs::read_to_string(pidfile)
        .map_err(|error| stopped(format!("{}: {error}", pidfile.display())))?;
    let pid: u32 = text
        .trim()
        .parse()
        .map_err(|_| stopped(format!("{} holds no process id", pidfile.display())))?;
    let output = Command::new("/bin/ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
        .map_err(|error| format!("cannot start ps: {error}"))?;
    if String::from_utf8_lossy(&output.stdout).contains("memguard") {
        Ok(())
    } else {
        Err(stopped(format!("the process {pid} is not the guard")))
    }
}

/// The test `test` and its program.
fn planned<'a>(
    programs: &'a [Program],
    tests: &'a [Planned],
    test: usize,
) -> Result<(&'a Planned, &'a Program), String> {
    let planned = tests
        .get(test)
        .ok_or_else(|| format!("the pool named the test {test}, which does not exist"))?;
    let program = programs.get(planned.program).ok_or_else(|| {
        format!(
            "the test {} names the program {}, which does not exist",
            planned.path, planned.program
        )
    })?;
    Ok((planned, program))
}

/// `path` as text, which the limiter's JSON needs.
fn path_text(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| format!("{} is not UTF-8", path.display()))
}

/// What a worker sends back: its number and the limiter's answer.
type Answered = (usize, Result<Answer, String>);

/// What the dispatcher does after an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Go on.
    Go,
    /// Decide the job again with the same report after the guard's
    /// interval.
    Later,
    /// Start no job until every worker is free and no job waits, then
    /// call [`Runs::drained`].
    Drain,
}

/// A pass of runs as the dispatcher drives it.
trait Runs {
    /// The run of `job`, or `None` when it is decided without a run.
    fn request(&mut self, job: Job) -> Result<Option<Request>, String>;
    /// Reports the end of `job` to the pool, with the report of its run;
    /// `again` when it is decided after the guard's interval.
    fn answered(
        &mut self,
        pool: &mut Pool,
        job: Job,
        report: Option<&Report>,
        again: bool,
    ) -> Result<Next, String>;
    /// Called once the pool is drained after [`Next::Drain`].
    fn drained(&mut self, _pool: &mut Pool) -> Result<(), String> {
        Ok(())
    }
}

/// Runs the jobs of `pool` on `setup.jobs` workers, each with a limiter of
/// its own, until the pool is done.
fn execute(setup: &Setup, pool: &mut Pool, runs: &mut dyn Runs) -> Result<(), String> {
    let jobs = setup.jobs.max(1);
    std::thread::scope(|scope| {
        let (done, results) = mpsc::channel::<Answered>();
        let mut senders = Vec::with_capacity(jobs);
        for worker in 0..jobs {
            let (send, receive) = mpsc::channel::<Request>();
            senders.push(send);
            let done = done.clone();
            scope.spawn(move || work(setup, worker, &receive, &done));
        }
        drop(done);
        let result = dispatch(pool, &senders, &results, runs);
        // Closing the channels ends the workers, whose limiters then exit.
        drop(senders);
        result
    })
}

/// One worker: starts its limiter and asks it each request it receives.
fn work(
    setup: &Setup,
    worker: usize,
    receive: &mpsc::Receiver<Request>,
    done: &mpsc::Sender<Answered>,
) {
    let mut limiter = match Limiter::start(&setup.limiter, &setup.args, &setup.inherited) {
        Ok(limiter) => Some(limiter),
        Err(error) => {
            let _ = done.send((worker, Err(error)));
            None
        }
    };
    while let Ok(request) = receive.recv() {
        let answer = match limiter.as_mut() {
            Some(limiter) => limiter.ask(&request),
            None => Err("the limiter of this worker did not start".to_string()),
        };
        let failed = answer.is_err();
        if done.send((worker, answer)).is_err() || failed {
            return;
        }
    }
}

/// The microseconds since `start`, the dispatcher's clock.
fn since(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// The main loop: hands each free worker the pool's next job and reports
/// each end, until the pool is done.
fn dispatch(
    pool: &mut Pool,
    senders: &[mpsc::Sender<Request>],
    results: &mpsc::Receiver<Answered>,
    runs: &mut dyn Runs,
) -> Result<(), String> {
    let start = Instant::now();
    let mut running: Vec<Option<Job>> = vec![None; senders.len()];
    let mut idle: Vec<usize> = (0..senders.len()).rev().collect();
    let mut later: Later<(Job, Report)> = Later::default();
    let mut draining = false;
    loop {
        for (job, report) in later.due(since(start)) {
            match runs.answered(pool, job, Some(&report), true)? {
                Next::Go => {}
                Next::Drain => draining = true,
                Next::Later => return Err(format!("the job {job:?} was decided later twice")),
            }
        }
        let free = idle.len() == senders.len();
        if draining && free && later.is_empty() {
            draining = false;
            runs.drained(pool)?;
        }
        while let (false, Some(&worker)) = (draining, idle.last()) {
            let Some(job) = pool.job() else {
                break;
            };
            let Some(run) = runs.request(job)? else {
                if runs.answered(pool, job, None, false)? == Next::Drain {
                    draining = true;
                }
                continue;
            };
            let sent = senders
                .get(worker)
                .is_some_and(|sender| sender.send(run).is_ok());
            if !sent {
                return Err(format!("the worker {worker} has stopped"));
            }
            if let Some(slot) = running.get_mut(worker) {
                *slot = Some(job);
            }
            idle.pop();
        }
        let free = idle.len() == senders.len();
        if free && later.is_empty() {
            if draining {
                continue;
            }
            if pool.done() {
                return Ok(());
            }
            return Err("the pool has jobs left that no worker may start".to_string());
        }
        let (worker, answer) = match later.wait_us(since(start)) {
            None => results
                .recv()
                .map_err(|_| "every worker has stopped".to_string())?,
            Some(wait) => match results.recv_timeout(Duration::from_micros(wait)) {
                Ok(received) => received,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("every worker has stopped".to_string());
                }
            },
        };
        let Some(job) = running.get_mut(worker).and_then(Option::take) else {
            // A limiter that did not start reports before any job.
            return Err(match answer {
                Err(error) => error,
                Ok(_) => format!("the worker {worker} answered without a job"),
            });
        };
        idle.push(worker);
        match answer? {
            Answer::Report(report) => match runs.answered(pool, job, Some(&report), false)? {
                Next::Go => {}
                Next::Drain => draining = true,
                Next::Later => later.push(since(start), (job, report)),
            },
            Answer::Fault { token, message } => {
                return Err(format!(
                    "the limiter cannot start the test {token}: {message}"
                ));
            }
        }
    }
}
