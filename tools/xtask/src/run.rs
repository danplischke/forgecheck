//! The part of `xtask` that touches the world: processes, files, the
//! environment. Everything it decides is decided by the pure modules next
//! to it; the tests of this module are `tests/binary.rs` and
//! `tests/container.rs`.

use crate::cli::{self, Command, HandoffVariant};
use crate::demo;
use crate::error::{Finding, XtaskError};
use crate::fuzz;
use crate::gate::{self, RunContext, RunError, Runner, StepOutcome};
use crate::linux::{self, Arch, LinuxRun};
use crate::load::Carried;
use crate::pin;
use crate::tiers::{Internal, Line, Step, TIERS_FILE, Target, Tier, Tiers};
use crate::toolchain;
use crate::tree;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Instant;

/// Runs `xtask` with the arguments after the program name and returns the
/// process exit code: 0 pass, 1 findings, 2 usage or environment error.
pub fn run(arguments: &[String]) -> u8 {
    let result = cli::parse_invocation(arguments).and_then(|invocation| {
        let Some(root) = root_for(&invocation, tree_root)? else {
            return match crate::load::child() {
                0 => Ok(()),
                code => Err(environment(format!("the load ended with {code}"))),
            };
        };
        match invocation.command {
            Command::Toolchain => internal_command(Internal::Toolchain, &root),
            Command::Check { tier, target } => check(&root, tier, target.as_deref()),
            Command::TreeSnapshot { all, out } => tree_snapshot(&root, all, &out),
            Command::Clean => tree::clean(&root),
            Command::Process => internal_command(Internal::Process, &root),
            Command::Repo => internal_command(Internal::Repo, &root),
            Command::Deps => internal_command(Internal::Deps, &root),
            Command::Fontdata => crate::fontdata::run(&root),
            Command::LintOs => internal_command(Internal::LintOs, &root),
            Command::LintUnsafe => internal_command(Internal::LintUnsafe, &root),
            Command::LintKeys => internal_command(Internal::LintKeys, &root),
            Command::Demos => internal_command(Internal::Demos, &root),
            Command::EachCommit => internal_command(Internal::EachCommit, &root),
            Command::UnsafeRuns => internal_command(Internal::UnsafeRuns, &root),
            Command::Demo { gate } => demo_run(&root, gate.as_deref()),
            Command::LinuxImage { arch } => linux_image(&root, arch),
            Command::Linux { arch, arguments } => linux_run(root, arch, &arguments),
            Command::Handoff {
                runs,
                variant,
                target,
            } => handoff(&root, runs, variant, target.as_deref()),
            Command::Simhash { target } => simhash(&root, target.as_deref()),
            Command::Rasterhash { target } => rasterhash(&root, target.as_deref()),
            Command::Bench { mode, only } => crate::bench_run::bench(&root, mode, only.as_deref()),
            Command::Size => crate::bench_run::size(&root),
            Command::LedgerCheck { phase } => {
                crate::bench_run::ledger_check(&root, phase.as_deref())
            }
            Command::FuzzList => fuzz_list(&root),
            Command::FuzzAll { budget } => fuzz_all(&root, budget),
            Command::Fuzz { target, budget } => fuzz_run(&root, &target, budget),
            Command::FuzzKeep { target, input } => fuzz_keep(&root, &target, &input),
            Command::Mutants { mode, unit } => {
                let programs = Programs::from_environment();
                let path = programs.search_path();
                crate::mutants::drive::run(&root, &mode, unit, &programs.cargo, path)
            }
            // It has no tree: see `root_for`.
            Command::LoadChild => Ok(()),
        }
    });
    match result {
        Ok(()) => 0,
        Err(error) => {
            match &error {
                // Findings are the gate's result and go to standard output.
                XtaskError::Findings(_) => println!("{error}"),
                XtaskError::Usage(_) => eprintln!("xtask: {error}\n{}", cli::USAGE),
                _ => eprintln!("xtask: {error}"),
            }
            error.exit_code()
        }
    }
}

fn environment(text: String) -> XtaskError {
    XtaskError::Environment(text)
}

/// The tree of `invocation`, found by `resolve`; none for the one command
/// that reads no tree, the load generator's process, which must do its
/// work also where the tree this program was built in cannot be found (a
/// program that was moved, a tree mounted at another path).
fn root_for(
    invocation: &cli::Invocation,
    resolve: impl FnOnce(Option<&str>) -> Result<PathBuf, XtaskError>,
) -> Result<Option<PathBuf>, XtaskError> {
    match invocation.command {
        Command::LoadChild => Ok(None),
        _ => resolve(invocation.root.as_deref()).map(Some),
    }
}

/// What `handoff` ends with: what the simulator, which ended with `code`
/// (`status` in words), found, and, when it found nothing, whether it ran
/// under the load it was to run under.
fn handoff_result(code: Option<i32>, status: &str, carried: &Carried) -> Result<(), XtaskError> {
    match code {
        Some(0) if carried.whole() => Ok(()),
        Some(0) => Err(environment(format!(
            "the hand-off test did not run under its load: {} of the load generator's processes \
             ended before their work, {} could not be started ({})",
            carried.early,
            carried.unstartable,
            carried.first.as_deref().unwrap_or("no more is known"),
        ))),
        Some(1) => Err(XtaskError::StepFailed(
            "the hand-off test found something".to_string(),
        )),
        _ => Err(environment(format!("the simulator ended with {status}"))),
    }
}

/// The tree a command runs on, as an absolute path: the value of `--root`,
/// otherwise the repository this program was built in. Everything a run
/// reads and writes, the gate report included, lies below it, and the report
/// names it; so a run on another tree leaves no report in the repository's
/// `target/gate/`.
fn tree_root(given: Option<&str>) -> Result<PathBuf, XtaskError> {
    let path = given.unwrap_or(".");
    let root =
        std::fs::canonicalize(path).map_err(|e| environment(format!("the root {path}: {e}")))?;
    if root.is_dir() {
        Ok(root)
    } else {
        Err(environment(format!("the root {path} is not a directory")))
    }
}

pub(crate) fn read(root: &Path, path: &str) -> Result<String, XtaskError> {
    std::fs::read_to_string(root.join(path)).map_err(|e| environment(format!("{path}: {e}")))
}

/// The toolchain `cargo` that started `xtask`, and the directory it lives
/// in. Programs of the toolchain are taken from that directory, not from
/// `PATH`: `rustup run` sets no `PATH`, so a `rustc` found there could be
/// another compiler than the one that built this program.
pub(crate) struct Programs {
    cargo: PathBuf,
    bin_dir: Option<PathBuf>,
}

impl Programs {
    pub(crate) fn from_environment() -> Programs {
        match std::env::var_os("CARGO").map(PathBuf::from) {
            Some(cargo) => {
                let bin_dir = cargo.parent().map(Path::to_path_buf);
                Programs { cargo, bin_dir }
            }
            None => Programs {
                cargo: PathBuf::from("cargo"),
                bin_dir: None,
            },
        }
    }

    fn path_of(&self, program: &str) -> PathBuf {
        match &self.bin_dir {
            Some(dir) => dir.join(program),
            None => PathBuf::from(program),
        }
    }

    /// Whether `program` exists where it will be looked for.
    fn has(&self, program: &str) -> bool {
        match &self.bin_dir {
            Some(dir) => dir.join(program).is_file(),
            None => std::env::var_os("PATH").is_some_and(|path| {
                std::env::split_paths(&path).any(|dir| dir.join(program).is_file())
            }),
        }
    }

    /// The programs with `cargo` at `cargo` and no toolchain directory,
    /// for the tests that need `git`, which run on macOS only.
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn with_cargo(cargo: &str) -> Programs {
        Programs {
            cargo: PathBuf::from(cargo),
            bin_dir: None,
        }
    }

    /// `PATH` with the toolchain's directory first.
    pub(crate) fn search_path(&self) -> Option<OsString> {
        let dir = self.bin_dir.clone()?;
        let rest = std::env::var_os("PATH").unwrap_or_default();
        std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(&rest))).ok()
    }

    fn rustc(&self, arguments: &[&str]) -> Result<String, XtaskError> {
        rustc_output(&self.path_of("rustc"), arguments)
    }
}

/// A `cargo` command for `programs`'s toolchain, run in `root`, with `PATH`
/// set so that a child process that itself runs `cargo` finds the same one
/// (see [`Programs`]: `rustup run` sets no `PATH`).
pub(crate) fn cargo(programs: &Programs, root: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(&programs.cargo);
    command.current_dir(root);
    if let Some(path) = programs.search_path() {
        command.env("PATH", path);
    }
    command
}

/// What the `rustc` at `rustc` prints for `arguments`.
fn rustc_output(rustc: &Path, arguments: &[&str]) -> Result<String, XtaskError> {
    let output = std::process::Command::new(rustc)
        .args(arguments)
        .output()
        .map_err(|e| environment(format!("{}: {e}", rustc.display())))?;
    if !output.status.success() {
        return Err(environment(format!(
            "`{} {}` ended with {}",
            rustc.display(),
            arguments.join(" "),
            output.status
        )));
    }
    String::from_utf8(output.stdout).map_err(|_| {
        environment(format!(
            "{} printed text that is not UTF-8",
            rustc.display()
        ))
    })
}

/// Where rustup keeps its toolchains: `RUSTUP_HOME`, otherwise `.rustup` in
/// the home directory (rustup's own rule).
fn rustup_home() -> Result<PathBuf, XtaskError> {
    if let Some(home) = std::env::var_os("RUSTUP_HOME").filter(|home| !home.is_empty()) {
        return Ok(PathBuf::from(home));
    }
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".rustup"))
        .ok_or_else(|| environment("neither RUSTUP_HOME nor HOME is set".to_string()))
}

/// Compares the installed toolchain that carries the pinned nightly's name
/// with the recorded build (`TC003`). The toolchain's `rustc` is run from
/// its directory, never through `rustup run`, which would install a missing
/// toolchain; a gate installs nothing. A toolchain that is not there is an
/// environment error that names it.
fn nightly_findings(nightly: &pin::NightlyPin, host: &str) -> Result<Vec<Finding>, XtaskError> {
    let name = format!("{}-{host}", nightly.channel);
    let rustc = rustup_home()?
        .join("toolchains")
        .join(&name)
        .join("bin/rustc");
    if !rustc.is_file() {
        return Err(environment(format!(
            "the pinned toolchain {name} is not installed (no {}); install it with `rustup toolchain install {} --profile minimal --component miri --component rust-src`",
            rustc.display(),
            nightly.channel
        )));
    }
    let seen = toolchain::parse_rustc_verbose(&rustc_output(&rustc, &["-vV"])?)?;
    Ok(toolchain::compare_nightly(nightly, &seen))
}

/// Compares the compiler that runs with the two pin files.
fn toolchain_findings(programs: &Programs, root: &Path) -> Result<Vec<Finding>, XtaskError> {
    let file = pin::parse_toolchain_file(&read(root, "rust-toolchain.toml")?)
        .map_err(|e| environment(format!("rust-toolchain.toml: {e}")))?;
    let pins = pin::parse_toolchain_pins(&read(root, "tools/xtask/toolchains.tsv")?)
        .map_err(|e| environment(format!("tools/xtask/toolchains.tsv: {e}")))?;
    let stable = pins.stable;
    let seen = toolchain::parse_rustc_verbose(&programs.rustc(&["-vV"])?)?;
    // The Linux image holds only its own target; the list is compared where
    // the cross-target clippy runs, on macOS (phase plan E0, 6.1).
    let installed = if cfg!(target_os = "macos") {
        let sysroot = PathBuf::from(programs.rustc(&["--print", "sysroot"])?.trim());
        let present: Vec<String> = file
            .targets
            .iter()
            .filter(|target| {
                sysroot
                    .join("lib/rustlib")
                    .join(target)
                    .join("lib")
                    .is_dir()
            })
            .cloned()
            .collect();
        Some(present)
    } else {
        None
    };
    let mut findings = toolchain::compare(&file, &stable, &seen, installed.as_deref());
    // The nightly is a test tool of the macOS host (Miri, sanitisers); the
    // Linux image holds the stable toolchain only (phase plan E0, 7.2).
    if cfg!(target_os = "macos") {
        findings.extend(nightly_findings(&pins.nightly, &seen.host)?);
    }
    findings.extend(runtime_findings(root, &stable)?);
    Ok(findings)
}

/// What a check that runs inside `xtask` prints on every run, and its
/// findings.
fn internal_findings(
    internal: Internal,
    programs: &Programs,
    root: &Path,
) -> Result<(Vec<String>, Vec<Finding>), XtaskError> {
    let silent = |findings| (Vec::new(), findings);
    match internal {
        Internal::Toolchain => toolchain_findings(programs, root).map(silent),
        Internal::Process => crate::process::findings(root).map(silent),
        Internal::Repo => crate::repo::findings(root).map(silent),
        Internal::NightlyAge => crate::nightly::findings(root).map(silent),
        Internal::LintOs => {
            let report = crate::lint_os::report_of(root)?;
            Ok((report.lines(), report.findings))
        }
        Internal::LintUnsafe => crate::lint_unsafe::findings(root).map(silent),
        Internal::LintKeys => crate::lint_keys::findings(root).map(silent),
        Internal::EachCommit => crate::each_commit::run(root, programs),
        Internal::UnsafeRuns => {
            let pins = pin::parse_toolchain_pins(&read(root, "tools/xtask/toolchains.tsv")?)
                .map_err(|e| environment(format!("tools/xtask/toolchains.tsv: {e}")))?;
            let host = toolchain::parse_rustc_verbose(&programs.rustc(&["-vV"])?)?.host;
            let bin = rustup_home()?
                .join("toolchains")
                .join(format!("{}-{host}", pins.nightly.channel))
                .join("bin");
            crate::unsafe_runs::run_all(root, &bin)
        }
        Internal::Demos => demo_list(root).map(|(_, findings)| (Vec::new(), findings)),
        Internal::Deps => {
            let report = crate::deps::report(root)?;
            Ok((report.lines(), report.findings))
        }
    }
}

fn internal_command(internal: Internal, root: &Path) -> Result<(), XtaskError> {
    let (lines, findings) = internal_findings(internal, &Programs::from_environment(), root)?;
    for line in lines {
        println!("{line}");
    }
    if findings.is_empty() {
        Ok(())
    } else {
        Err(XtaskError::Findings(findings))
    }
}

/// The rows of the list of demos, and the `DM001` findings of the list
/// against 4.9 and the test sources.
fn demo_list(root: &Path) -> Result<(Vec<demo::Demo>, Vec<Finding>), XtaskError> {
    let gates = demo::gates(&read(root, demo::PLAN_FILE)?);
    let (demos, mut findings) = demo::parse(&read(root, demo::DEMOS_FILE)?);
    let directory = |package: &str| {
        ["tools", "crates"]
            .map(|parent| format!("{parent}/{package}"))
            .into_iter()
            .find(|dir| root.join(dir).join("Cargo.toml").is_file())
    };
    let source = |path: &str| std::fs::read_to_string(root.join(path)).ok();
    findings.extend(demo::check(&demos, &gates, directory, source));
    Ok((demos, findings))
}

/// `demo <gate> | --all`: runs the tests of the demos of this platform
/// (the host runs `host` and `both`, Linux `both` and `linux`), one
/// `cargo test` per package and harness, and prints the account.
fn demo_run(root: &Path, gate: Option<&str>) -> Result<(), XtaskError> {
    let (demos, findings) = demo_list(root)?;
    if !findings.is_empty() {
        return Err(XtaskError::Findings(findings));
    }
    let host = cfg!(target_os = "macos");
    let chosen: Vec<&demo::Demo> = demos
        .iter()
        .filter(|demo| gate.is_none_or(|gate| demo.gate == gate))
        .filter(|demo| demo.place.runs_on(host))
        .collect();
    if let (Some(gate), true) = (gate, chosen.is_empty()) {
        return Err(XtaskError::Usage(format!(
            "`{gate}` is not a gate with a demo on this platform"
        )));
    }
    let programs = Programs::from_environment();
    let mut passed = std::collections::BTreeSet::new();
    for ((package, harness), names) in demo::runs(&chosen) {
        let mut command = cargo(&programs, root);
        command
            .args(["test", "--locked", "--offline", "-p", &package])
            .args(harness.words())
            .args(["--", "--exact"])
            .args(&names)
            .stderr(std::process::Stdio::inherit());
        let output = command
            .output()
            .map_err(|e| environment(format!("cargo test -p {package}: {e}")))?;
        passed.extend(demo::passed(&String::from_utf8_lossy(&output.stdout)));
    }
    let (lines, findings) = demo::account(&chosen, &passed);
    for line in lines {
        println!("{line}");
    }
    if findings.is_empty() {
        Ok(())
    } else {
        Err(XtaskError::Findings(findings))
    }
}

/// `tree-snapshot [--all] <out>`: the listing is complete before the file
/// is written, so a failed run leaves no partial listing.
fn tree_snapshot(root: &Path, all: bool, out: &str) -> Result<(), XtaskError> {
    let exclusions = if all {
        tree::Exclusions::all()
    } else {
        tree::exclusions(root)?
    };
    let listing = tree::snapshot(root, &exclusions)?;
    std::fs::write(out, listing).map_err(|e| environment(format!("{out}: {e}")))
}

/// Where a program named without a directory is found on `PATH`.
fn on_path(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let path = PathBuf::from(program);
        return path.is_file().then_some(path);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

/// Runs steps as processes, in the root of the tree.
struct ProcessRunner {
    programs: Programs,
    root: PathBuf,
}

impl ProcessRunner {
    /// Starts `command` with standard output and standard error joined in
    /// one pipe, copies what arrives to this process's standard output and
    /// returns it with the exit code.
    fn capture(
        &self,
        mut command: std::process::Command,
        program: &str,
    ) -> Result<(i32, Vec<u8>), RunError> {
        let other = |e: std::io::Error| RunError::Other(e.to_string());
        let (mut reader, writer) = std::io::pipe().map_err(other)?;
        command
            .current_dir(&self.root)
            .stdin(std::process::Stdio::null())
            .stdout(writer.try_clone().map_err(other)?)
            .stderr(writer);
        let mut child = command.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                RunError::Missing(program.to_string())
            } else {
                RunError::Other(e.to_string())
            }
        })?;
        // The command holds the writing ends; the pipe ends when the child
        // and everything it started have closed theirs.
        drop(command);
        let mut output = Vec::new();
        let mut buffer = [0u8; 8192];
        let mut stdout = std::io::stdout();
        loop {
            let count = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(other(e)),
            };
            let chunk = buffer.get(..count).unwrap_or_default();
            output.extend_from_slice(chunk);
            stdout.write_all(chunk).map_err(other)?;
            stdout.flush().map_err(other)?;
        }
        let status = child.wait().map_err(other)?;
        Ok((exit_code_of(status), output))
    }
}

impl Runner for ProcessRunner {
    fn run(&mut self, line: &Line) -> Result<StepOutcome, RunError> {
        let step = &line.step;
        println!("== {}", step.command());
        for program in step.needs() {
            if !self.programs.has(program) {
                return Err(RunError::Missing((*program).to_string()));
            }
        }
        let start = Instant::now();
        let (exit_code, output) = match step {
            Step::Xtask(internal) => {
                match internal_findings(*internal, &self.programs, &self.root) {
                    Ok((lines, findings)) => {
                        let mut text: String =
                            lines.iter().map(|line| format!("{line}\n")).collect();
                        let code = if findings.is_empty() {
                            0
                        } else {
                            text.push_str(&format!("{}\n", XtaskError::Findings(findings)));
                            1
                        };
                        print!("{text}");
                        (code, text.into_bytes())
                    }
                    Err(error) => return Err(RunError::Other(error.to_string())),
                }
            }
            Step::Cargo(arguments) => {
                let mut command = std::process::Command::new(&self.programs.cargo);
                command.args(arguments);
                if let Some(path) = self.programs.search_path() {
                    command.env("PATH", path);
                }
                // The number of property cases is what the tier line says,
                // not what the caller's environment happens to hold.
                match line.cases {
                    Some(cases) => command.env(testkit::prop::CASES_VARIABLE, cases.name()),
                    None => command.env_remove(testkit::prop::CASES_VARIABLE),
                };
                self.capture(command, &self.programs.cargo.display().to_string())?
            }
            Step::Program(words) => {
                let (name, arguments) = match words.split_first() {
                    Some(split) => split,
                    None => return Err(RunError::Other("no command".to_string())),
                };
                let program = on_path(name).ok_or_else(|| RunError::Missing(name.clone()))?;
                let mut command = std::process::Command::new(program);
                command
                    .args(arguments)
                    .env_remove(testkit::prop::CASES_VARIABLE);
                self.capture(command, name)?
            }
        };
        let duration_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(StepOutcome {
            exit_code,
            duration_ms,
            output,
        })
    }
}

/// The exit code, or -1 for a process a signal ended.
fn exit_code_of(status: ExitStatus) -> i32 {
    status.code().unwrap_or(-1)
}

fn git_head(root: &Path) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    String::from_utf8(output.stdout).map_err(|_| "git printed text that is not UTF-8".to_string())
}

fn check(root: &Path, tier: Tier, requested: Option<&str>) -> Result<(), XtaskError> {
    let host = Target::host().ok_or_else(|| {
        environment("this platform is not one of the four gate targets".to_string())
    })?;
    let target = Target::select(host, requested)?;
    let tiers = Tiers::parse(&read(root, TIERS_FILE)?)?;
    let lines = gate::tier_steps(&tiers, tier, target)?;
    let passed_in = std::env::var(linux::HEAD_VARIABLE).ok();
    let head = gate::resolve_head(passed_in.as_deref(), || git_head(root))?;
    let file = pin::parse_toolchain_file(&read(root, "rust-toolchain.toml")?)
        .map_err(|e| environment(format!("rust-toolchain.toml: {e}")))?;
    let context = RunContext {
        root: root.display().to_string(),
        host: host.triple().to_string(),
        toolchain: file.channel,
        head,
        tree_hash: tree::tree_hash(root)?,
    };
    let mut runner = ProcessRunner {
        programs: Programs::from_environment(),
        root: root.to_path_buf(),
    };
    let run = gate::run_tier(&lines, tier, target, &context, &mut runner);

    let gate_dir = root.join("target/gate");
    std::fs::create_dir_all(&gate_dir)
        .map_err(|e| environment(format!("{}: {e}", gate_dir.display())))?;
    let report = gate_dir.join(run.report.file_name());
    std::fs::write(&report, run.report.to_json())
        .map_err(|e| environment(format!("{}: {e}", report.display())))?;
    println!(
        "gate {} {}: {} ({})",
        run.report.target,
        run.report.tier,
        if run.report.pass { "pass" } else { "fail" },
        report.display()
    );
    run.error.map_or(Ok(()), Err)
}

fn docker(arguments: &[String]) -> Result<ExitStatus, XtaskError> {
    std::process::Command::new("docker")
        .args(arguments)
        .status()
        .map_err(|e| environment(format!("docker: {e}")))
}

fn linux_image(root: &Path, arch: Arch) -> Result<(), XtaskError> {
    let directory = root.join("tools/linux");
    let status = docker(&linux::image_build_arguments(arch, &directory))?;
    if status.success() {
        Ok(())
    } else {
        Err(environment(format!(
            "`docker build` for {} ended with {status}",
            arch.image()
        )))
    }
}

fn linux_run(repo: PathBuf, arch: Arch, arguments: &[String]) -> Result<(), XtaskError> {
    let head = gate::resolve_head(None, || git_head(&repo))?;
    // The mount point must exist below the read-only mount.
    let gate_dir = repo.join("target/gate");
    std::fs::create_dir_all(&gate_dir)
        .map_err(|e| environment(format!("{}: {e}", gate_dir.display())))?;
    let run = LinuxRun {
        arch,
        repo,
        gate_dir,
        head,
        command: linux::xtask_command(arguments),
    };
    let status = docker(&linux::linux_run_arguments(&run))?;
    match status.code() {
        Some(0) => Ok(()),
        Some(1) => Err(XtaskError::StepFailed(format!(
            "the run in the {} container found something",
            arch.name()
        ))),
        _ => Err(environment(format!(
            "the run in the {} container ended with {status}",
            arch.name()
        ))),
    }
}

/// The committed trace hash of seed 1 of the `store` workload.
const SIM_HASH_FILE: &str = "tools/sim/tests/expected/store-seed-1.sha256";

/// `cargo run` of the simulator, for `target` if one is given, with the
/// simulator's own arguments `rest`.
fn sim_command(
    programs: &Programs,
    root: &Path,
    quiet: bool,
    target: Option<&str>,
    rest: &[&str],
) -> std::process::Command {
    let mut command = std::process::Command::new(&programs.cargo);
    command.arg("run");
    if quiet {
        command.arg("--quiet");
    }
    command.args(["--locked", "--offline", "-p", "sim"]);
    if let Some(target) = target {
        command.args(["--target", target]);
    }
    command.arg("--").args(rest).current_dir(root);
    if let Some(path) = programs.search_path() {
        command.env("PATH", path);
    }
    command
}

/// `handoff`: the simulator runs one seed `runs` times while a process per
/// core does arithmetic (phase plan E0, 4.8). The load is stopped when the
/// simulator has ended and on every other way out of this function; were
/// this process killed, its pipes would end and the load with them.
fn handoff(
    root: &Path,
    runs: u64,
    variant: HandoffVariant,
    target: Option<&str>,
) -> Result<(), XtaskError> {
    let programs = Programs::from_environment();
    let own = std::env::current_exe().map_err(|e| environment(format!("this program: {e}")))?;
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let runs = runs.to_string();
    let rest = ["handoff", "--runs", &runs, "--variant", variant.name()];
    let mut command = sim_command(&programs, root, false, target, &rest);
    let load = crate::load::Load::start(&own, cores).map_err(environment)?;
    let status = command.status();
    let carried = load.stop();
    let status = status.map_err(|e| environment(format!("{}: {e}", programs.cargo.display())))?;
    handoff_result(status.code(), &status.to_string(), &carried)
}

/// `simhash`: prints the SHA-256 of the trace of seed 1 of the `store`
/// workload as the simulator prints it, and compares it with the committed
/// one (`SH001`; phase plan E0, 10.1 #12).
fn simhash(root: &Path, target: Option<&str>) -> Result<(), XtaskError> {
    let programs = Programs::from_environment();
    let rest = ["replay", "--workload", "store", "--seed", "1", "--trace"];
    let output = sim_command(&programs, root, true, target, &rest)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| environment(format!("{}: {e}", programs.cargo.display())))?;
    if !output.status.success() {
        return Err(environment(format!(
            "the simulator ended with {}",
            output.status
        )));
    }
    let digest = testkit::sha256::digest(&output.stdout)
        .map_err(|_| environment("the trace is too long to hash".to_string()))?;
    let hash = testkit::sha256::hex(&digest);
    println!("{hash}");
    let committed = read(root, SIM_HASH_FILE)?;
    let committed = committed.trim_end();
    if hash == committed {
        Ok(())
    } else {
        Err(XtaskError::Findings(vec![Finding {
            code: "SH001",
            location: format!("{SIM_HASH_FILE}:1"),
            text: format!("the trace hash is {hash}, the committed one is {committed}"),
        }]))
    }
}

/// The test that pins the X3 hash of one page (phase plan E2a, exit
/// criterion X3); that of the fast render subset is in
/// `crates/example-cli/tests/expected.rs`.
const X3_TEST: &str = "crates/pdf-render/tests/x3.rs";

/// `rasterhash`: runs the two X3 tests for `target` (the host's when none is
/// given): that of pdf-render, which holds the pinned hash of one page and
/// prints it for every SIMD level and pool size it renders with, and that of
/// example-cli, which compares the pages of the fast render subset with
/// `tests/expected/render/x3.tsv`. A failed test is `RH001` (phase plan E2a,
/// steps S3 and S14).
fn rasterhash(root: &Path, target: Option<&str>) -> Result<(), XtaskError> {
    let programs = Programs::from_environment();
    let mut command = cargo(&programs, root);
    command.args([
        "test",
        "--locked",
        "--offline",
        "-p",
        "pdf-render",
        "-p",
        &crate::bench_run::cli_package(root)?,
        "--test",
        "x3",
        "--test",
        "expected",
    ]);
    if let Some(target) = target {
        command.args(["--target", target]);
    }
    command
        .args(["--", "--nocapture", "x3_"])
        .stdin(std::process::Stdio::null());
    let status = command
        .status()
        .map_err(|e| environment(format!("{}: {e}", programs.cargo.display())))?;
    if status.success() {
        return Ok(());
    }
    if status.code().is_none() {
        return Err(environment(format!("the X3 test ended with {status}")));
    }
    Err(XtaskError::Findings(vec![Finding {
        code: "RH001",
        location: format!("{X3_TEST}:1"),
        text: format!(
            "the X3 test failed ({status}); its output above names the level and pool size, or the table that differs"
        ),
    }]))
}

/// The targets of the tree with their flags and findings (`FZ001`,
/// `FZ002`); see [`crate::fuzz::list`].
fn fuzz_listing(root: &Path) -> Result<fuzz::Listing, XtaskError> {
    let mut facts = crate::process::Facts::default();
    let content = |path: &str| {
        path == fuzz::MANIFEST_FILE
            || path == fuzz::REPLAY_FILE
            || path.contains("/fuzz/regressions/")
    };
    crate::process::gather(&mut facts, root, "crates", true, &content)?;
    crate::process::gather(&mut facts, root, "tools", true, &content)?;
    match std::fs::read(root.join(fuzz::CORPUS_FILE)) {
        Ok(bytes) => {
            facts.files.insert(fuzz::CORPUS_FILE.to_string(), bytes);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(environment(format!("{}: {e}", fuzz::CORPUS_FILE))),
    }
    fuzz::list(&facts)
}

/// `fuzz --list`: one line per target, then the findings.
fn fuzz_list(root: &Path) -> Result<(), XtaskError> {
    let listing = fuzz_listing(root)?;
    for target in &listing.targets {
        println!("{}\t{}", target.name, target.file);
    }
    if listing.findings.is_empty() {
        Ok(())
    } else {
        Err(XtaskError::Findings(listing.findings))
    }
}

/// The row of the runtime pins for the platform this program was built
/// for; none on a platform without a row, and in a tree that has neither
/// the pins nor a fuzz package.
fn runtime_pin(root: &Path) -> Result<Option<fuzz::RuntimePin>, XtaskError> {
    let text = match std::fs::read_to_string(root.join(fuzz::PINS_FILE)) {
        Ok(text) => text,
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && !root.join(fuzz::MANIFEST_FILE).is_file() =>
        {
            return Ok(None);
        }
        Err(e) => return Err(environment(format!("{}: {e}", fuzz::PINS_FILE))),
    };
    let pins =
        fuzz::parse_pins(&text).map_err(|e| environment(format!("{}: {e}", fuzz::PINS_FILE)))?;
    Ok(Target::host().and_then(|host| fuzz::pin_for(&pins, host.triple()).cloned()))
}

/// The pinned archive must be installed: what is missing is named.
fn runtime_archive(pin: &fuzz::RuntimePin) -> Result<&Path, XtaskError> {
    let archive = Path::new(&pin.archive);
    if archive.is_file() {
        Ok(archive)
    } else {
        Err(environment(format!(
            "the pinned libFuzzer runtime archive {} is not there ({}:{}); it comes with {}",
            pin.archive,
            fuzz::PINS_FILE,
            pin.line,
            pin.runtime
        )))
    }
}

/// `TC002`: the pinned pair of compiler and libFuzzer runtime against the
/// compiler pin and the installed archive (phase plan E0, 6.9).
fn runtime_findings(root: &Path, stable: &pin::StablePin) -> Result<Vec<Finding>, XtaskError> {
    let Some(pin) = runtime_pin(root)? else {
        return Ok(Vec::new());
    };
    let (_, hash) = tree::file_hash(runtime_archive(&pin)?)?;
    Ok(fuzz::compare_runtime(&pin, stable, &hash))
}

/// A directory of a fuzz run, made if it is not there; `fresh` empties it.
fn fuzz_dir(path: &Path, fresh: bool) -> Result<String, XtaskError> {
    let error = |e: std::io::Error| environment(format!("{}: {e}", path.display()));
    if fresh && path.is_dir() {
        std::fs::remove_dir_all(path).map_err(error)?;
    }
    std::fs::create_dir_all(path).map_err(error)?;
    Ok(path.display().to_string())
}

/// What every fuzz run needs before it builds: the listing without
/// findings, the host's triple, the pinned runtime, and the directory
/// below the target directory where the runs build and keep their files.
struct FuzzSetup {
    listing: fuzz::Listing,
    triple: &'static str,
    pin: fuzz::RuntimePin,
    base: PathBuf,
}

fn fuzz_setup(root: &Path) -> Result<FuzzSetup, XtaskError> {
    let listing = fuzz_listing(root)?;
    if !listing.findings.is_empty() {
        return Err(XtaskError::Findings(listing.findings));
    }
    let triple = Target::host().map_or("this platform", Target::triple);
    let Some(pin) = runtime_pin(root)? else {
        return Err(environment(format!(
            "no libFuzzer runtime is pinned for {triple} ({})",
            fuzz::PINS_FILE
        )));
    };
    runtime_archive(&pin)?;
    let base = match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => root.join(dir),
        None => root.join("target"),
    }
    .join("fuzz");
    Ok(FuzzSetup {
        listing,
        triple,
        pin,
        base,
    })
}

/// Builds the programs of `names` in one build with the coverage flags of
/// the fuzz package against the pinned runtime.
fn fuzz_build(root: &Path, setup: &FuzzSetup, names: &[&str]) -> Result<(), XtaskError> {
    let programs = Programs::from_environment();
    let mut build = std::process::Command::new(&programs.cargo);
    build
        .args(fuzz::build_arguments(names, setup.triple))
        .current_dir(root)
        // Mutant: without this line the program is built into the common
        // target directory and the run below finds none in `base`; the
        // tests of the program notice that only where `base` holds no
        // earlier build of the target (shown in step A15 with
        // `target/fuzz` removed).
        .env("CARGO_TARGET_DIR", &setup.base)
        .env(
            "CARGO_ENCODED_RUSTFLAGS",
            fuzz::encoded_rustflags(&setup.listing.flags, &setup.pin),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    if let Some(path) = programs.search_path() {
        build.env("PATH", path);
    }
    let status = build
        .status()
        .map_err(|e| environment(format!("{}: {e}", programs.cargo.display())))?;
    if status.success() {
        Ok(())
    } else {
        Err(XtaskError::StepFailed(format!(
            "the build of the fuzz target{} {} ended with {status}",
            if names.len() == 1 { "" } else { "s" },
            names.join(", ")
        )))
    }
}

/// The program of a built target.
fn fuzz_program(setup: &FuzzSetup, name: &str) -> PathBuf {
    setup.base.join(setup.triple).join("release").join(name)
}

/// A started run of one target, whose standard error goes to its log.
struct FuzzChild {
    name: String,
    child: std::process::Child,
    log_file: PathBuf,
}

/// Starts the built target within `budget` and the limits of phase plan
/// E0, 4.7, with its own directories of artifacts and corpus.
fn fuzz_start(
    root: &Path,
    setup: &FuzzSetup,
    target: &fuzz::FuzzTarget,
    budget: fuzz::Budget,
) -> Result<FuzzChild, XtaskError> {
    let name = &target.name;
    let fresh = matches!(budget, fuzz::Budget::Runs(_));
    let artifacts = fuzz_dir(&setup.base.join("artifacts").join(name), false)?;
    let scratch = fuzz_dir(&setup.base.join("corpus").join(name), fresh)?;
    let logs = fuzz_dir(&setup.base.join("logs"), false)?;
    let committed = Path::new(&target.file)
        .parent()
        .map(|dir| root.join(dir).join("corpus").join(name))
        .filter(|dir| dir.is_dir())
        .map(|dir| dir.display().to_string());
    let log_file = Path::new(&logs).join(format!("{name}.log"));
    let log = std::fs::File::create(&log_file)
        .map_err(|e| environment(format!("{}: {e}", log_file.display())))?;
    let program = fuzz_program(setup, name);
    let child = std::process::Command::new(&program)
        .args(fuzz::run_arguments(
            budget,
            &format!("{artifacts}/"),
            &scratch,
            committed.as_deref(),
        ))
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .map_err(|e| environment(format!("{}: {e}", program.display())))?;
    Ok(FuzzChild {
        name: name.clone(),
        child,
        log_file,
    })
}

/// Waits for a started run and judges what libFuzzer wrote.
fn fuzz_finish(mut run: FuzzChild) -> Result<fuzz::Clean, XtaskError> {
    let status = run
        .child
        .wait()
        .map_err(|e| environment(format!("{}: {e}", run.name)))?;
    let log = std::fs::read(&run.log_file)
        .map_err(|e| environment(format!("{}: {e}", run.log_file.display())))?;
    fuzz::judge(&run.name, status.code(), &String::from_utf8_lossy(&log))
}

/// The line of a run that found nothing.
fn fuzz_report(name: &str, clean: &fuzz::Clean) {
    let peak = clean
        .peak_rss_mb
        .map_or_else(String::new, |mb| format!(", peak resident memory {mb} MiB"));
    println!(
        "fuzz {name}: {} executions in {} s, {} coverage counters{peak}, no finding",
        clean.runs, clean.seconds, clean.counters
    );
}

/// The listed target `name`, or a usage error that names the targets.
fn fuzz_target<'a>(setup: &'a FuzzSetup, name: &str) -> Result<&'a fuzz::FuzzTarget, XtaskError> {
    let targets = &setup.listing.targets;
    targets
        .iter()
        .find(|target| target.name == name)
        .ok_or_else(|| {
            let names: Vec<&str> = targets.iter().map(|t| t.name.as_str()).collect();
            XtaskError::Usage(format!(
                "no fuzz target \"{name}\"; the targets are {}",
                names.join(", ")
            ))
        })
}

/// `fuzz <target>`: builds the target, runs it and judges the run.
fn fuzz_run(root: &Path, name: &str, budget: fuzz::Budget) -> Result<(), XtaskError> {
    let setup = fuzz_setup(root)?;
    let target = fuzz_target(&setup, name)?;
    fuzz_build(root, &setup, &[name])?;
    let clean = fuzz_finish(fuzz_start(root, &setup, target, budget)?)?;
    fuzz_report(name, &clean);
    Ok(())
}

/// `fuzz --keep <target> <input>`: replays the input alone under the
/// limits of a run, with libFuzzer's own files written below the fuzz
/// directory; when the target fails on it, copies it into the target's
/// regressions and adds its corpus manifest line (docs/plan.md, section 6:
/// "every crash becomes a regression file"). The kept file makes the
/// replay test fail until the defect is fixed.
fn fuzz_keep(root: &Path, name: &str, input: &str) -> Result<(), XtaskError> {
    let setup = fuzz_setup(root)?;
    let target = fuzz_target(&setup, name)?;
    let bytes = std::fs::read(input).map_err(|e| environment(format!("{input}: {e}")))?;
    let file_name = Path::new(input)
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_default();
    let Some(kept) = fuzz::regression_path(target, file_name) else {
        return Err(XtaskError::Usage(format!(
            "the input {input} has no file name that can be kept"
        )));
    };
    fuzz_build(root, &setup, &[name])?;
    let artifacts = fuzz_dir(&setup.base.join("artifacts").join(name), false)?;
    let program = fuzz_program(&setup, name);
    let output = std::process::Command::new(&program)
        .arg(format!("-artifact_prefix={artifacts}/"))
        .args(fuzz::replay_arguments(input))
        .current_dir(&artifacts)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| environment(format!("{}: {e}", program.display())))?;
    if output.status.success() {
        return Err(XtaskError::StepFailed(format!(
            "the fuzz target {name} does not fail on {input}; nothing is kept"
        )));
    }
    let log = String::from_utf8_lossy(&output.stderr);
    let rule = match fuzz::judge(name, output.status.code(), &log) {
        Err(XtaskError::Findings(found)) => found
            .first()
            .map(|finding| finding.code)
            .unwrap_or_default(),
        Err(e) => return Err(e),
        Ok(_) => {
            return Err(environment(format!(
                "the replay of {input} by {name} ended with {} and reported no finding",
                output.status
            )));
        }
    };
    let hash = tree::text_hash(&bytes)?;
    let manifest_file = root.join(fuzz::CORPUS_FILE);
    let manifest_error =
        |e: &dyn std::fmt::Display| environment(format!("{}: {e}", fuzz::CORPUS_FILE));
    let manifest = std::fs::read_to_string(&manifest_file).map_err(|e| manifest_error(&e))?;
    let line = fuzz::kept_line(&kept, &hash, bytes.len(), target, rule);
    let updated = fuzz::insert_line(&manifest, &line).map_err(|e| manifest_error(&e))?;
    let destination = root.join(&kept);
    let write_error = |e: std::io::Error| environment(format!("{kept}: {e}"));
    if let Some(dir) = destination.parent() {
        std::fs::create_dir_all(dir).map_err(write_error)?;
    }
    std::fs::write(&destination, &bytes).map_err(write_error)?;
    if let Some(updated) = updated {
        std::fs::write(&manifest_file, updated).map_err(|e| manifest_error(&e))?;
    }
    println!(
        "fuzz --keep {name}: {rule} reproduced; kept as {kept} with its line in {}",
        fuzz::CORPUS_FILE
    );
    Ok(())
}

/// `fuzz --all`: every target but the demos, side by side, at most
/// [`fuzz::at_once`] at a time and in rounds beyond that (phase plan E0,
/// 6.9). Each timeout is replayed alone; one that does not recur is
/// reported and does not fail the run, since libFuzzer's limit counts wall
/// time and the targets share the machine.
fn fuzz_all(root: &Path, budget: fuzz::Budget) -> Result<(), XtaskError> {
    let setup = fuzz_setup(root)?;
    let targets = fuzz::side_by_side(&setup.listing.targets);
    let names: Vec<&str> = targets.iter().map(|t| t.name.as_str()).collect();
    if names.is_empty() {
        println!("fuzz --all: no target");
        return Ok(());
    }
    fuzz_build(root, &setup, &names)?;
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let mut findings = Vec::new();
    for round in targets.chunks(fuzz::at_once(cores)) {
        // Every started run is waited for before the first result counts,
        // so that no program outlives the round.
        let mut started = Vec::new();
        let mut failed = None;
        for target in round {
            match fuzz_start(root, &setup, target, budget) {
                Ok(run) => started.push(run),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        let results: Vec<(String, Result<fuzz::Clean, XtaskError>)> = started
            .into_iter()
            .map(|run| (run.name.clone(), fuzz_finish(run)))
            .collect();
        if let Some(e) = failed {
            return Err(e);
        }
        for (name, result) in results {
            match result {
                Ok(clean) => fuzz_report(&name, &clean),
                Err(XtaskError::Findings(found)) => {
                    for finding in found {
                        if finding.code != "FZ004" {
                            findings.push(finding);
                        } else if fuzz_timeout_recurs(&setup, &name, &finding)? {
                            println!("fuzz {name}: timeout confirmed when replayed alone");
                            findings.push(finding);
                        } else {
                            println!(
                                "fuzz {name}: timeout not confirmed when replayed alone ({}); \
                                 the run stopped there",
                                finding.location
                            );
                        }
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
    if findings.is_empty() {
        Ok(())
    } else {
        Err(XtaskError::Findings(findings))
    }
}

/// Replays the input of a timeout alone under the same limits; a finding
/// without a reproducer counts as confirmed.
fn fuzz_timeout_recurs(
    setup: &FuzzSetup,
    name: &str,
    finding: &Finding,
) -> Result<bool, XtaskError> {
    let Some(input) = finding.location.strip_suffix(":1") else {
        return Ok(true);
    };
    if !Path::new(input).is_file() {
        return Ok(true);
    }
    let program = fuzz_program(setup, name);
    let output = std::process::Command::new(&program)
        .args(fuzz::replay_arguments(input))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| environment(format!("{}: {e}", program.display())))?;
    Ok(fuzz::timeout_recurs(&String::from_utf8_lossy(
        &output.stderr,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invocation(words: &[&str]) -> cli::Invocation {
        let words: Vec<String> = words.iter().map(|word| (*word).to_string()).collect();
        cli::parse_invocation(&words).unwrap()
    }

    // spec: none - phase plan E0, 4.8: the load generator "is a child
    // process started by `xtask`"; as built in A12: it reads no tree, and
    // does its work where the tree cannot be found. Every other command
    // fails there with the error of the search.
    #[test]
    fn the_load_generators_process_needs_no_tree() {
        let lost = |_: Option<&str>| Err(environment("no tree".to_string()));
        assert_eq!(root_for(&invocation(&["load-child"]), lost), Ok(None));
        assert_eq!(
            root_for(&invocation(&["repo"]), lost),
            Err(environment("no tree".to_string()))
        );
        let found = |given: Option<&str>| Ok(PathBuf::from(given.unwrap_or("built-in")));
        assert_eq!(
            root_for(&invocation(&["--root", "x", "repo"]), found),
            Ok(Some(PathBuf::from("x")))
        );
        assert_eq!(
            root_for(&invocation(&["handoff"]), found),
            Ok(Some(PathBuf::from("built-in")))
        );
    }

    // spec: none - phase plan E0, 4.8, as built in A12: "`xtask handoff`
    // fails with an environment error (exit 2) when the simulator found
    // nothing and a slot of the load generator carried no load". What the
    // simulator found stands whatever the load was.
    #[test]
    fn a_hand_off_test_without_its_load_is_an_environment_error() {
        let whole = Carried::default();
        let early = Carried {
            early: 2,
            unstartable: 0,
            first: Some("a process of slot 0 ended before its work: x".to_string()),
        };
        let unstartable = Carried {
            early: 0,
            unstartable: 1,
            first: None,
        };
        assert_eq!(handoff_result(Some(0), "0", &whole), Ok(()));
        assert_eq!(
            handoff_result(Some(0), "0", &early),
            Err(environment(
                "the hand-off test did not run under its load: 2 of the load generator's \
                 processes ended before their work, 0 could not be started (a process of slot 0 \
                 ended before its work: x)"
                    .to_string()
            ))
        );
        assert_eq!(
            handoff_result(Some(0), "0", &unstartable),
            Err(environment(
                "the hand-off test did not run under its load: 0 of the load generator's \
                 processes ended before their work, 1 could not be started (no more is known)"
                    .to_string()
            ))
        );
        let found = XtaskError::StepFailed("the hand-off test found something".to_string());
        assert_eq!(handoff_result(Some(1), "1", &whole), Err(found.clone()));
        assert_eq!(handoff_result(Some(1), "1", &early), Err(found));
        for code in [Some(2), Some(101), None] {
            let error = handoff_result(code, "something else", &whole);
            let expected = environment("the simulator ended with something else".to_string());
            assert_eq!(error, Err(expected), "{code:?}");
        }
    }
}
