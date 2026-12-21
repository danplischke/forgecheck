//! Running a tier and recording the result. Phase plan E0, 2.1, "Tiers are
//! data".
//!
//! The report holds root, host, target, tier, toolchain, head, tree hash,
//! result, and per step the command, exit code, duration and the SHA-256 of
//! its output.

use crate::error::XtaskError;
use crate::tiers::{Internal, Line, Step, TIERS_FILE, Target, Tier, Tiers};
use testkit::json::{self, Document, Value};

/// What running one step gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepOutcome {
    /// The exit code; a step killed by a signal is reported as -1.
    pub exit_code: i32,
    /// Wall time in milliseconds, measured by the runner.
    pub duration_ms: u64,
    /// Everything the step wrote to standard output and standard error, in
    /// the order it arrived.
    pub output: Vec<u8>,
}

/// Why a step could not be run at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// A program the step needs does not exist; the name is given.
    Missing(String),
    /// Anything else that kept the step from running.
    Other(String),
}

/// Runs steps. The real one starts processes; tests script the outcomes.
pub trait Runner {
    /// Runs the step of one tier line to its end.
    fn run(&mut self, line: &Line) -> Result<StepOutcome, RunError>;
}

/// One step as the report shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepReport {
    /// The command line.
    pub command: String,
    /// Its exit code.
    pub exit_code: i32,
    /// Its wall time in milliseconds.
    pub duration_ms: u64,
    /// The SHA-256 of its output, in hexadecimal.
    pub output_sha256: String,
}

/// The record of one run of a tier: `target/gate/<target>-<tier>.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateReport {
    /// The tree the tier ran on, as an absolute path in the file system
    /// `xtask` ran in: the repository (`/work` in the container), or the
    /// value of `--root`. A report is evidence for this tree and no other.
    pub root: String,
    /// The triple `xtask` itself was built for.
    pub host: String,
    /// The triple the tier ran for.
    pub target: String,
    /// The tier's name.
    pub tier: String,
    /// The pinned toolchain release.
    pub toolchain: String,
    /// The commit `git rev-parse HEAD` prints on the host.
    pub head: String,
    /// The tree hash, taken before the first step.
    pub tree_hash: String,
    /// True when every step ran and exited 0.
    pub pass: bool,
    /// The steps that ran, in order.
    pub steps: Vec<StepReport>,
}

impl GateReport {
    /// The report's file name below `target/gate/`.
    pub fn file_name(&self) -> String {
        report_file_name(&self.target, &self.tier)
    }

    /// The report as JSON text, ending in a newline.
    pub fn to_json(&self) -> String {
        let mut text = String::from("{\n");
        for (key, value) in [
            ("root", self.root.as_str()),
            ("host", self.host.as_str()),
            ("target", self.target.as_str()),
            ("tier", self.tier.as_str()),
            ("toolchain", self.toolchain.as_str()),
            ("head", self.head.as_str()),
            ("tree_hash", self.tree_hash.as_str()),
            ("result", if self.pass { "pass" } else { "fail" }),
        ] {
            text.push_str(&format!("  \"{key}\": {},\n", json_string(value)));
        }
        text.push_str("  \"steps\": [");
        for (index, step) in self.steps.iter().enumerate() {
            text.push_str(if index == 0 { "\n" } else { ",\n" });
            text.push_str(&format!(
                "    {{\"command\": {}, \"exit_code\": {}, \"duration_ms\": {}, \"output_sha256\": {}}}",
                json_string(&step.command),
                step.exit_code,
                step.duration_ms,
                json_string(&step.output_sha256)
            ));
        }
        text.push_str(if self.steps.is_empty() {
            "]\n}\n"
        } else {
            "\n  ]\n}\n"
        });
        text
    }
}

/// The name of the report of `tier` on `target` below `target/gate/`.
pub fn report_file_name(target: &str, tier: &str) -> String {
    format!("{target}-{tier}.json")
}

/// What other checks read from a gate report (`NT001`, `PH004`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportFacts {
    /// The member `head`.
    pub head: String,
    /// The member `tree_hash`.
    pub tree_hash: String,
    /// True when the member `result` is `pass`, false when it is `fail`.
    pub pass: bool,
}

impl ReportFacts {
    /// Reads the three members from the text of a report. A text that is
    /// not one JSON object with unique names, or in which a member is
    /// missing, not a string, or `result` is neither `pass` nor `fail`, is
    /// an error that says which.
    pub fn parse(text: &[u8]) -> Result<ReportFacts, String> {
        let value = json::parse(text).map_err(|error| format!("not JSON: {error:?}"))?;
        let document = Document::strict(value).map_err(|error| format!("not JSON: {error:?}"))?;
        let member = |name: &str| match document.get(name).map(|node| node.value()) {
            Some(Value::String(text)) => Ok(text.to_string()),
            Some(_) => Err(format!("the member {name:?} is not a string")),
            None => Err(format!("no member {name:?}")),
        };
        let pass = match member("result")?.as_str() {
            "pass" => true,
            "fail" => false,
            other => return Err(format!("the member \"result\" is {other:?}")),
        };
        Ok(ReportFacts {
            head: member("head")?,
            tree_hash: member("tree_hash")?,
            pass,
        })
    }
}

/// A JSON string (RFC 8259, section 7): `"` and `\\` escaped with a
/// backslash, control characters as `\\u00XX`.
pub(crate) fn json_string(value: &str) -> String {
    let mut text = String::from('"');
    for character in value.chars() {
        match character {
            '"' => text.push_str("\\\""),
            '\\' => text.push_str("\\\\"),
            c if u32::from(c) < 0x20 => text.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => text.push(c),
        }
    }
    text.push('"');
    text
}

/// A finished run: the report, and the error to exit with when it did not
/// pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateRun {
    /// What happened; always written, also for a failed run.
    pub report: GateReport,
    /// `None` for a pass. A step that exited non-zero gives exit code 1; a
    /// step that could not run gives exit code 2 and ends the run.
    pub error: Option<XtaskError>,
}

/// The fixed facts of a run that the steps do not produce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunContext {
    /// The tree the tier runs on, as an absolute path.
    pub root: String,
    /// The triple `xtask` was built for.
    pub host: String,
    /// The pinned toolchain release.
    pub toolchain: String,
    /// The host's `HEAD` commit.
    pub head: String,
    /// The tree hash before the first step.
    pub tree_hash: String,
}

/// The lines a run of `tier` on `target` runs: those of the tiers it
/// contains (`commit` ⊃ `fast`, `nightly` ⊃ `commit`; the oracle tier only
/// itself), in that order and in file order, without `nightly-age` above
/// the commit tier, and without a line whose step a later contained tier
/// lists again. A tier without lines there cannot run: that is an
/// environment error, never a run that passes with nothing done.
pub fn tier_steps(tiers: &Tiers, tier: Tier, target: Target) -> Result<Vec<&Line>, XtaskError> {
    let contained: &[Tier] = match tier {
        Tier::Fast => &[Tier::Fast],
        Tier::Commit => &[Tier::Fast, Tier::Commit],
        Tier::Nightly => &[Tier::Fast, Tier::Commit, Tier::Nightly],
        Tier::Oracle => &[Tier::Oracle],
    };
    let all: Vec<&Line> = contained
        .iter()
        .flat_map(|t| tiers.steps(*t, target))
        .collect();
    let lines: Vec<&Line> = all
        .iter()
        .enumerate()
        .filter(|(i, line)| {
            let age = line.step == Step::Xtask(Internal::NightlyAge) && tier == Tier::Nightly;
            let listed_later = all
                .get(i + 1..)
                .is_some_and(|later| later.iter().any(|later| later.step == line.step));
            !age && !listed_later
        })
        .map(|(_, line)| *line)
        .collect();
    if lines.is_empty() {
        return Err(XtaskError::Environment(format!(
            "{TIERS_FILE} lists no step of the tier {} for {}",
            tier.name(),
            target.triple()
        )));
    }
    Ok(lines)
}

/// True when a line of `output` begins with `SKIPPED`.
fn prints_skipped(output: &[u8]) -> bool {
    output
        .split(|byte| *byte == b'\n')
        .any(|line| line.starts_with(b"SKIPPED"))
}

/// Runs the lines of a tier in order. A step that exits non-zero does not
/// stop the run, so one run shows everything that is red; a step that
/// cannot run at all stops it. A step whose output has a line beginning
/// `SKIPPED` fails the tier whatever its exit code.
pub fn run_tier(
    lines: &[&Line],
    tier: Tier,
    target: Target,
    context: &RunContext,
    runner: &mut dyn Runner,
) -> GateRun {
    let mut steps = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    let mut error = None;
    for line in lines {
        let command = line.step.command();
        let outcome = runner.run(line).and_then(|outcome| {
            let hash = crate::tree::text_hash(&outcome.output).map_err(|error| {
                RunError::Other(format!("the output cannot be hashed: {error}"))
            })?;
            Ok((outcome, hash))
        });
        match outcome {
            Ok((outcome, output_sha256)) => {
                if outcome.exit_code != 0 {
                    failed.push(format!("`{command}` exited with {}", outcome.exit_code));
                }
                if prints_skipped(&outcome.output) {
                    failed.push(format!("`{command}` printed a line beginning SKIPPED"));
                }
                steps.push(StepReport {
                    command,
                    exit_code: outcome.exit_code,
                    duration_ms: outcome.duration_ms,
                    output_sha256,
                });
            }
            Err(RunError::Missing(name)) => {
                error = Some(XtaskError::Environment(format!(
                    "the step `{command}` needs `{name}`, which is missing"
                )));
                break;
            }
            Err(RunError::Other(text)) => {
                error = Some(XtaskError::Environment(format!(
                    "the step `{command}` could not run: {text}"
                )));
                break;
            }
        }
    }
    if error.is_none() && !failed.is_empty() {
        error = Some(XtaskError::StepFailed(failed.join("; ")));
    }
    GateRun {
        report: GateReport {
            root: context.root.clone(),
            host: context.host.clone(),
            target: target.triple().to_string(),
            tier: tier.name().to_string(),
            toolchain: context.toolchain.clone(),
            head: context.head.clone(),
            tree_hash: context.tree_hash.clone(),
            pass: error.is_none(),
            steps,
        },
        error,
    }
}

/// The `head` of the report: the value `xtask linux` passed in (the
/// container has no `git`), otherwise what `git rev-parse HEAD` prints.
/// Either must be a full commit id of 40 hexadecimal digits.
pub fn resolve_head(
    passed_in: Option<&str>,
    git: impl FnOnce() -> Result<String, String>,
) -> Result<String, XtaskError> {
    let head = match passed_in {
        Some(value) => value.trim().to_string(),
        None => git()
            .map_err(|text| {
                XtaskError::Environment(format!("`git rev-parse HEAD` failed: {text}"))
            })?
            .trim()
            .to_string(),
    };
    if head.len() != 40 || !head.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(XtaskError::Environment(format!(
            "the head commit must be 40 hexadecimal digits, not {head:?}"
        )));
    }
    Ok(head)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiers::Tiers;

    /// Scripted outcomes, one per step in order; records what was run.
    struct Script {
        outcomes: Vec<Result<StepOutcome, RunError>>,
        ran: Vec<String>,
    }

    impl Script {
        fn exit_codes(codes: &[i32]) -> Script {
            Script {
                outcomes: codes
                    .iter()
                    .map(|&exit_code| {
                        Ok(StepOutcome {
                            exit_code,
                            duration_ms: 7,
                            output: b"abc".to_vec(),
                        })
                    })
                    .collect(),
                ran: Vec::new(),
            }
        }
    }

    impl Runner for Script {
        fn run(&mut self, line: &Line) -> Result<StepOutcome, RunError> {
            self.ran.push(line.step.command());
            self.outcomes.remove(0)
        }
    }

    const TREE: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    /// SHA-256 of "abc": FIPS 180-4 example, NIST "SHA-256" example
    /// computations, one-block message.
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn context() -> RunContext {
        RunContext {
            root: "/work".to_string(),
            host: "aarch64-apple-darwin".to_string(),
            toolchain: "1.100.1".to_string(),
            head: "0123456789abcdef0123456789abcdef01234567".to_string(),
            tree_hash: TREE.to_string(),
        }
    }

    fn real() -> Tiers {
        let text = std::fs::read_to_string(format!(
            "{}/{}",
            crate::fixture_root(),
            crate::tiers::TIERS_FILE
        ))
        .unwrap();
        Tiers::parse(&text).unwrap()
    }

    fn tiers(commands: &[&str]) -> Tiers {
        let mut text = format!("{}\n", crate::tiers::TIERS_HEADER);
        for command in commands {
            text.push_str(&format!("fast\taarch64-apple-darwin\t-\t{command}\n"));
        }
        Tiers::parse(&text).unwrap()
    }

    /// The number of fast-tier steps per target, counted by hand from the
    /// table of phase plan E0, 2.1: H has toolchain, fmt, process, repo, six
    /// clippy runs and test, since step A9 `arlington-gen check` and
    /// `spec-coverage check`, since step A10 `lint-unsafe`, and since step
    /// A13 `lint-os`; the others
    /// have toolchain and test. Since step A12 each of the four also has
    /// the simulator's commit seeds and its replay of seed 1. Since step
    /// A18 H also has `provenance-scan check`, and since step A19 `demos`
    /// and `deps`, and since phase E1 step S3 `lint-keys` and `arlington-gen
    /// accessors --check`.
    fn step_count(target: Target) -> usize {
        match target {
            // 13 since the speed-ups after step A18: the six clippy runs are
            // one; 15 since step A19 (`demos`, `deps`); 17 since phase E1
            // step S3 (`lint-keys`, `arlington-gen accessors --check`).
            Target::H => 17,
            Target::R | Target::La | Target::Lx => 4,
        }
    }

    // spec: rules:tdd:32 plan:intro:1
    // CLAUDE.md, "Test-driven development": "Until a CI host exists, 'CI' in
    // these rules means the local gate"; docs/plan.md, introduction: "Until
    // a CI host exists, 'CI' in this plan means the local gate". The gate's
    // report names host, target and tier, and lists exactly the lines
    // `tiers.tsv` has for the tier on that target, in file order (phase plan
    // E0, 2.1). The run on a fixture workspace is
    // `tests/fixture.rs::gate_report_names_target_and_tier`.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn gate_report_names_target_and_tier() {
        let tiers = real();
        for (target, triple, file_name) in [
            (
                Target::H,
                "aarch64-apple-darwin",
                "aarch64-apple-darwin-fast.json",
            ),
            (
                Target::R,
                "x86_64-apple-darwin",
                "x86_64-apple-darwin-fast.json",
            ),
            (
                Target::La,
                "aarch64-unknown-linux-gnu",
                "aarch64-unknown-linux-gnu-fast.json",
            ),
            (
                Target::Lx,
                "x86_64-unknown-linux-gnu",
                "x86_64-unknown-linux-gnu-fast.json",
            ),
        ] {
            let lines = tier_steps(&tiers, Tier::Fast, target).unwrap();
            assert_eq!(lines.len(), step_count(target));
            let commands: Vec<String> = lines.iter().map(|l| l.step.command()).collect();
            let mut script = Script::exit_codes(&vec![0; lines.len()]);
            let run = run_tier(&lines, Tier::Fast, target, &context(), &mut script);
            assert_eq!(run.error, None);
            assert_eq!(run.report.root, "/work");
            assert_eq!(run.report.host, "aarch64-apple-darwin");
            assert_eq!(run.report.target, triple);
            assert_eq!(run.report.tier, "fast");
            assert_eq!(run.report.toolchain, "1.100.1");
            assert_eq!(run.report.head, "0123456789abcdef0123456789abcdef01234567");
            assert_eq!(run.report.tree_hash, TREE);
            assert!(run.report.pass);
            assert_eq!(run.report.file_name(), file_name);
            let listed: Vec<String> = run.report.steps.iter().map(|s| s.command.clone()).collect();
            assert_eq!(listed, commands);
            assert_eq!(script.ran, commands);
            assert!(
                run.report
                    .steps
                    .iter()
                    .all(|s| s.exit_code == 0 && s.duration_ms == 7 && s.output_sha256 == ABC)
            );
        }
    }

    // spec: plan:4:30
    // docs/plan.md, section 4, row E0: "Workspace, CI, the dependency
    // allow-list ..."; CI is the gate `cargo xtask check` (U1), and a gate
    // that has a red step must not exit 0. Each step fails in turn, on each
    // target; the good twin is the run in which none does.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn gate_exit_code_is_nonzero_when_any_step_fails() {
        let tiers = real();
        for target in Target::ALL {
            let lines = tier_steps(&tiers, Tier::Fast, target).unwrap();
            let count = step_count(target);
            let mut all_pass = Script::exit_codes(&vec![0; count]);
            let good = run_tier(&lines, Tier::Fast, target, &context(), &mut all_pass);
            assert_eq!(good.error, None);
            assert!(good.report.pass);

            for failing in 0..count {
                let mut codes = vec![0; count];
                codes[failing] = 101;
                let mut script = Script::exit_codes(&codes);
                let run = run_tier(&lines, Tier::Fast, target, &context(), &mut script);
                let error = run.error.expect("a failed step must give an error");
                assert_eq!(error.exit_code(), 1, "{target:?} step {failing}");
                assert!(!run.report.pass);
                // The run goes on, so the report shows every step.
                assert_eq!(run.report.steps.len(), count);
                assert_eq!(run.report.steps[failing].exit_code, 101);
                assert!(
                    error
                        .to_string()
                        .contains(&run.report.steps[failing].command),
                    "{error}"
                );
            }
        }
    }

    // spec: none - phase plan E0, 2.1: "A step listed for a target whose
    // program, toolchain or file is missing fails with exit 2 and the name
    // of what is missing."
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn gate_exits_2_and_names_a_missing_program() {
        let tiers = real();
        let lines = tier_steps(&tiers, Tier::Fast, Target::H).unwrap();
        let mut script = Script::exit_codes(&[0, 0]);
        script
            .outcomes
            .push(Err(RunError::Missing("cargo-clippy".to_string())));
        let run = run_tier(&lines, Tier::Fast, Target::H, &context(), &mut script);
        let error = run
            .error
            .expect("a step that cannot run must give an error");
        assert_eq!(error.exit_code(), 2);
        assert!(error.to_string().contains("cargo-clippy"), "{error}");
        assert!(!run.report.pass);
        assert_eq!(run.report.steps.len(), 2);
        assert_eq!(script.ran.len(), 3);

        // A red step before the missing program does not turn exit 2 into 1.
        let lines = tier_steps(&tiers, Tier::Fast, Target::La).unwrap();
        let mut script = Script::exit_codes(&[1]);
        script
            .outcomes
            .push(Err(RunError::Other("no permission".to_string())));
        let run = run_tier(&lines, Tier::Fast, Target::La, &context(), &mut script);
        let error = run.error.expect("error");
        assert_eq!(error.exit_code(), 2);
        assert!(error.to_string().contains("no permission"), "{error}");
    }

    // spec: none - phase plan E0, 2.1: "no step prints `SKIPPED`; a line
    // beginning `SKIPPED` in any output fails the tier (kept as a second
    // line of defence)". The step exits 0 and the tier still fails, with
    // exit code 1 and the step's command; text that merely contains the
    // word does not.
    #[test]
    fn line_beginning_skipped_in_a_steps_output_fails_the_tier() {
        let tiers = tiers(&["one", "two", "three"]);
        let lines = tier_steps(&tiers, Tier::Fast, Target::H).unwrap();
        for (output, fails) in [
            (&b"SKIPPED"[..], true),
            (b"SKIPPED: no valgrind\n", true),
            (b"building\nSKIPPED miri (not installed)\ndone\n", true),
            (b"ok\r\nSKIPPEDX\r\n", true),
            (b"\xff\xfe\nSKIPPED\n", true),
            (b"", false),
            (b"test skipped_things ... ok\n", false),
            (b" SKIPPED\n", false),
            (b"not SKIPPED\n", false),
            (b"skipped\nSkipped\n", false),
        ] {
            let mut script = Script::exit_codes(&[0, 0, 0]);
            if let Some(Ok(outcome)) = script.outcomes.get_mut(1) {
                outcome.output = output.to_vec();
            }
            let run = run_tier(&lines, Tier::Fast, Target::H, &context(), &mut script);
            assert_eq!(run.report.steps.len(), 3);
            assert_eq!(run.report.steps[1].exit_code, 0);
            assert_eq!(run.report.pass, !fails, "{output:?}");
            match run.error {
                None => assert!(!fails, "{output:?}"),
                Some(error) => {
                    assert!(fails, "{output:?}");
                    assert_eq!(error.exit_code(), 1);
                    assert!(
                        error.to_string().contains("`two`")
                            && error.to_string().contains("SKIPPED"),
                        "{error}"
                    );
                }
            }
        }
    }

    // spec: none - phase plan E0, 2.1: the report holds per step "the
    // command, exit code, duration and SHA-256 of its output". The values
    // are the NIST example digests of "" and "abc".
    #[test]
    fn report_holds_the_sha_256_of_each_steps_output() {
        let tiers = tiers(&["one", "two"]);
        let lines = tier_steps(&tiers, Tier::Fast, Target::H).unwrap();
        let mut script = Script::exit_codes(&[0, 3]);
        if let Some(Ok(outcome)) = script.outcomes.get_mut(0) {
            outcome.output = Vec::new();
        }
        let run = run_tier(&lines, Tier::Fast, Target::H, &context(), &mut script);
        assert_eq!(run.report.steps[0].output_sha256, TREE);
        assert_eq!(run.report.steps[1].output_sha256, ABC);
    }

    // spec: none - phase plan E0, section 2: "a gate never exits 0 when it
    // could not run"; 2.1: "A tier on a target is exactly the lines listed
    // for it". A tier without lines for the target has nothing to pass, so
    // asking for it is an environment error that names tier, target and
    // file, not an empty run that passes.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn tier_without_lines_for_the_target_is_an_environment_error() {
        let tiers = tiers(&["one"]);
        assert_eq!(tier_steps(&tiers, Tier::Fast, Target::H).unwrap().len(), 1);
        for (tier, target) in [
            (Tier::Oracle, Target::H),
            (Tier::Fast, Target::R),
            (Tier::Nightly, Target::Lx),
        ] {
            let error = tier_steps(&tiers, tier, target).unwrap_err();
            assert_eq!(error.exit_code(), 2);
            let text = error.to_string();
            assert!(
                text.contains(tier.name())
                    && text.contains(target.triple())
                    && text.contains("tools/xtask/tiers.tsv"),
                "{text}"
            );
        }
        // Since step A19 every tier but the oracle tier of E0b runs on
        // every target of the repository's file.
        for tier in [Tier::Fast, Tier::Commit, Tier::Nightly] {
            for target in Target::ALL {
                assert!(
                    tier_steps(&real(), tier, target).is_ok(),
                    "{tier:?} {target:?}"
                );
            }
        }
    }

    // spec: none - phase plan E0, 2.1: "A tier contains the tiers before
    // it (`commit` ⊃ `fast`, `nightly` ⊃ `commit`) on the same target, with
    // the one exception of NT001", whose row says "The one step the
    // nightly tier does not inherit". A step that a later tier lists again
    // (the tests at 20,000 property cases) runs once, from the later line;
    // the oracle tier of E0b holds only its own lines.
    #[test]
    fn a_tier_holds_the_tiers_before_it_except_the_nightly_age() {
        let text = format!(
            "{}\n{}",
            crate::tiers::TIERS_HEADER,
            [
                "fast\taarch64-apple-darwin\t-\txtask toolchain",
                "fast\taarch64-apple-darwin\tcommit\tcargo test --workspace --locked --offline",
                "commit\taarch64-apple-darwin\t-\txtask nightly-age",
                "commit\taarch64-apple-darwin\t-\txtask deps",
                "nightly\taarch64-apple-darwin\tnightly\tcargo test --workspace --locked --offline",
                "nightly\taarch64-apple-darwin\t-\txtask each-commit",
                "oracle\taarch64-apple-darwin\t-\txtask repo",
                "fast\tx86_64-apple-darwin\t-\txtask toolchain",
                "",
            ]
            .join("\n")
        );
        let tiers = Tiers::parse(&text).unwrap();
        let lines = |tier, target| -> Vec<usize> {
            tier_steps(&tiers, tier, target)
                .unwrap()
                .iter()
                .map(|line| line.line)
                .collect()
        };
        assert_eq!(lines(Tier::Fast, Target::H), [2, 3]);
        assert_eq!(lines(Tier::Commit, Target::H), [2, 3, 4, 5]);
        assert_eq!(lines(Tier::Nightly, Target::H), [2, 5, 6, 7]);
        assert_eq!(lines(Tier::Oracle, Target::H), [8]);
        assert_eq!(lines(Tier::Commit, Target::R), [9]);
        assert_eq!(lines(Tier::Nightly, Target::R), [9]);
        assert!(tier_steps(&tiers, Tier::Commit, Target::La).is_err());
    }

    // spec: rules:tdd:41 rules:tdd:4
    // CLAUDE.md, "Test-driven development": "Before reporting any work as
    // done, run and pass:" `cargo fmt --check`, `cargo clippy --workspace
    // --all-targets -- -D warnings`, `cargo test --workspace`, `cargo xtask
    // deps`, "plus the benchmarks of every crate the change touched", and
    // "`cargo xtask check --tier commit` runs these and every other gate."
    // The commit tier on the host, as `check` runs it from the repository's
    // file, holds each of the five, and every line of the fast and the
    // commit tier for the host (each gate the file lists for it).
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn the_commit_tier_runs_the_steps_before_reporting_and_every_other_gate() {
        let tiers = real();
        let run: Vec<String> = tier_steps(&tiers, Tier::Commit, Target::H)
            .unwrap()
            .iter()
            .map(|line| line.step.command())
            .collect();
        let has = |wanted: &dyn Fn(&str) -> bool| run.iter().any(|command| wanted(command));
        assert!(has(&|c| c == "cargo fmt --check"), "{run:?}");
        assert!(
            has(
                &|c| c.starts_with("cargo clippy --workspace --all-targets ")
                    && c.ends_with(" -- -D warnings")
            ),
            "{run:?}"
        );
        assert!(
            has(&|c| c == "cargo test --workspace --locked --offline"),
            "{run:?}"
        );
        assert!(has(&|c| c == "xtask deps"), "{run:?}");
        assert!(
            has(&|c| c == "cargo run --locked --offline -p xtask -- bench --compare"),
            "{run:?}"
        );
        for tier in [Tier::Fast, Tier::Commit] {
            for line in tiers.steps(tier, Target::H) {
                assert!(
                    run.contains(&line.step.command()),
                    "{:?} {}",
                    tier,
                    line.step.command()
                );
            }
        }
    }

    // spec: none - phase plan E0, 2.1: the report holds "target triple,
    // tier, toolchain, tree hash, `head` ..., `result` (`pass` or `fail`),
    // and per step the command, exit code, duration and SHA-256 of its
    // output". The text is written out by hand; string escapes are those of
    // RFC 8259, section 7. The first key is the tree the tier ran on, so
    // that a run with `--root` on another tree cannot be read as a result
    // for the repository.
    #[test]
    fn gate_report_json_is_exactly_this_text() {
        let report = GateReport {
            root: "/Users/a \"b\"/repo".to_string(),
            host: "aarch64-apple-darwin".to_string(),
            target: "x86_64-apple-darwin".to_string(),
            tier: "fast".to_string(),
            toolchain: "1.100.1".to_string(),
            head: "0123456789abcdef0123456789abcdef01234567".to_string(),
            tree_hash: TREE.to_string(),
            pass: false,
            steps: vec![
                StepReport {
                    command: "xtask toolchain".to_string(),
                    exit_code: 0,
                    duration_ms: 12,
                    output_sha256: TREE.to_string(),
                },
                StepReport {
                    command: "say \"a\\b\"\n\tend\u{1}".to_string(),
                    exit_code: -1,
                    duration_ms: 3400,
                    output_sha256: ABC.to_string(),
                },
            ],
        };
        let expected = concat!(
            "{\n",
            "  \"root\": \"/Users/a \\\"b\\\"/repo\",\n",
            "  \"host\": \"aarch64-apple-darwin\",\n",
            "  \"target\": \"x86_64-apple-darwin\",\n",
            "  \"tier\": \"fast\",\n",
            "  \"toolchain\": \"1.100.1\",\n",
            "  \"head\": \"0123456789abcdef0123456789abcdef01234567\",\n",
            "  \"tree_hash\": \"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\",\n",
            "  \"result\": \"fail\",\n",
            "  \"steps\": [\n",
            "    {\"command\": \"xtask toolchain\", \"exit_code\": 0, \"duration_ms\": 12, \"output_sha256\": \"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\"},\n",
            "    {\"command\": \"say \\\"a\\\\b\\\"\\u000a\\u0009end\\u0001\", \"exit_code\": -1, \"duration_ms\": 3400, \"output_sha256\": \"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\"}\n",
            "  ]\n",
            "}\n",
        );
        assert_eq!(report.to_json(), expected);
        // What is written is read back by the checks that cite a report.
        let read = ReportFacts::parse(expected.as_bytes()).unwrap();
        assert_eq!(read.head, "0123456789abcdef0123456789abcdef01234567");
        assert_eq!(read.tree_hash, TREE);
        assert!(!read.pass);

        let empty = GateReport {
            pass: true,
            steps: Vec::new(),
            ..report
        };
        assert!(
            empty
                .to_json()
                .contains("  \"result\": \"pass\",\n  \"steps\": []\n}\n"),
            "{}",
            empty.to_json()
        );
        assert!(ReportFacts::parse(empty.to_json().as_bytes()).unwrap().pass);
    }

    // spec: none - phase plan E0, 2.1, NT001 case (b) and PH004: a gate
    // report that is "unreadable" counts as absent; reading one never
    // guesses. Each text lacks a member, has one of another type or value,
    // or is not JSON.
    #[test]
    fn gate_report_that_cannot_be_read_gives_no_facts() {
        let good = r#"{"head": "h", "tree_hash": "t", "result": "pass"}"#;
        let facts = ReportFacts::parse(good.as_bytes()).unwrap();
        assert_eq!(
            (facts.head.as_str(), facts.tree_hash.as_str(), facts.pass),
            ("h", "t", true)
        );
        for bad in [
            "",
            "{",
            "[]",
            r#"{"head": "h", "tree_hash": "t"}"#,
            r#"{"head": "h", "result": "pass"}"#,
            r#"{"tree_hash": "t", "result": "pass"}"#,
            r#"{"head": 1, "tree_hash": "t", "result": "pass"}"#,
            r#"{"head": "h", "tree_hash": "t", "result": "passed"}"#,
            r#"{"head": "h", "tree_hash": "t", "result": true}"#,
            r#"{"head": "h", "head": "i", "tree_hash": "t", "result": "pass"}"#,
        ] {
            assert!(ReportFacts::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    // spec: none - phase plan E0, 2.1: "`head` (the commit `git rev-parse
    // HEAD` prints on the host; in the container, which has no `git`, the
    // value `xtask linux` passes in)".
    #[test]
    fn head_is_the_passed_in_value_or_what_git_prints() {
        let a = "0123456789abcdef0123456789abcdef01234567";
        let b = "89abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(resolve_head(Some(a), || Ok(format!("{b}\n"))).unwrap(), a);
        assert_eq!(resolve_head(None, || Ok(format!("{b}\n"))).unwrap(), b);
        // The passed-in value wins without `git` being asked.
        assert_eq!(
            resolve_head(Some(a), || Err("git must not run".to_string())).unwrap(),
            a
        );
    }

    // spec: none - phase plan E0, section 2: "a gate never exits 0 when it
    // could not run"; a report without a real commit id would be cited by
    // nothing.
    #[test]
    fn head_that_is_not_a_commit_id_is_an_environment_error() {
        for bad in [
            "",
            "HEAD",
            "0123456",
            "0123456789ABCDEF0123456789ABCDEF01234567",
            "0123456789abcdef0123456789abcdef012345678",
        ] {
            let error = resolve_head(Some(bad), || Ok(String::new())).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{bad:?}");
            let error = resolve_head(None, || Ok(format!("{bad}\n"))).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{bad:?}");
        }
        let error = resolve_head(None, || Err("git: not found".to_string())).unwrap_err();
        assert_eq!(error.exit_code(), 2);
        assert!(error.to_string().contains("git: not found"), "{error}");
    }

    // spec: none - RFC 8259, section 7: the characters below U+0020 are
    // escaped; U+001F is the last of them, the space and U+007F are not.
    #[test]
    fn json_strings_escape_the_control_characters_only() {
        assert_eq!(json_string("\u{1f} \u{7f}"), "\"\\u001f \u{7f}\"");
    }

    // spec: none - phase plan E0, 2.1: a step that a later contained tier
    // lists again runs once, from the later line, also when the two lines
    // follow each other.
    #[test]
    fn a_step_listed_again_on_the_next_line_runs_once() {
        let text = format!(
            "{}\n{}",
            crate::tiers::TIERS_HEADER,
            [
                "fast\taarch64-apple-darwin\t-\txtask toolchain",
                "commit\taarch64-apple-darwin\t-\txtask deps",
                "nightly\taarch64-apple-darwin\t-\txtask deps",
                "",
            ]
            .join("\n")
        );
        let tiers = Tiers::parse(&text).unwrap();
        let lines: Vec<usize> = tier_steps(&tiers, Tier::Nightly, Target::H)
            .unwrap()
            .iter()
            .map(|line| line.line)
            .collect();
        assert_eq!(lines, [2, 4]);
    }
}
