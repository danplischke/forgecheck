//! What each tier runs on each target. Phase plan E0, 2.1, "Tiers are
//! data": `tools/xtask/tiers.tsv` has one line per (step, tier, target) that
//! runs, and a tier on a target is exactly the lines listed for it, in file
//! order.

use crate::error::XtaskError;

/// The tier file, relative to the root of the tree a gate runs on.
pub const TIERS_FILE: &str = "tools/xtask/tiers.tsv";

/// The first line of the tier file.
pub const TIERS_HEADER: &str = "tier\ttarget\tproperty-cases\tcommand";

/// A tier of the gate. Which steps a tier has on a target is what the tier
/// file says; a tier without lines for a target cannot run there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// Toolchain, formatting, process and repository checks, clippy for
    /// every pinned target, tests.
    Fast,
    /// Everything that must pass before a commit.
    Commit,
    /// The long runs.
    Nightly,
    /// The comparison with other engines.
    Oracle,
}

impl Tier {
    /// All four, in the order of the plan.
    pub const ALL: [Tier; 4] = [Tier::Fast, Tier::Commit, Tier::Nightly, Tier::Oracle];

    /// Reads a tier name from the command line.
    pub fn parse(name: &str) -> Result<Tier, XtaskError> {
        Tier::ALL
            .into_iter()
            .find(|tier| tier.name() == name)
            .ok_or_else(|| {
                XtaskError::Usage(format!(
                    "no tier {name:?}; the tiers are: fast, commit, nightly, oracle"
                ))
            })
    }

    /// The name used on the command line, in the tier file and in the gate
    /// report.
    pub fn name(self) -> &'static str {
        match self {
            Tier::Fast => "fast",
            Tier::Commit => "commit",
            Tier::Nightly => "nightly",
            Tier::Oracle => "oracle",
        }
    }
}

/// The four tier-one targets (phase plan E0, 2.1, "Targets").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// `aarch64-apple-darwin`, native.
    H,
    /// `x86_64-apple-darwin`, under Rosetta.
    R,
    /// `aarch64-unknown-linux-gnu`, native in the container.
    La,
    /// `x86_64-unknown-linux-gnu`, emulated in the container.
    Lx,
}

impl Target {
    /// All four, in the order of the plan.
    pub const ALL: [Target; 4] = [Target::H, Target::R, Target::La, Target::Lx];

    /// The target triple.
    pub fn triple(self) -> &'static str {
        match self {
            Target::H => "aarch64-apple-darwin",
            Target::R => "x86_64-apple-darwin",
            Target::La => "aarch64-unknown-linux-gnu",
            Target::Lx => "x86_64-unknown-linux-gnu",
        }
    }

    /// The target this binary was built for, or `None` on a platform that is
    /// not one of the four.
    pub fn host() -> Option<Target> {
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some(Target::H)
        } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
            Some(Target::R)
        } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
            Some(Target::La)
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(Target::Lx)
        } else {
            None
        }
    }

    /// The target a `check` runs for: the host, or what `--target` names
    /// when the host can run it (on H: `x86_64-apple-darwin` under Rosetta).
    pub fn select(host: Target, requested: Option<&str>) -> Result<Target, XtaskError> {
        match requested {
            None => Ok(host),
            Some(triple) if triple == host.triple() => Ok(host),
            Some(triple) if host == Target::H && triple == Target::R.triple() => Ok(Target::R),
            Some(triple) => Err(XtaskError::Usage(format!(
                "the target {triple} cannot run on {}; the Linux targets run through `cargo xtask linux`",
                host.triple()
            ))),
        }
    }
}

/// The number of property cases a step runs (phase plan E0, 4.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cases {
    /// 256 cases.
    Commit,
    /// 20,000 cases.
    Nightly,
}

impl Cases {
    /// The word in the tier file and the value of [`testkit::prop::CASES_VARIABLE`].
    pub fn name(self) -> &'static str {
        match self {
            Cases::Commit => "commit",
            Cases::Nightly => "nightly",
        }
    }
}

/// A check that runs inside `xtask` itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Internal {
    /// The toolchain check (`TC001`).
    Toolchain,
    /// The process checks (`PH001` to `PH005`, `TK001`, `EX001`, `PV004`).
    Process,
    /// The repository check (`GT001`).
    Repo,
    /// The age of the last nightly run (`NT001`).
    NightlyAge,
    /// The dependency gate (`DP001` to `DP007`).
    Deps,
    /// Nondeterminism outside `pdf-env` (`OS001` to `OS003`).
    LintOs,
    /// Where `unsafe` stands (`US001` to `US003`).
    LintUnsafe,
    /// Dictionary keys read outside the generated accessors (`KY001`).
    LintKeys,
    /// The list of demos (`DM001`).
    Demos,
    /// Every commit since the start passes (`EC001`).
    EachCommit,
    /// Miri and the sanitisers over the crates with `unsafe` (`UR001`).
    UnsafeRuns,
}

impl Internal {
    /// All of them.
    pub const ALL: [Internal; 11] = [
        Internal::Toolchain,
        Internal::Process,
        Internal::Repo,
        Internal::NightlyAge,
        Internal::Deps,
        Internal::LintOs,
        Internal::LintUnsafe,
        Internal::LintKeys,
        Internal::Demos,
        Internal::EachCommit,
        Internal::UnsafeRuns,
    ];

    /// The word after `xtask` in the tier file.
    pub fn name(self) -> &'static str {
        match self {
            Internal::Toolchain => "toolchain",
            Internal::Process => "process",
            Internal::Repo => "repo",
            Internal::NightlyAge => "nightly-age",
            Internal::Deps => "deps",
            Internal::LintOs => "lint-os",
            Internal::LintUnsafe => "lint-unsafe",
            Internal::LintKeys => "lint-keys",
            Internal::Demos => "demos",
            Internal::EachCommit => "each-commit",
            Internal::UnsafeRuns => "unsafe-runs",
        }
    }
}

/// One step of a tier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A check run inside `xtask`.
    Xtask(Internal),
    /// `cargo` with these arguments.
    Cargo(Vec<String>),
    /// Another program, found on `PATH`, with its arguments.
    Program(Vec<String>),
}

impl Step {
    /// The command as the tier file and the gate report show it.
    pub fn command(&self) -> String {
        match self {
            Step::Xtask(internal) => format!("xtask {}", internal.name()),
            Step::Cargo(args) => format!("cargo {}", args.join(" ")),
            Step::Program(words) => words.join(" "),
        }
    }

    /// Programs the step needs besides the one it starts. A missing one
    /// makes the gate exit 2 and name it.
    pub fn needs(&self) -> &'static [&'static str] {
        let subcommand = match self {
            Step::Cargo(args) => args.first().map(String::as_str),
            Step::Xtask(_) | Step::Program(_) => None,
        };
        match subcommand {
            Some("fmt") => &["cargo-fmt", "rustfmt"],
            Some("clippy") => &["cargo-clippy", "clippy-driver"],
            _ => &[],
        }
    }

    /// Reads the command field of a tier line.
    fn parse(command: &str) -> Result<Step, String> {
        let words: Vec<String> = command.split(' ').map(str::to_string).collect();
        if words.iter().any(String::is_empty) {
            return Err(format!(
                "the command {command:?} is not words separated by single spaces"
            ));
        }
        let (first, rest) = match words.split_first() {
            Some(split) => split,
            None => return Err("no command".to_string()),
        };
        match first.as_str() {
            "xtask" => {
                let internal = match rest {
                    [name] => Internal::ALL.into_iter().find(|i| i.name() == name),
                    _ => None,
                };
                internal.map(Step::Xtask).ok_or_else(|| {
                    let all: Vec<String> = Internal::ALL
                        .iter()
                        .map(|i| format!("xtask {}", i.name()))
                        .collect();
                    format!("{command:?} is not one of: {}", all.join(", "))
                })
            }
            "cargo" => {
                if rest.is_empty() {
                    return Err("`cargo` without a subcommand".to_string());
                }
                if !is_locked_and_offline(rest) {
                    return Err(format!(
                        "{command:?} builds or runs code without --locked --offline"
                    ));
                }
                Ok(Step::Cargo(rest.to_vec()))
            }
            _ => Ok(Step::Program(words)),
        }
    }
}

/// One line of the tier file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// The 1-based line of the file.
    pub line: usize,
    /// The tier the step belongs to.
    pub tier: Tier,
    /// The target it runs on.
    pub target: Target,
    /// The number of property cases, for a step that runs the tests.
    pub cases: Option<Cases>,
    /// What runs.
    pub step: Step,
}

/// The tier file, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tiers {
    lines: Vec<Line>,
}

impl Tiers {
    /// Reads the text of the tier file. Anything it cannot read is an
    /// environment error with the file and the line.
    pub fn parse(text: &str) -> Result<Tiers, XtaskError> {
        let at = |line: usize, what: String| {
            XtaskError::Environment(format!("{TIERS_FILE}:{line}: {what}"))
        };
        let rows = testkit::tsv::rows_strict(text, 4).map_err(|error| {
            let text = error.to_string();
            let what = text
                .split_once(": ")
                .map_or(text.as_str(), |(_, what)| what);
            at(error.line, what.to_string())
        })?;
        let mut rows = rows.into_iter();
        match rows.next() {
            Some(header) if header.fields.join("\t") == TIERS_HEADER => {}
            _ => {
                return Err(at(1, format!("the first line is not {:?}", TIERS_HEADER)));
            }
        }
        let mut lines: Vec<Line> = Vec::new();
        for row in rows {
            let [tier, target, cases, command] = row.fields.as_slice() else {
                return Err(at(row.line, "not four fields".to_string()));
            };
            let tier = Tier::ALL
                .into_iter()
                .find(|t| t.name() == *tier)
                .ok_or_else(|| at(row.line, format!("no tier {tier:?}")))?;
            let target = Target::ALL
                .into_iter()
                .find(|t| t.triple() == *target)
                .ok_or_else(|| at(row.line, format!("no target {target:?}")))?;
            let step = Step::parse(command).map_err(|what| at(row.line, what))?;
            let runs_tests = matches!(&step, Step::Cargo(args) if args.first().map(String::as_str) == Some("test"));
            let cases = match (*cases, runs_tests) {
                ("-", false) => None,
                ("commit", true) => Some(Cases::Commit),
                ("nightly", true) => Some(Cases::Nightly),
                (_, true) => {
                    return Err(at(
                        row.line,
                        format!(
                            "property-cases is {cases:?}; a `cargo test` step says `commit` or `nightly`"
                        ),
                    ));
                }
                (_, false) => {
                    return Err(at(
                        row.line,
                        format!(
                            "property-cases is {cases:?}; a step that is not `cargo test` says `-`"
                        ),
                    ));
                }
            };
            if let Some(first) = lines
                .iter()
                .find(|l| l.tier == tier && l.target == target && l.step == step)
            {
                return Err(at(
                    row.line,
                    format!("the same step as line {}", first.line),
                ));
            }
            lines.push(Line {
                line: row.line,
                tier,
                target,
                cases,
                step,
            });
        }
        Ok(Tiers { lines })
    }

    /// Every line, in file order.
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// The lines of a tier on a target, in file order.
    pub fn steps(&self, tier: Tier, target: Target) -> Vec<&Line> {
        self.lines
            .iter()
            .filter(|line| line.tier == tier && line.target == target)
            .collect()
    }
}

/// True when a `cargo` argument vector that builds or runs code carries
/// `--locked` and `--offline` among cargo's own arguments (before any `--`).
/// Vectors of other subcommands (`fmt`) are true: they resolve nothing.
pub fn is_locked_and_offline(args: &[String]) -> bool {
    let builds = matches!(
        args.first().map(String::as_str),
        Some("build" | "check" | "clippy" | "test" | "run")
    );
    if !builds {
        return true;
    }
    let own = args.iter().take_while(|arg| *arg != "--");
    let (mut locked, mut offline) = (false, false);
    for arg in own {
        locked |= arg == "--locked";
        offline |= arg == "--offline";
    }
    locked && offline
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "tier\ttarget\tproperty-cases\tcommand\n";

    fn real() -> Tiers {
        let text =
            std::fs::read_to_string(format!("{}/{TIERS_FILE}", crate::fixture_root())).unwrap();
        Tiers::parse(&text).unwrap()
    }

    fn commands(tiers: &Tiers, tier: Tier, target: Target) -> Vec<String> {
        tiers
            .steps(tier, target)
            .iter()
            .map(|line| line.step.command())
            .collect()
    }

    fn words(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_string).collect()
    }

    // spec: rules:tdd:1 rules:tdd:2 rules:tdd:3
    // CLAUDE.md, "Test-driven development": "Before reporting any work as
    // done, run and pass" `cargo fmt --check`, `cargo clippy --workspace
    // --all-targets -- -D warnings`, `cargo test --workspace`. Phase plan
    // E0, 2.1: clippy runs once per pinned target triple, every build
    // carries `--locked --offline`, and `process` and `repo` are steps of
    // the fast tier on the host. The list is written out by hand and is what
    // `tools/xtask/tiers.tsv` must say. Since step A9 the two checkers of
    // the repository's own data follow the tests: `arlington-gen check`
    // (phase plan E0, 4.2) and `spec-coverage check`, which waited for the
    // three deviation tests of that step (result line of step A7a). Since
    // step A10 `lint-unsafe` stands with the other source-level steps
    // (phase plan E0, 2.1, the table of steps: fast tier, H only), and
    // since step A13 `lint-os` stands before it, as in that table. Since
    // step A12 the simulator's commit seeds and the replay of seed 1
    // against the committed hash follow the tests on all four targets
    // (the same table: "`sim run --workload store --seeds commit`; `sim
    // replay --workload store --seed 1 --trace` compared with the
    // committed hash", fast tier, H, R, LA, LX). Since step A18
    // `provenance-scan check` against the synthetic tree is the last step
    // on H (the same table: "`provenance-scan check` (synthetic index)").
    // Since the speed-ups after step A18 the six triples are one clippy run
    // with six `--target` flags (the same table), so cargo schedules all six
    // check builds as one graph instead of six in a row. Since step A19
    // `demos` follows `lint-unsafe` (the same table: "`demos` (DM001,
    // A19)"), and `deps` stands between them once the packages carry a
    // licence (the same table: "dependency licence step (part of `deps`:
    // DP006, DP007; U18) | fast | ×"). Since phase E1 step S3 `lint-keys`
    // (KY001, phase plan E1, 6.10) follows `lint-unsafe`, with the other
    // source-level lints, and `arlington-gen accessors --check` (AG001, the
    // same section: the gate regenerates the accessors and fails on any
    // difference) follows `arlington-gen check`.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn fast_tier_on_the_host_is_toolchain_fmt_process_repo_clippy_for_six_targets_and_test() {
        assert_eq!(
            commands(&real(), Tier::Fast, Target::H),
            [
                "xtask toolchain",
                "cargo fmt --check",
                "xtask process",
                "xtask repo",
                "xtask lint-os",
                "xtask lint-unsafe",
                "xtask lint-keys",
                "xtask deps",
                "xtask demos",
                "cargo clippy --workspace --all-targets --locked --offline --target aarch64-apple-darwin --target x86_64-apple-darwin --target aarch64-unknown-linux-gnu --target x86_64-unknown-linux-gnu --target x86_64-pc-windows-msvc --target wasm32-unknown-unknown -- -D warnings",
                "cargo test --workspace --locked --offline",
                "cargo run --locked --offline -p sim -- run --workload store --seeds commit",
                "cargo run --locked --offline -p sim -- replay --workload store --seed 1 --trace --check",
                "cargo run --locked --offline -p arlington-gen -- check",
                "cargo run --locked --offline -p arlington-gen -- accessors --objects spec-coverage/arlington-claims.tsv --out crates/pdf-model/src/gen --check",
                "cargo run --locked --offline -p spec-coverage -- check",
                "cargo run --locked --offline -p provenance-scan -- check --reference tools/provenance-scan/demos/reference --background tools/provenance-scan/demos/background",
            ]
        );
    }

    // spec: rules:tdd:3
    // CLAUDE.md: "run and pass ... `cargo test --workspace`". Phase plan E0,
    // 2.1: on R, LA and LX the fast tier is the toolchain check, the tests
    // and, since step A12, the simulator's two steps; the source-level
    // steps run on H only.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn fast_tier_on_the_other_three_targets_is_toolchain_test_and_simulator() {
        let tiers = real();
        assert_eq!(
            commands(&tiers, Tier::Fast, Target::R),
            [
                "xtask toolchain",
                "cargo test --workspace --locked --offline --target x86_64-apple-darwin",
                "cargo run --locked --offline -p sim --target x86_64-apple-darwin -- run --workload store --seeds commit",
                "cargo run --locked --offline -p sim --target x86_64-apple-darwin -- replay --workload store --seed 1 --trace --check",
            ]
        );
        for target in [Target::La, Target::Lx] {
            assert_eq!(
                commands(&tiers, Tier::Fast, target),
                [
                    "xtask toolchain",
                    "cargo test --workspace --locked --offline",
                    "cargo run --locked --offline -p sim -- run --workload store --seeds commit",
                    "cargo run --locked --offline -p sim -- replay --workload store --seed 1 --trace --check",
                ]
            );
        }
    }

    // spec: plan:6:9
    // Phase plan E0, 6.9, "Targets side by side": "The nightly tier has one
    // such line per platform instead of seven", with S = 60 s (the user's
    // decision of 2026-12-10); the fuzzer runs on H and LA, the platforms
    // with a pinned runtime.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn nightly_tier_fuzzes_every_target_side_by_side_in_one_line_per_platform() {
        let tiers = real();
        for target in [Target::H, Target::La] {
            let fuzz: Vec<String> = commands(&tiers, Tier::Nightly, target)
                .into_iter()
                .filter(|command| command.contains(" fuzz "))
                .collect();
            assert_eq!(
                fuzz,
                ["cargo run --locked --offline -p xtask -- fuzz --all --seconds 60"],
                "{target:?}"
            );
        }
        for target in [Target::R, Target::Lx] {
            assert!(
                !commands(&tiers, Tier::Nightly, target)
                    .iter()
                    .any(|command| command.contains(" fuzz ")),
                "{target:?}"
            );
        }
    }

    // spec: plan:3.14:38
    // docs/plan.md, 3.14 "Use": "A fixed set of seeds and every regression
    // seed run in the commit tier, a large set in the nightly tier." Phase
    // plan E0, 2.1, tier table: "`sim run --workload store --seeds commit`"
    // in the fast tier (which the commit tier contains) on H, R, LA and LX;
    // "`sim` seeds 0..100,000" in the nightly tier on H, LA and R, not on LX
    // ("LX is not asked to").
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn nightly_tier_runs_random_seed_set() {
        let tiers = real();
        let sim = |target: Target| match target {
            Target::R => "cargo run --locked --offline -p sim --target x86_64-apple-darwin -- run",
            _ => "cargo run --locked --offline -p sim -- run",
        };
        for target in [Target::H, Target::R, Target::La, Target::Lx] {
            let fast = commands(&tiers, Tier::Fast, target);
            let commit_seeds = format!("{} --workload store --seeds commit", sim(target));
            assert!(fast.contains(&commit_seeds), "{target:?} {fast:?}");
            let large = format!("{} --workload store --seeds 0..100000", sim(target));
            let nightly = commands(&tiers, Tier::Nightly, target);
            assert_eq!(
                nightly.contains(&large),
                target != Target::Lx,
                "{target:?} {nightly:?}"
            );
            assert!(
                !fast.contains(&large) && !commands(&tiers, Tier::Commit, target).contains(&large)
            );
        }
    }

    /// The paths of the corpus manifest's lines marked fast.
    fn fast_files() -> Vec<String> {
        let path = format!("{}/tools/corpus/manifest.tsv", crate::fixture_root());
        let text = std::fs::read_to_string(path).unwrap();
        let mut lines = text.lines();
        assert_eq!(
            lines.next(),
            Some("path\tsha256\tbytes\turl\tlicence\tsets\tfast\tpages\tnote")
        );
        lines
            .filter(|line| line.split('\t').nth(6) == Some("yes"))
            .map(|line| line.split('\t').next().unwrap().to_string())
            .collect()
    }

    // spec: rules:must-fail:12
    // CLAUDE.md, "Tests must be able to fail": "The full run belongs to the
    // commit gate and to phase exit" (decision U162 of 2026-12-21).
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn the_commit_gate_runs_the_mutants_of_the_change_and_the_fast_tier_does_not() {
        let tiers = real();
        let changed = "cargo run --locked --offline -p xtask -- mutants --changed";
        assert!(commands(&tiers, Tier::Commit, Target::H).contains(&changed.to_string()));
        assert!(!commands(&tiers, Tier::Fast, Target::H).contains(&changed.to_string()));
    }

    // spec: plan:6:5
    // docs/plan.md, 6 "Sets": "Each set has a fast subset that runs in the
    // commit tier and offline". The commit tier on H checks every set's
    // fast subset against the manifest (`corpus verify --fast`, phase plan
    // E0, 2.9), with `--offline`; the full sets are not in it. Its files
    // are all in the repository: none lies in a tree that `.gitignore`
    // excludes (tools/xtask/tree-exclude.txt), which would have to be
    // fetched. The step reads data files, whose content does not depend on
    // the target, so it runs on H alone, like `spec-coverage check`.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn commit_tier_runs_fast_subset_offline() {
        let tiers = real();
        let fast = "cargo run --locked --offline -p corpus -- verify --fast";
        let full = "cargo run --locked --offline -p corpus -- verify";
        assert!(commands(&tiers, Tier::Commit, Target::H).contains(&fast.to_string()));
        for target in Target::ALL {
            for tier in [Tier::Fast, Tier::Commit] {
                let commands = commands(&tiers, tier, target);
                assert!(!commands.contains(&full.to_string()), "{tier:?} {target:?}");
                assert_eq!(
                    commands.contains(&fast.to_string()),
                    tier == Tier::Commit && target == Target::H,
                    "{tier:?} {target:?}"
                );
            }
        }
        let files = fast_files();
        assert!(files.len() > 100, "{}", files.len());
        for path in &files {
            for ignored in [
                "mupdf-1.28.7-source/",
                "pdfium-github-mirror/",
                "pdfium-upstream/",
                "target/",
            ] {
                assert!(!path.starts_with(ignored), "{path}");
            }
            assert!(
                std::path::Path::new(crate::fixture_root())
                    .join(path)
                    .is_file(),
                "{path}"
            );
        }
    }

    // spec: plan:6:48
    // docs/plan.md, 6 "Sets": "the full set runs in the nightly tier (a
    // local command; scheduled once a CI host exists)". The nightly tier
    // on H checks every set in full against the manifest (`corpus verify`
    // without `--set` and `--fast`, phase plan E0, 2.9), the files of the
    // ignored trees included, which are on the host only; no other tier or
    // target runs it.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn nightly_tier_runs_full_sets() {
        let tiers = real();
        let full = "cargo run --locked --offline -p corpus -- verify".to_string();
        for tier in Tier::ALL {
            for target in Target::ALL {
                assert_eq!(
                    commands(&tiers, tier, target).contains(&full),
                    tier == Tier::Nightly && target == Target::H,
                    "{tier:?} {target:?}"
                );
            }
        }
    }

    // spec: plan:6:5 plan:6:48
    // docs/plan.md, 6 "Sets", for the render comparison (phase plan E2a, OR1,
    // OR2 and OR4): the fast subset of `render-vector` against PDFium and
    // MuPDF in the commit tier, the full set and the colour pages in the
    // nightly one, each with the engine built just before. On H alone, where
    // the oracles are.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn the_render_comparison_is_fast_in_the_commit_tier_and_full_in_the_nightly() {
        let tiers = real();
        let package =
            crate::bench_run::cli_package(std::path::Path::new(crate::fixture_root())).unwrap();
        let binary = package.strip_suffix("-cli").unwrap();
        let build = format!("cargo build --release --locked --offline -p {package}");
        let leg = |options: &str| {
            format!(
                "cargo run --release --locked --offline -p corpus -- run render {options}\
                 --engine target/release/{binary}"
            )
        };
        for tier in Tier::ALL {
            for target in Target::ALL {
                let want = match (tier, target) {
                    (Tier::Commit, Target::H) => vec![build.to_string(), leg("--fast ")],
                    (Tier::Nightly, Target::H) => {
                        vec![
                            build.to_string(),
                            leg(""),
                            leg("--set render-vector-colour "),
                        ]
                    }
                    _ => Vec::new(),
                };
                let got: Vec<String> = commands(&tiers, tier, target)
                    .into_iter()
                    .filter(|c| c.contains("run render") || c == &build)
                    .collect();
                assert_eq!(got, want, "{tier:?} {target:?}");
            }
        }
    }

    // spec: plan:6:63 rules:never-broken:12
    // docs/plan.md, section 6: "Fuzzing: one target per parser and decoder,
    // run in the nightly tier". CLAUDE.md, rule 9: parsers and decoders
    // "have a fuzz target from the first commit". Every crate the real
    // tools/xtask/layers.tsv marks `parser` or `decoder` has a target of its
    // own under `<crate dir>/fuzz/` that is not one of the three demos, and
    // the nightly tier runs `fuzz --all` (every target but the demos) on
    // the two platforms with a pinned libFuzzer runtime, H and LA. The two
    // engine crates of E1 that read PDF bytes are among the marked ones.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn nightly_tier_runs_every_fuzz_target() {
        let root = std::path::Path::new(crate::fixture_root());
        let text = std::fs::read_to_string(root.join(crate::deps::LAYERS_FILE)).unwrap();
        let layers = crate::deps::parse_layers(&text).unwrap();
        let marked: Vec<&str> = layers
            .iter()
            .filter(|layer| layer.parses.is_some())
            .map(|layer| layer.name.as_str())
            .collect();
        for engine in ["pdf-filters", "pdf-syntax"] {
            assert!(marked.contains(&engine), "{marked:?}");
        }
        for name in &marked {
            let dir = ["crates", "tools"]
                .iter()
                .map(|top| root.join(top).join(name).join("fuzz"))
                .find(|dir| dir.is_dir())
                .unwrap_or_else(|| panic!("{name} has no fuzz/ directory"));
            let targets: Vec<String> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter_map(|file| file.strip_suffix(".rs").map(str::to_string))
                .filter(|target| !crate::fuzz::DEMOS.contains(&target.as_str()))
                .collect();
            assert!(!targets.is_empty(), "{name}: no fuzz target in {dir:?}");
        }
        let tiers = real();
        let all = "cargo run --locked --offline -p xtask -- fuzz --all --seconds 60".to_string();
        for target in Target::ALL {
            let pinned = matches!(target, Target::H | Target::La);
            assert_eq!(
                commands(&tiers, Tier::Nightly, target).contains(&all),
                pinned,
                "{target:?}"
            );
        }
    }

    // spec: rules:tdd:9
    // CLAUDE.md, "Test-driven development": "everything under `tests/` in
    // the repository must pass offline." Phase plan E0, 2.1: "Every `cargo
    // build`, `check`, `clippy`, `test` and `run` that `xtask` starts, on
    // every target, carries `--locked --offline` ... A test
    // (`xtask_cargo_invocations_are_locked_and_offline`) checks the argument
    // vector of every step in `tiers.tsv`."
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn xtask_cargo_invocations_are_locked_and_offline() {
        let mut checked = 0;
        for line in real().lines() {
            if let Step::Cargo(args) = &line.step {
                let command = line.step.command();
                assert!(is_locked_and_offline(args), "{command}");
                if args[0] != "fmt" {
                    assert!(args.contains(&"--locked".to_string()), "{command}");
                    assert!(args.contains(&"--offline".to_string()), "{command}");
                    checked += 1;
                }
            }
        }
        // 1 clippy (six runs until the speed-ups after step A18) + 1 test +
        // 5 runs (the simulator's seeds and replay, `arlington-gen check`,
        // `spec-coverage check`, and since step A18 `provenance-scan check`)
        // on H; 1 test and the simulator's 2 runs on each of R, LA, LX:
        // 7 + 3 * 3. Since step A19 the commit tier adds on H `ledger
        // check`, `bench --compare`, seven fuzz targets, `demo --all` and
        // `mutants --changed` (11), on LA all of these but the ledger and
        // mutation (9); the nightly tier adds on H the fuzz targets side by
        // side (one line since step A19b, seven before), the large seed run,
        // the tests, `handoff` and `mutants --full` (5), on LA the same
        // without mutation (4), on R the seeds, the tests and `handoff` (3),
        // on LX `handoff` (1): 16 + 33. Since phase E1 step S3 the fast tier
        // on H adds `arlington-gen accessors --check` (AG001): 50. Since
        // the closing of E0a the commit tier on H adds `corpus verify
        // --fast` and the nightly tier on H `corpus verify` (plan:6:5,
        // plan:6:48): 52. Since step B1 the oracle tier on H runs
        // `provenance-scan` seven times on the real trees (6.11): 59. Since
        // the crashes of 2026-12-13 the nightly tier on H runs the process-
        // heavy tests of the limiter alone (E0 plan 6.10): 60. Since step
        // B2d the oracle tier on H ends with `corpus oracle check`: 61.
        // Since step B3c3b it ends with `corpus calibrate check`: 62. Since
        // step B4 it adds `corpus oracle status` and the two tree snapshots
        // around its steps: 65. Since phase E2a, 4.11.7, it runs the tests
        // of the pdf.js oracle that need it built on the host: 66. Since
        // S13 of E2a the render comparison runs on H behind a build of the
        // engine, once in the commit tier and twice in the nightly one: 71.
        // Since S1 of E2b the oracle tier scans our code against the
        // libraries of MuPDF, with an index and a check: 73. Since S12b the
        // commit tier builds without the bundled data on H: 75.
        assert_eq!(checked, 75);
        // The container's entry command and the `cargo xtask` alias.
        assert!(is_locked_and_offline(
            &crate::linux::xtask_command(&[])[1..]
        ));
        let config =
            std::fs::read_to_string(format!("{}/.cargo/config.toml", crate::fixture_root()))
                .unwrap();
        assert!(
            config.contains("\nxtask = \"run --locked --offline --package xtask --\"\n"),
            "{config}"
        );
    }

    // spec: rules:tdd:9
    // The rejecting cases of the check above: each vector lacks what the
    // plan requires, in a different way.
    #[test]
    fn locked_and_offline_check_rejects_vectors_that_lack_either_flag() {
        for bad in [
            "test --workspace",
            "test --workspace --locked",
            "test --workspace --offline",
            "clippy --workspace -- --locked --offline",
            "build --locked",
            "check --offline",
            "run -p xtask -- --locked --offline",
        ] {
            assert!(!is_locked_and_offline(&words(bad)), "{bad}");
        }
        for good in [
            "test --workspace --locked --offline",
            "run --offline --locked -p xtask -- toolchain",
            "test --locked --offline --locked --offline",
            "fmt --check",
        ] {
            assert!(is_locked_and_offline(&words(good)), "{good}");
        }
    }

    // spec: rules:tdd:9
    // Phase plan E0, 2.1: "Every `cargo build`, `check`, `clippy`, `test`
    // and `run` that `xtask` starts ... carries `--locked --offline`". A
    // line of the tier file that would start one without them is refused
    // when the file is read, so no tier can run it.
    #[test]
    fn tier_file_with_a_cargo_step_that_is_not_locked_and_offline_is_refused() {
        for bad in [
            "cargo test --workspace",
            "cargo test --workspace --locked",
            "cargo run --offline -p x -- --locked",
            "cargo clippy -- --locked --offline",
        ] {
            let text = format!("{HEADER}fast\taarch64-apple-darwin\t-\t{bad}\n");
            let error = Tiers::parse(&text).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{bad}");
            assert!(
                error.to_string().contains("tools/xtask/tiers.tsv:2:")
                    && error.to_string().contains("--locked --offline"),
                "{bad}: {error}"
            );
        }
    }

    // spec: plan:3.14:2
    // docs/plan.md, 3.14 "Deterministic simulation testing", "Environment
    // traits": "This is checked mechanically: the gate rejects the
    // forbidden standard-library and platform calls outside `pdf-env`."
    // Phase plan E0, 2.1: `lint-os` is a step of the fast tier ("`cargo fmt
    // --check`; `deps`; `lint-os`; `lint-unsafe`; ..."), and the tier file
    // of the repository names it for the host.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn the_confinement_lint_is_a_step_of_the_gate() {
        let text = format!("{HEADER}fast\taarch64-apple-darwin\t-\txtask lint-os\n");
        let tiers = Tiers::parse(&text).unwrap();
        let steps = tiers.steps(Tier::Fast, Target::H);
        assert_eq!(steps[0].step, Step::Xtask(Internal::LintOs));
        assert_eq!(steps[0].step.command(), "xtask lint-os");
        assert!(
            Tiers::parse(&format!(
                "{HEADER}fast\taarch64-apple-darwin\t-\txtask lint_os\n"
            ))
            .is_err()
        );
        let host = commands(&real(), Tier::Fast, Target::H);
        assert_eq!(
            host.iter()
                .filter(|c| c.as_str() == "xtask lint-os")
                .count(),
            1
        );
        for target in [Target::R, Target::La, Target::Lx] {
            assert!(!commands(&real(), Tier::Fast, target).contains(&"xtask lint-os".to_string()));
        }
    }

    // spec: none - phase plan E0, 2.1: `lint-unsafe` is a step of the fast
    // tier ("`cargo fmt --check`; `deps`; `lint-os`; `lint-unsafe`; ...").
    #[test]
    fn the_unsafe_lint_is_a_step_of_a_tier() {
        let text = format!("{HEADER}fast\taarch64-apple-darwin\t-\txtask lint-unsafe\n");
        let tiers = Tiers::parse(&text).unwrap();
        let steps = tiers.steps(Tier::Fast, Target::H);
        assert_eq!(steps[0].step, Step::Xtask(Internal::LintUnsafe));
        assert_eq!(steps[0].step.command(), "xtask lint-unsafe");
        assert!(
            Tiers::parse(&format!(
                "{HEADER}fast\taarch64-apple-darwin\t-\txtask lint_unsafe\n"
            ))
            .is_err()
        );
    }

    // spec: none - phase plan E0, 2.1, tier table, fast row: "`demos`
    // (DM001, A19)" is a step of the fast tier; the nightly row's
    // `each-commit` (EC001) and, as built in A19, `unsafe-runs` (UR001)
    // are steps of the nightly tier on H.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn the_demo_list_check_is_a_step_of_a_tier() {
        let text = format!("{HEADER}fast\taarch64-apple-darwin\t-\txtask demos\n");
        let tiers = Tiers::parse(&text).unwrap();
        let steps = tiers.steps(Tier::Fast, Target::H);
        assert_eq!(steps[0].step, Step::Xtask(Internal::Demos));
        assert_eq!(steps[0].step.command(), "xtask demos");
        // Eleven since phase E1 step S3 added `lint-keys` (KY001).
        assert_eq!(Internal::ALL.len(), 11);
        let text = format!(
            "{HEADER}nightly\taarch64-apple-darwin\t-\txtask each-commit\nnightly\taarch64-apple-darwin\t-\txtask unsafe-runs\n"
        );
        let tiers = Tiers::parse(&text).unwrap();
        let steps = tiers.steps(Tier::Nightly, Target::H);
        assert_eq!(steps[0].step, Step::Xtask(Internal::EachCommit));
        assert_eq!(steps[1].step, Step::Xtask(Internal::UnsafeRuns));
        assert!(
            commands(&real(), Tier::Nightly, Target::H).contains(&"xtask unsafe-runs".to_string())
        );
        assert!(commands(&real(), Tier::Fast, Target::H).contains(&"xtask demos".to_string()));
    }

    // spec: none - phase plan E0, 2.1: "`xtask deps`" is a step a tier line
    // may name, like the other checks that run inside `xtask`; a word that
    // is none of them is an error that lists all of them.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn the_dependency_gate_is_a_step_of_a_tier() {
        let text = format!("{HEADER}fast\taarch64-apple-darwin\t-\txtask deps\n");
        let tiers = Tiers::parse(&text).unwrap();
        let steps = tiers.steps(Tier::Fast, Target::H);
        assert_eq!(steps[0].step, Step::Xtask(Internal::Deps));
        assert_eq!(steps[0].step.command(), "xtask deps");
        // Table row "dependency licence step (part of `deps`: DP006, DP007;
        // U18) | fast | ×": on H, since step A19, when the packages carry a
        // licence (DP006).
        assert!(commands(&real(), Tier::Fast, Target::H).contains(&"xtask deps".to_string()));
        let error = Tiers::parse(&format!(
            "{HEADER}fast\taarch64-apple-darwin\t-\txtask dep\n"
        ))
        .unwrap_err()
        .to_string();
        assert!(
            error.ends_with(
                "\"xtask dep\" is not one of: xtask toolchain, xtask process, xtask repo, xtask nightly-age, xtask deps, xtask lint-os, xtask lint-unsafe, xtask lint-keys, xtask demos, xtask each-commit, xtask unsafe-runs"
            ),
            "{error}"
        );
    }

    // spec: plan:4:55
    // docs/plan.md, section 4, row E0a: "each with the steps the phase plan
    // lists for it". Phase plan E0, 2.1 "Tiers are data": "`tiers.tsv` has
    // one line per (step, tier, target) that runs. A tier on a target is
    // exactly the lines listed for it; `xtask check` runs them in file
    // order." A step that is not listed for a target is not run there.
    #[test]
    fn tier_on_a_target_is_exactly_its_lines_in_file_order() {
        let text = format!(
            "{HEADER}\
             fast\taarch64-apple-darwin\t-\tzeta --flag\n\
             commit\taarch64-apple-darwin\t-\txtask nightly-age\n\
             fast\tx86_64-unknown-linux-gnu\t-\txtask toolchain\n\
             fast\taarch64-apple-darwin\t-\talpha\n\
             nightly\tx86_64-apple-darwin\tnightly\tcargo test --workspace --locked --offline\n\
             fast\taarch64-apple-darwin\tcommit\tcargo test --workspace --locked --offline\n\
             oracle\taarch64-unknown-linux-gnu\t-\txtask repo\n\
             fast\taarch64-apple-darwin\t-\txtask process\n"
        );
        let tiers = Tiers::parse(&text).unwrap();
        assert_eq!(
            commands(&tiers, Tier::Fast, Target::H),
            [
                "zeta --flag",
                "alpha",
                "cargo test --workspace --locked --offline",
                "xtask process"
            ]
        );
        assert_eq!(
            commands(&tiers, Tier::Commit, Target::H),
            ["xtask nightly-age"]
        );
        assert_eq!(
            commands(&tiers, Tier::Fast, Target::Lx),
            ["xtask toolchain"]
        );
        assert_eq!(commands(&tiers, Tier::Oracle, Target::La), ["xtask repo"]);
        assert_eq!(commands(&tiers, Tier::Fast, Target::R), [] as [&str; 0]);
        assert_eq!(commands(&tiers, Tier::Nightly, Target::H), [] as [&str; 0]);

        let steps = tiers.steps(Tier::Fast, Target::H);
        assert_eq!(steps[0].line, 2);
        assert_eq!(steps[0].step, Step::Program(words("zeta --flag")));
        assert_eq!(steps[1].line, 5);
        assert_eq!(steps[2].line, 7);
        assert_eq!(
            steps[2].step,
            Step::Cargo(words("test --workspace --locked --offline"))
        );
        assert_eq!(steps[3].step, Step::Xtask(Internal::Process));
        let commit = tiers.steps(Tier::Commit, Target::H);
        assert_eq!(commit[0].step, Step::Xtask(Internal::NightlyAge));
        assert_eq!(tiers.lines().len(), 8);
    }

    // spec: none - phase plan E0, section 2: "exit 0 = pass, 1 = findings, 2
    // = usage or environment error"; 2.1: the tier file is data the gate
    // depends on, so a line it cannot read is an error with the file and
    // the line, never a line left out.
    #[test]
    fn tier_file_that_cannot_be_read_is_an_error_naming_the_line() {
        let ok = "fast\taarch64-apple-darwin\t-\txtask toolchain\n";
        for (bad, line) in [
            // No header, or another one.
            (ok.to_string(), 1),
            (format!("tier\ttarget\tcommand\n{ok}"), 1),
            (String::new(), 1),
            // Field count, final newline, carriage return.
            (
                format!("{HEADER}fast\taarch64-apple-darwin\txtask toolchain\n"),
                2,
            ),
            (
                format!("{HEADER}{ok}fast\taarch64-apple-darwin\t-\txtask repo"),
                3,
            ),
            (
                format!("{HEADER}fast\taarch64-apple-darwin\t-\txtask repo\r\n"),
                2,
            ),
            (format!("{HEADER}{ok}\n"), 3),
            // Unknown tier, target, case count.
            (
                format!("{HEADER}slow\taarch64-apple-darwin\t-\txtask repo\n"),
                2,
            ),
            (format!("{HEADER}fast\tH\t-\txtask repo\n"), 2),
            (
                format!("{HEADER}fast\tx86_64-pc-windows-msvc\t-\txtask repo\n"),
                2,
            ),
            (
                format!("{HEADER}fast\taarch64-apple-darwin\t256\tcargo test --locked --offline\n"),
                2,
            ),
            (
                format!("{HEADER}fast\taarch64-apple-darwin\t\tcargo test --locked --offline\n"),
                2,
            ),
            // A case count where no property test runs.
            (
                format!("{HEADER}fast\taarch64-apple-darwin\tcommit\txtask repo\n"),
                2,
            ),
            (
                format!("{HEADER}fast\taarch64-apple-darwin\tnightly\tsome-program\n"),
                2,
            ),
            // Commands.
            (format!("{HEADER}fast\taarch64-apple-darwin\t-\t\n"), 2),
            (format!("{HEADER}fast\taarch64-apple-darwin\t-\txtask\n"), 2),
            (
                format!("{HEADER}fast\taarch64-apple-darwin\t-\txtask frobnicate\n"),
                2,
            ),
            (
                format!("{HEADER}fast\taarch64-apple-darwin\t-\txtask repo extra\n"),
                2,
            ),
            (format!("{HEADER}fast\taarch64-apple-darwin\t-\tcargo\n"), 2),
            (
                format!("{HEADER}fast\taarch64-apple-darwin\t-\tcargo  fmt\n"),
                2,
            ),
            (
                format!("{HEADER}fast\taarch64-apple-darwin\t-\t xtask repo\n"),
                2,
            ),
            (
                format!("{HEADER}fast\taarch64-apple-darwin\t-\txtask repo \n"),
                2,
            ),
            // The same step twice in one tier on one target.
            (format!("{HEADER}{ok}{ok}"), 3),
        ] {
            let error = Tiers::parse(&bad).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{bad:?}");
            assert!(
                error
                    .to_string()
                    .contains(&format!("tools/xtask/tiers.tsv:{line}:")),
                "{bad:?}: {error}"
            );
        }
        // The header alone is a file without steps.
        assert_eq!(Tiers::parse(HEADER).unwrap().lines().len(), 0);
        // The same step in two tiers or on two targets is two lines.
        let twice = format!(
            "{HEADER}{ok}commit\taarch64-apple-darwin\t-\txtask toolchain\nfast\tx86_64-apple-darwin\t-\txtask toolchain\n"
        );
        assert_eq!(Tiers::parse(&twice).unwrap().lines().len(), 3);
    }

    // spec: none - phase plan E0, 4.6: property tests run "256 cases in the
    // commit tier and 20,000 in the nightly tier"; 2.2: "how a tier selects
    // the count is settled with `tiers.tsv` in A7a". The third column of a
    // line names the count; the gate hands it to the step in the variable
    // `testkit::prop` reads. Every `cargo test` line of the repository's
    // fast tier says `commit`, every other line `-`.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn tier_line_names_the_property_case_count_of_its_step() {
        let text = format!(
            "{HEADER}\
             fast\taarch64-apple-darwin\tcommit\tcargo test --workspace --locked --offline\n\
             nightly\taarch64-apple-darwin\tnightly\tcargo test --workspace --locked --offline\n\
             fast\taarch64-apple-darwin\t-\tcargo fmt --check\n"
        );
        let tiers = Tiers::parse(&text).unwrap();
        let cases: Vec<Option<Cases>> = tiers.lines().iter().map(|line| line.cases).collect();
        assert_eq!(cases, [Some(Cases::Commit), Some(Cases::Nightly), None]);
        assert_eq!(Cases::Commit.name(), "commit");
        assert_eq!(Cases::Nightly.name(), "nightly");
        assert_eq!(
            testkit::prop::cases_for(Some(Cases::Commit.name())),
            Ok(256)
        );
        assert_eq!(
            testkit::prop::cases_for(Some(Cases::Nightly.name())),
            Ok(20_000)
        );

        // In the repository's file the tests run at the commit count in the
        // fast tier and at the nightly count in the nightly tier (2.1).
        for line in real().lines() {
            let is_test = matches!(&line.step, Step::Cargo(args) if args[0] == "test");
            let count = match line.tier {
                Tier::Nightly => Cases::Nightly,
                _ => Cases::Commit,
            };
            assert_eq!(
                line.cases,
                is_test.then_some(count),
                "{}",
                line.step.command()
            );
        }
    }

    // spec: none - phase plan E0, 2.1, "Targets": the four triples.
    #[test]
    fn targets_have_the_triples_of_the_plan() {
        assert_eq!(Target::H.triple(), "aarch64-apple-darwin");
        assert_eq!(Target::R.triple(), "x86_64-apple-darwin");
        assert_eq!(Target::La.triple(), "aarch64-unknown-linux-gnu");
        assert_eq!(Target::Lx.triple(), "x86_64-unknown-linux-gnu");
    }

    // spec: none - phase plan E0, 2.1: R is reached from H with
    // `--target x86_64-apple-darwin`; the Linux targets only through
    // `cargo xtask linux`.
    #[test]
    fn target_selection_follows_the_plan() {
        assert_eq!(Target::select(Target::H, None).unwrap(), Target::H);
        assert_eq!(Target::select(Target::La, None).unwrap(), Target::La);
        assert_eq!(
            Target::select(Target::H, Some("aarch64-apple-darwin")).unwrap(),
            Target::H
        );
        assert_eq!(
            Target::select(Target::H, Some("x86_64-apple-darwin")).unwrap(),
            Target::R
        );
        assert_eq!(
            Target::select(Target::Lx, Some("x86_64-unknown-linux-gnu")).unwrap(),
            Target::Lx
        );
        for (host, requested) in [
            (Target::H, "aarch64-unknown-linux-gnu"),
            (Target::H, "x86_64-unknown-linux-gnu"),
            (Target::H, "x86_64-pc-windows-msvc"),
            (Target::La, "x86_64-apple-darwin"),
            (Target::Lx, "aarch64-unknown-linux-gnu"),
            (Target::R, "aarch64-apple-darwin"),
            (Target::H, "nonsense"),
        ] {
            let error = Target::select(host, Some(requested)).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{requested}");
            assert!(error.to_string().contains(requested), "{error}");
        }
    }

    // spec: none - phase plan E0, 2.1: "`cargo xtask check --tier
    // fast|commit|nightly|oracle`". Since step A7a the tiers are data: the
    // four names are read, and which of them has steps on a target is what
    // `tiers.tsv` says. Any other name is a usage error (exit 2).
    #[test]
    fn the_four_tier_names_are_read_and_other_names_are_usage_errors() {
        for (name, tier) in [
            ("fast", Tier::Fast),
            ("commit", Tier::Commit),
            ("nightly", Tier::Nightly),
            ("oracle", Tier::Oracle),
        ] {
            assert_eq!(Tier::parse(name).unwrap(), tier);
            assert_eq!(tier.name(), name);
        }
        for name in ["slow", "", "Fast", "fast ", "all"] {
            let error = Tier::parse(name).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{name}");
            assert!(matches!(error, XtaskError::Usage(_)), "{name}");
        }
    }

    // spec: none - phase plan E0, 2.1: a step "whose program ... is missing
    // fails with exit 2 and the name of what is missing"; these are the
    // programs the formatting and clippy steps start besides `cargo`.
    #[test]
    fn steps_name_the_programs_they_need() {
        let step = |text: &str| Step::Cargo(words(text));
        assert_eq!(Step::Xtask(Internal::Toolchain).needs(), [] as [&str; 0]);
        assert_eq!(step("fmt --check").needs(), ["cargo-fmt", "rustfmt"]);
        assert_eq!(
            step("clippy --workspace --locked --offline").needs(),
            ["cargo-clippy", "clippy-driver"]
        );
        assert_eq!(
            step("test --workspace --locked --offline").needs(),
            [] as [&str; 0]
        );
        assert_eq!(Step::Program(words("git status")).needs(), [] as [&str; 0]);
    }

    // spec: none - phase plan E0, 2.1: clippy runs for "six triples", which
    // are the targets of the pin (6.1); since the speed-ups after step A18
    // in one run, each triple after its own `--target`.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn clippy_runs_for_exactly_the_pinned_targets() {
        let tiers = real();
        let seen: Vec<String> = tiers
            .steps(Tier::Fast, Target::H)
            .into_iter()
            .flat_map(|line| match &line.step {
                Step::Cargo(args) if args[0] == "clippy" => args
                    .windows(2)
                    .filter(|pair| pair[0] == "--target")
                    .map(|pair| pair[1].clone())
                    .collect(),
                _ => Vec::new(),
            })
            .collect();
        assert_eq!(seen, crate::pin::PINNED_TARGETS);
    }

    // spec: plan:4:38 plan:4:58 plan:4:59 plan:4:61 plan:4:62 plan:4:63 rules:agent:2
    // spec: plan:4:92
    // docs/plan.md 4, E1 row (L553): "the provenance scan against the real
    // tree reports nothing"; the scan of our code is the `check` step below.
    // docs/plan.md, section 4, row E0b: "Provenance index of the real tree,
    // pinned oracle builds, calibration" (`oracle status`, `calibrate
    // check`); exit: "both oracles are built from their pins";
    // exit: "The scanner's self-match and shared-library checks pass on the
    // real tree". CLAUDE.md, "Working as an agent on this project":
    // `tools/provenance-scan` "compares our source with the local MuPDF tree
    // (normalised tokens, runs locally, nothing leaves the machine)". Phase
    // plan E0, 6.11, as fixed in step B1: the gate index of `source/` and
    // `include/` with PDFium as background, check (a) at 99 %, check (b) on
    // an index of `thirdparty/` with at least 96, check (c) printed, and the
    // scan of our code against the gate index; 2.1 puts them in the oracle
    // tier on H, in this order (the index before the checks that read it).
    // Phase plan E0, 6.12 "As designed for B2d": then `corpus oracle check`,
    // the oracle test of corpus, which needs the built oracles of H; and
    // B3c3: "`check` on the real renders is in the oracle tier". Phase plan
    // E0, 2.1: the oracle tier holds "oracle status"; 10.2 #3 "both oracles
    // built from the pinned sources" and #5 "`cargo xtask tree-snapshot
    // --all` before and after 1 to 4, `cmp`": "identical". B4 makes #5 the
    // first and the last steps of the tier, so that every run of it checks
    // that no oracle step wrote into the tree or the ignored reference trees.
    // Since step S1 of E2b the ignored tests that need MuPDF's built program
    // run there too, so the step names no module.
    // Step S1 of E2b (U119-E1): our code is scanned against the libraries for
    // fonts, images and colour that MuPDF brings, too. PDFium brings some of
    // them as well, so the background is PDFium without its `third_party`.
    // Phase plan E2a, 4.11.7: the tests of the pdf.js oracle that need it
    // built on the host are ignored in `cargo test --workspace` and run
    // here, one at a time, after `oracle check`.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn oracle_tier_on_the_host_runs_the_real_tree_provenance_checks() {
        let run = "cargo run --locked --offline -p provenance-scan --";
        let mupdf = "mupdf-1.28.7-source";
        let libraries = [
            "freetype", "harfbuzz", "jbig2dec", "lcms2", "libjpeg", "openjpeg", "zlib",
        ]
        .map(|directory| format!(" --reference {mupdf}/thirdparty/{directory}"))
        .concat();
        let no_libraries = [
            "constants",
            "core",
            "fpdfsdk",
            "fxbarcode",
            "fxjs",
            "public",
            "samples",
            "skia",
            "testing",
            "xfa",
        ]
        .map(|directory| format!(" --background pdfium-upstream/{directory}"))
        .concat();
        let core_free = [
            "constants",
            "fpdfsdk",
            "fxbarcode",
            "fxjs",
            "public",
            "samples",
            "skia",
            "testing",
            "third_party",
            "xfa",
        ]
        .map(|dir| format!(" --background pdfium-upstream/{dir}"))
        .concat();
        let snapshot = "cargo run --locked --offline -p xtask -- tree-snapshot --all";
        assert_eq!(
            commands(&real(), Tier::Oracle, Target::H),
            [
                format!("{snapshot} target/oracle-tree-before.txt"),
                format!(
                    "{run} index --reference {mupdf}/source --reference {mupdf}/include --background pdfium-upstream --out target/provenance/mupdf.idx"
                ),
                format!(
                    "{run} selfcheck --index target/provenance/mupdf.idx --tree {mupdf}/source --tree {mupdf}/include --self-percent 99"
                ),
                format!(
                    "{run} index --reference {mupdf}/thirdparty --out target/provenance/mupdf-thirdparty.idx"
                ),
                format!(
                    "{run} selfcheck --index target/provenance/mupdf-thirdparty.idx --tree pdfium-upstream/third_party/lcms --tree pdfium-upstream/third_party/libopenjpeg --at-least 96"
                ),
                format!(
                    "{run} index --reference {mupdf}/source --reference {mupdf}/include{core_free} --out target/provenance/mupdf-c.idx"
                ),
                format!(
                    "{run} selfcheck --index target/provenance/mupdf-c.idx --tree pdfium-upstream/core"
                ),
                format!("{run} check --index target/provenance/mupdf.idx"),
                format!("{run} index{libraries}{no_libraries} --out target/provenance/libraries.idx"),
                format!("{run} check --index target/provenance/libraries.idx"),
                "cargo run --locked --offline -p corpus -- oracle status".to_string(),
                "cargo run --locked --offline -p corpus -- oracle check".to_string(),
                "cargo test --locked --offline -p corpus --test integration -- --ignored --test-threads=1".to_string(),
                "cargo run --locked --offline -p corpus -- calibrate check".to_string(),
                format!("{snapshot} target/oracle-tree-after.txt"),
                "diff target/oracle-tree-before.txt target/oracle-tree-after.txt".to_string(),
            ]
        );
        // Only the host has the two trees (they are git-ignored and stay
        // out of the container).
        for target in [Target::R, Target::La, Target::Lx] {
            assert_eq!(commands(&real(), Tier::Oracle, target), [] as [&str; 0]);
        }
    }
}
