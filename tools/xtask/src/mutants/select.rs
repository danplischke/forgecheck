//! What a run asks of what: the test programs, the tests in them, and the
//! mutants in scope with the tests that reach each. Phase plan E0, 6.10,
//! "Tests and `mutants-tests.tsv`", "Coverage pass" and "Mutant runs".
//! Nothing here runs a program; `drive.rs` does, with what this decides.

use super::build::{Executable, Removal};
use super::coverage::Id;
use super::judge::{Outcome, Tested};
use super::metadata::Package;
use super::outcome::Baseline;
use super::prepare::Prepared;
use super::runner::{Planned, Target};
use super::suite::{Kind, Special};
use super::switch;
use std::collections::{BTreeMap, BTreeSet};

/// The test programs of `built` that a run asks, each with the index of
/// its package in `packages`: those of the packages whose directories are
/// in `askers` (all, for `None`), and with `unit` only library unit tests.
///
/// # Errors
///
/// A program whose package is not among `packages`.
pub fn programs<'a>(
    built: &'a [Executable],
    packages: &[Package],
    askers: Option<&BTreeSet<String>>,
    unit: bool,
) -> Result<Vec<(usize, &'a Executable)>, String> {
    let mut chosen = Vec::new();
    for program in built {
        let Some(index) = packages
            .iter()
            .position(|package| package.dir == program.package)
        else {
            return Err(format!(
                "the test program {} belongs to no package of the workspace",
                program.path
            ));
        };
        let asked = askers.is_none_or(|dirs| dirs.contains(&program.package));
        if asked && (!unit || program.kind == "lib") {
            chosen.push((index, program));
        }
    }
    Ok(chosen)
}

/// The tests to run: per program (by its prefix `<package>/<program>`, as
/// [`super::suite::prefixes`] gives it) the paths it listed, less those
/// that `specials` skips, with the `serial` groups numbered in order of
/// their names.
///
/// # Errors
///
/// A row of `specials` whose program is asked but which names no test the
/// program listed: the list is stale.
pub fn tests(
    prefixes: &[String],
    listed: &[Vec<String>],
    specials: &[Special],
) -> Result<Vec<Planned>, String> {
    let mut kinds: BTreeMap<&str, &Kind> = BTreeMap::new();
    for row in specials {
        let program = row.test.split_once("::").map_or("", |(prefix, _)| prefix);
        if !prefixes.iter().any(|prefix| prefix == program) {
            continue;
        }
        let known = prefixes.iter().zip(listed).any(|(prefix, paths)| {
            paths
                .iter()
                .any(|path| row.test == format!("{prefix}::{path}"))
        });
        if !known {
            return Err(format!(
                "{} names the test `{}`, which its program does not list",
                super::suite::TESTS_FILE,
                row.test
            ));
        }
        kinds.insert(row.test.as_str(), &row.kind);
    }
    let groups: BTreeSet<&str> = kinds
        .values()
        .filter_map(|kind| match kind {
            Kind::Serial(group) => Some(group.as_str()),
            Kind::Skip => None,
        })
        .collect();
    let mut planned = Vec::new();
    for (program, (prefix, paths)) in prefixes.iter().zip(listed).enumerate() {
        for path in paths {
            let serial = match kinds.get(format!("{prefix}::{path}").as_str()) {
                Some(Kind::Skip) => continue,
                Some(Kind::Serial(group)) => groups.iter().position(|name| name == group),
                None => None,
            };
            planned.push(Planned {
                program,
                path: path.clone(),
                serial,
            });
        }
    }
    Ok(planned)
}

/// The mutants of a run: of the files of `all` that are in `scope` (by
/// path, the package's name and the lines in scope, `None` for the whole
/// file), every mutant on a line in scope, as yet unreached or unviable
/// as `removals` says; and for each one that builds its target, the tests
/// whose coverage `reached` it, with the index of its entry in the first
/// list.
pub fn mutants(
    all: &[Prepared],
    scope: &BTreeMap<String, (String, Option<BTreeSet<usize>>)>,
    removals: &BTreeMap<(String, u32), Removal>,
    reached: &[BTreeSet<Id>],
) -> (Vec<Tested>, Vec<(usize, Target)>) {
    let mut tested = Vec::new();
    let mut targets = Vec::new();
    for file in all {
        let Some((package, lines)) = scope.get(&file.path) else {
            continue;
        };
        let key = switch::key(&file.path);
        for mutant in &file.copy.mutants {
            if lines
                .as_ref()
                .is_some_and(|lines| !lines.contains(&mutant.line))
            {
                continue;
            }
            let removal = removals.get(&(file.path.clone(), mutant.local)).copied();
            if removal.is_none() {
                let id = (key, mutant.local);
                targets.push((
                    tested.len(),
                    Target {
                        id,
                        covering: (0..reached.len())
                            .filter(|test| reached.get(*test).is_some_and(|ids| ids.contains(&id)))
                            .collect(),
                    },
                ));
            }
            tested.push(Tested {
                name: format!(
                    "{}:{}:{}: {}: {}",
                    file.path,
                    mutant.line,
                    mutant.column,
                    mutant.genre.name(),
                    mutant.what
                ),
                package: package.clone(),
                file: file.path.clone(),
                line: mutant.line,
                genre: mutant.genre.name().to_string(),
                cfg: mutant.cfg,
                rerun: false,
                outcome: removal.map_or(Outcome::Unreached, Outcome::Unviable),
            });
        }
    }
    (tested, targets)
}

/// The CPU time in µs that the runs of `targets` take at least and at
/// most, with `cpu_us` the cost of each test: a killed mutant costs at
/// least its cheapest covering test, a surviving one all of them (plan
/// 6.10, "Cost"). A test without a cost is left out.
pub fn bounds(targets: &[Target], cpu_us: &[u64]) -> (u64, u64) {
    targets.iter().fold((0, 0), |(least, most), target| {
        let costs = target
            .covering
            .iter()
            .filter_map(|test| cpu_us.get(*test).copied());
        let cheapest = costs.clone().min().unwrap_or(0);
        (
            least.saturating_add(cheapest),
            most.saturating_add(costs.fold(0, u64::saturating_add)),
        )
    })
}

/// The coverage table of a run, `test`, `cpu_us`, `wall_us`, `peak` and
/// `reached` (how many of `targets` the test covers), one row per test of
/// `names` with its baseline: what to look at when a run is slow.
pub fn table(names: &[String], baselines: &[Baseline], targets: &[Target]) -> String {
    let mut reached = vec![0_usize; names.len()];
    for test in targets.iter().flat_map(|target| &target.covering) {
        if let Some(count) = reached.get_mut(*test) {
            *count += 1;
        }
    }
    let mut text = String::from("test\tcpu_us\twall_us\tpeak\treached\n");
    for ((name, baseline), count) in names.iter().zip(baselines).zip(reached) {
        text.push_str(&format!(
            "{name}\t{}\t{}\t{}\t{count}\n",
            baseline.cpu_us, baseline.wall_us, baseline.peak
        ));
    }
    text
}

/// The path the pass without traces gives a program to measure its start: no
/// test path holds a space, so `--exact` selects no test with it.
const START: &str = "the start of the program";

/// How often the pass without traces measures the start of each program; the
/// least of the times counts, as the start every test paid at least.
const STARTS: usize = 3;

/// The runs that measure the start of each of `programs` programs,
/// `STARTS` of each in the order of the programs.
pub fn starts(programs: usize) -> Vec<Planned> {
    (0..programs)
        .flat_map(|program| {
            std::iter::repeat_n(
                Planned {
                    program,
                    path: START.to_string(),
                    serial: None,
                },
                STARTS,
            )
        })
        .collect()
}

/// Each test's own CPU time in µs: its `measured` time less the least of
/// the `started` times (program, µs) of its program, and not below 0. The
/// cap counts these, not the start of a process, since the tests a mutant
/// keeps run together in one (plan 6.10, "Cost"). A test whose program
/// has no start keeps its whole time.
pub fn own_cpu(tests: &[Planned], measured: &[u64], started: &[(usize, u64)]) -> Vec<u64> {
    let least = least_starts(started);
    tests
        .iter()
        .zip(measured)
        .map(|(test, &cpu_us)| {
            cpu_us.saturating_sub(least.get(&test.program).copied().unwrap_or(0))
        })
        .collect()
}

/// The least of the `started` times (program, µs) of each program.
fn least_starts(started: &[(usize, u64)]) -> BTreeMap<usize, u64> {
    let mut least: BTreeMap<usize, u64> = BTreeMap::new();
    for &(program, cpu_us) in started {
        let start = least.entry(program).or_insert(cpu_us);
        *start = (*start).min(cpu_us);
    }
    least
}

/// The report line of the starts (program, µs) the pass without traces
/// measured: how many programs, and the range of their least starts.
pub fn start_line(started: &[(usize, u64)]) -> String {
    let least = least_starts(started);
    let low = least.values().min().copied().unwrap_or(0);
    let high = least.values().max().copied().unwrap_or(0);
    format!(
        "mutants: the start of {} programs, not counted under the cap: {low} to {high} µs of CPU",
        least.len()
    )
}

/// The test CPU time a mutant may spend, in µs: its covering tests run
/// cheapest first while their sum stays within it (plan 6.10, "Cost"; the
/// user's decision of 2026-12-11). A mutant they do not kill survives and
/// is to be killed by a cheap test or explained.
pub const MUTANT_CPU_US: u64 = 200_000;

/// [`capped_by`] with no test a mutant's own: cheapest first alone.
#[cfg(test)]
pub fn capped(targets: &[Target], cpu_us: &[u64], cap_us: u64) -> Vec<Target> {
    capped_by(targets, cpu_us, cap_us, &|_, _| false)
}

/// `targets` with the covering tests each may run: those for which
/// `own(target, test)` holds first, then the others, cheapest first within
/// each and ties in their order, as many as stay within `cap_us` in sum,
/// and the first always. A test without a cost is dropped. The start of a
/// test process is not counted: the tests a mutant keeps run in one
/// process per program ([`batches`]). Own tests first is decision U19-E1:
/// the unit tests next to the mutated code are cheap and aimed at it,
/// while the order by cost alone is a lottery among the hundreds of tests
/// of a few ms that reach a line of a core crate.
pub fn capped_by(
    targets: &[Target],
    cpu_us: &[u64],
    cap_us: u64,
    own: &dyn Fn(&Target, usize) -> bool,
) -> Vec<Target> {
    targets
        .iter()
        .map(|target| {
            let mut costed: Vec<(u64, usize)> = target
                .covering
                .iter()
                .filter_map(|test| cpu_us.get(*test).map(|cost| (*cost, *test)))
                .collect();
            costed.sort_by_key(|(cost, test)| (!own(target, *test), *cost));
            let mut spent = 0_u64;
            let covering = costed
                .iter()
                .enumerate()
                .take_while(|(index, (cost, _))| {
                    spent = spent.saturating_add(*cost);
                    *index == 0 || spent <= cap_us
                })
                .map(|(_, (_, test))| *test)
                .collect();
            Target {
                id: target.id,
                covering,
            }
        })
        .collect()
}

/// Whether `test`, named `<package>/<program>::<path>`, is a unit test of
/// the file at `path` of `package`: one in the `tests` module of the
/// file's module, which is the file's path below `src/` (`lib.rs` and
/// `main.rs` the crate's root, `mod.rs` its directory), or in the sibling
/// module `<module>_tests` beside a module that is not the root.
pub fn own_test(path: &str, package: &str, test: &str) -> bool {
    let Some(file) = path
        .split_once("/src/")
        .map(|(_, file)| file)
        .or_else(|| path.strip_prefix("src/"))
    else {
        return false;
    };
    let Some(file) = file.strip_suffix(".rs") else {
        return false;
    };
    let module = match file.rsplit_once('/') {
        Some((dir, "mod")) => dir.to_string(),
        _ if file == "lib" || file == "main" => String::new(),
        _ => file.to_string(),
    };
    let Some(rest) = test
        .strip_prefix(package)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|rest| rest.split_once("::"))
        .map(|(_, rest)| rest)
    else {
        return false;
    };
    if module.is_empty() {
        return rest.starts_with("tests::");
    }
    let module = module.replace('/', "::");
    // The `tests` module inside the file's module, or a sibling module
    // named after it with `_tests` (U28-E1).
    rest.starts_with(&format!("{module}::tests::"))
        || rest.starts_with(&format!("{module}_tests::"))
}

/// The test processes of the mutant runs: each mutant's covering tests
/// grouped by program, a test of a `serial:<group>` alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batches {
    /// Each batch's tests, ascending; a batch is the same for every mutant
    /// that runs exactly these tests.
    pub batches: Vec<Vec<usize>>,
    /// The batches of each mutant, in the order of its programs.
    pub of: Vec<Vec<usize>>,
}

/// The batches of `targets`, whose tests have the programs `programs` and
/// the serial groups `serial` (both indexed by test). A test missing from
/// `programs` is dropped.
pub fn batches(targets: &[Target], programs: &[usize], serial: &[Option<usize>]) -> Batches {
    let mut numbered: BTreeMap<Vec<usize>, usize> = BTreeMap::new();
    let mut batches = Vec::new();
    let of = targets
        .iter()
        .map(|target| {
            let mut groups: BTreeMap<(usize, Option<usize>), Vec<usize>> = BTreeMap::new();
            for &test in &target.covering {
                let Some(&program) = programs.get(test) else {
                    continue;
                };
                let alone = serial.get(test).copied().flatten().map(|_| test);
                groups.entry((program, alone)).or_default().push(test);
            }
            groups
                .into_values()
                .map(|mut tests| {
                    tests.sort_unstable();
                    tests.dedup();
                    *numbered.entry(tests.clone()).or_insert_with(|| {
                        batches.push(tests);
                        batches.len() - 1
                    })
                })
                .collect()
        })
        .collect();
    Batches { batches, of }
}

/// The baseline of a batch of `tests`: their CPU and wall times added,
/// the largest of their peaks. A test without a baseline adds nothing.
pub fn joined(baselines: &[Baseline], tests: &[usize]) -> Baseline {
    tests.iter().filter_map(|test| baselines.get(*test)).fold(
        Baseline {
            cpu_us: 0,
            wall_us: 0,
            peak: 0,
        },
        |sum, one| Baseline {
            cpu_us: sum.cpu_us.saturating_add(one.cpu_us),
            wall_us: sum.wall_us.saturating_add(one.wall_us),
            peak: sum.peak.max(one.peak),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutants::exclude::Exclusions;
    use crate::mutants::metadata::Target as Root;

    fn executable(package: &str, kind: &str, target: &str) -> Executable {
        Executable {
            package: package.to_string(),
            kind: kind.to_string(),
            target: target.to_string(),
            path: format!("/b/{target}-{kind}"),
        }
    }

    fn package(dir: &str) -> Package {
        Package {
            name: format!("n-{dir}"),
            dir: dir.to_string(),
            targets: Vec::<Root>::new(),
            depends: Vec::new(),
            variables: Vec::new(),
        }
    }

    // spec: none - phase plan E0, 6.10: "*`--unit`*: only the library
    // unit-test programs are asked"; in `--changed` "only the test programs
    // of packages that depend on a changed package ... or are one, are
    // asked"; `--crate` and `--file` ask "only the test programs that can
    // reach them".
    #[test]
    fn the_programs_asked_follow_the_askers_and_unit() {
        let built = [
            executable("a", "lib", "a"),
            executable("a", "test", "it"),
            executable("b", "bin", "b"),
            executable("b", "lib", "b"),
            executable("", "lib", "root"),
        ];
        let packages = [package(""), package("a"), package("b")];
        let names = |chosen: Vec<(usize, &Executable)>| -> Vec<(usize, String)> {
            chosen
                .into_iter()
                .map(|(index, program)| (index, format!("{}-{}", program.target, program.kind)))
                .collect()
        };
        assert_eq!(
            names(programs(&built, &packages, None, false).unwrap()),
            [
                (1, "a-lib".to_string()),
                (1, "it-test".to_string()),
                (2, "b-bin".to_string()),
                (2, "b-lib".to_string()),
                (0, "root-lib".to_string()),
            ]
        );
        assert_eq!(
            names(programs(&built, &packages, None, true).unwrap()),
            [
                (1, "a-lib".to_string()),
                (2, "b-lib".to_string()),
                (0, "root-lib".to_string()),
            ]
        );
        let askers = BTreeSet::from(["b".to_string(), String::new()]);
        assert_eq!(
            names(programs(&built, &packages, Some(&askers), false).unwrap()),
            [
                (2, "b-bin".to_string()),
                (2, "b-lib".to_string()),
                (0, "root-lib".to_string()),
            ]
        );
        assert_eq!(
            programs(&built, &packages[1..], None, false),
            Err("the test program /b/root-lib belongs to no package of the workspace".to_string())
        );
    }

    fn special(test: &str, kind: Kind) -> Special {
        Special {
            test: test.to_string(),
            kind,
        }
    }

    // spec: none - phase plan E0, 6.10, "Tests and `mutants-tests.tsv`":
    // "kind `skip`, not run"; "kind `serial:<group>`, never run beside
    // another test of the same group"; a row that names no test of a
    // program the run asks is stale and fails the run, so the list cannot
    // keep a test that no longer exists.
    #[test]
    fn skipped_tests_go_serial_ones_are_grouped_and_a_stale_row_fails() {
        let prefixes = ["a/a".to_string(), "a/it".to_string()];
        let listed = [
            vec!["t::one".to_string(), "t::two".to_string()],
            vec!["three".to_string(), "four".to_string()],
        ];
        let specials = [
            special("a/a::t::two", Kind::Skip),
            special("a/it::four", Kind::Serial("z".to_string())),
            special("a/a::t::one", Kind::Serial("y".to_string())),
            special("a/it::three", Kind::Serial("z".to_string())),
            special("b/b::gone", Kind::Skip),
        ];
        let planned: Vec<(usize, String, Option<usize>)> = tests(&prefixes, &listed, &specials)
            .unwrap()
            .into_iter()
            .map(|test| (test.program, test.path, test.serial))
            .collect();
        assert_eq!(
            planned,
            [
                (0, "t::one".to_string(), Some(0)),
                (1, "three".to_string(), Some(1)),
                (1, "four".to_string(), Some(1)),
            ]
        );
        let plain: Vec<usize> = tests(&prefixes, &listed, &[])
            .unwrap()
            .iter()
            .map(|test| test.program)
            .collect();
        assert_eq!(plain, [0, 0, 1, 1]);
        let stale = [special("a/it::five", Kind::Skip)];
        assert_eq!(
            tests(&prefixes, &listed, &stale).map(|tests| tests.len()),
            Err(
                "tools/xtask/mutants-tests.tsv names the test `a/it::five`, which its program does not list"
                    .to_string()
            )
        );
    }

    const TEXT: &str =
        "pub fn over(n: u32) -> bool {\n    n > 64\n}\n\npub fn one() -> u32 {\n    1\n}\n";

    fn prepared() -> Vec<Prepared> {
        let packages = [Package {
            name: "a".to_string(),
            dir: "a".to_string(),
            targets: vec![Root {
                kinds: vec!["lib".to_string()],
                path: "a/src/lib.rs".to_string(),
            }],
            depends: Vec::new(),
            variables: Vec::new(),
        }];
        let read = |path: &str| (path == "a/src/lib.rs").then(|| TEXT.to_string());
        crate::mutants::prepare::prepare(&packages, &read, &Exclusions::default(), &BTreeMap::new())
            .unwrap()
    }

    // spec: none - phase plan E0, 6.10: `--changed` mutates "the lines that
    // differ", `--full` every line; "A mutant that no test reaches survives
    // without a run (`unreached`)"; a mutant the build loop removed counts
    // as unviable, by how it was found; a mutant is named
    // `<file>:<line>:<column>: <genre>: <what>`.
    #[test]
    fn the_mutants_in_scope_get_their_covering_tests() {
        let all = prepared();
        let mutants_of = |line: usize| -> Vec<u32> {
            all.iter()
                .flat_map(|file| &file.copy.mutants)
                .filter(|mutant| mutant.line == line)
                .map(|mutant| mutant.local)
                .collect()
        };
        let (two, six) = (mutants_of(2), mutants_of(6));
        assert!(!two.is_empty() && !six.is_empty(), "{:?}", all);
        let key = switch::key("a/src/lib.rs");
        let removed = *two.first().unwrap();
        let removals = BTreeMap::from([(("a/src/lib.rs".to_string(), removed), Removal::Search)]);
        let reached = [
            BTreeSet::from([(key, *two.last().unwrap())]),
            BTreeSet::new(),
            BTreeSet::from([(key, *two.last().unwrap()), (key + 1, 0)]),
        ];
        let scope = BTreeMap::from([(
            "a/src/lib.rs".to_string(),
            ("a".to_string(), Some(BTreeSet::from([2]))),
        )]);
        let (tested, targets) = mutants(&all, &scope, &removals, &reached);
        assert_eq!(tested.len(), two.len());
        let first = tested.first().unwrap();
        assert_eq!(
            (
                first.outcome,
                first.package.as_str(),
                first.file.as_str(),
                first.line
            ),
            (Outcome::Unviable(Removal::Search), "a", "a/src/lib.rs", 2)
        );
        let mutant = all
            .iter()
            .flat_map(|file| &file.copy.mutants)
            .find(|mutant| mutant.local == removed)
            .unwrap();
        assert_eq!(
            first.name,
            format!(
                "a/src/lib.rs:2:{}: {}: {}",
                mutant.column,
                mutant.genre.name(),
                mutant.what
            )
        );
        assert_eq!(first.genre, mutant.genre.name());
        assert_eq!(targets.len(), two.len() - 1);
        for (index, target) in &targets {
            let entry = tested.get(*index).unwrap();
            assert_eq!(entry.outcome, Outcome::Unreached);
            assert_eq!(target.id.0, key);
            let last = target.id.1 == *two.last().unwrap();
            assert_eq!(target.covering, if last { vec![0, 2] } else { vec![] });
        }
        let whole = BTreeMap::from([("a/src/lib.rs".to_string(), ("a".to_string(), None))]);
        let (tested, targets) = mutants(&all, &whole, &BTreeMap::new(), &reached);
        let count = all
            .iter()
            .map(|file| file.copy.mutants.len())
            .sum::<usize>();
        assert_eq!((tested.len(), targets.len()), (count, count));
        assert!(tested.len() >= two.len() + six.len());
        let other = BTreeMap::from([("b/src/lib.rs".to_string(), ("b".to_string(), None))]);
        assert_eq!(mutants(&all, &other, &BTreeMap::new(), &reached).0, []);
    }

    // spec: none - phase plan E0, 6.10, "Cost": a mutant that is killed
    // costs its first failing test, one that survives all its covering
    // tests; the bounds are the sums of the cheapest covering test and of
    // all of them (A19a step 7b, where a run took hours against minutes).
    #[test]
    fn the_bounds_of_the_mutant_runs_are_the_cheapest_and_all_covering_tests() {
        let target = |covering: &[usize]| Target {
            id: (1, 0),
            covering: covering.to_vec(),
        };
        let cpu = [30, 5, 200];
        assert_eq!(bounds(&[], &cpu), (0, 0));
        assert_eq!(bounds(&[target(&[])], &cpu), (0, 0));
        assert_eq!(bounds(&[target(&[0, 2])], &cpu), (30, 230));
        assert_eq!(
            bounds(&[target(&[0, 1, 2]), target(&[2]), target(&[])], &cpu),
            (5 + 200, 235 + 200)
        );
        // A test without a cost is left out, not counted as free.
        assert_eq!(bounds(&[target(&[1, 7])], &cpu), (5, 5));
    }

    // spec: none - phase plan E0, 6.10, "Cost": "The cap counts the
    // tests' own CPU time, not the start of a process, since the tests a
    // mutant keeps run together." The coverage pass runs each program
    // `STARTS` times with no test; a test's own time is its time less the
    // least of its program's starts, and never below 0. A program whose
    // start was not measured keeps its tests' whole times.
    #[test]
    fn a_tests_own_cpu_time_is_its_time_less_its_programs_least_start() {
        let at = |program: usize, path: &str| Planned {
            program,
            path: path.to_string(),
            serial: None,
        };
        let runs = starts(2);
        assert_eq!(runs.len(), 2 * STARTS);
        assert!(
            runs.iter()
                .all(|run| run.path == START && run.serial.is_none())
        );
        assert_eq!(
            runs.iter().map(|run| run.program).collect::<Vec<_>>(),
            [0, 0, 0, 1, 1, 1]
        );
        // No test path holds a space, so `--exact` selects none with it.
        assert!(START.contains(' '));
        let tests = [at(0, "t::a"), at(0, "t::b"), at(1, "t::c"), at(2, "t::d")];
        let measured = [3_000, 2_400, 9_000, 4_000];
        // Program 0 starts in 2,600, 2,500 and 2,700 µs; program 1 in
        // 1,000; program 2 is not measured.
        let started = [(0, 2_600), (0, 2_500), (1, 1_000), (0, 2_700)];
        assert_eq!(
            own_cpu(&tests, &measured, &started),
            [3_000 - 2_500, 0, 9_000 - 1_000, 4_000]
        );
        assert_eq!(own_cpu(&tests, &measured, &[]), measured);
        // The report line names the programs measured and the range of
        // their least starts.
        assert_eq!(
            start_line(&started),
            "mutants: the start of 2 programs, not counted under the cap: 1000 to 2500 µs of CPU"
        );
        assert_eq!(
            start_line(&[]),
            "mutants: the start of 0 programs, not counted under the cap: 0 to 0 µs of CPU"
        );
    }

    // spec: none - phase plan E0, 6.10, "Cost": the coverage table names
    // each test with its CPU and wall time, its peak and the number of
    // mutants it reached, so that the tests that make a run slow can be
    // found (A19a step 7b).
    #[test]
    fn the_coverage_table_has_a_row_per_test_with_its_cost_and_reach() {
        let names = ["a/b::c".to_string(), "a/b::d".to_string()];
        let baselines = [
            Baseline {
                cpu_us: 1_500,
                wall_us: 2_000,
                peak: 4_096,
            },
            Baseline {
                cpu_us: 7,
                wall_us: 9,
                peak: 0,
            },
        ];
        let target = |covering: &[usize]| Target {
            id: (1, 0),
            covering: covering.to_vec(),
        };
        let targets = [target(&[0, 1]), target(&[1]), target(&[])];
        assert_eq!(
            table(&names, &baselines, &targets),
            "test\tcpu_us\twall_us\tpeak\treached\n\
             a/b::c\t1500\t2000\t4096\t1\n\
             a/b::d\t7\t9\t0\t2\n"
        );
        assert_eq!(
            table(&[], &[], &targets),
            "test\tcpu_us\twall_us\tpeak\treached\n"
        );
    }

    // spec: none - phase plan E0, 6.10, "Cost" (the user's decision of
    // 2026-12-11): a mutant is run against its covering tests cheapest
    // first, as long as their CPU time stays within the cap; the cheapest
    // one is always kept, a test without a cost is dropped, and ties keep
    // the order of the tests.
    #[test]
    fn a_mutant_keeps_its_cheapest_covering_tests_within_the_cap() {
        let target = |covering: &[usize]| Target {
            id: (3, 4),
            covering: covering.to_vec(),
        };
        let cpu = [120, 50, 90, 50, 400];
        let kept = |covering: &[usize], cap: u64| {
            capped(&[target(covering)], &cpu, cap)
                .first()
                .map(|found| found.covering.clone())
                .unwrap_or_default()
        };
        // 50 + 50 + 90 = 190 <= 200; adding 120 would be 310.
        assert_eq!(kept(&[0, 1, 2, 3, 4], 200), [1, 3, 2]);
        assert_eq!(kept(&[0, 1, 2, 3, 4], 190), [1, 3, 2]);
        assert_eq!(kept(&[0, 1, 2, 3, 4], 189), [1, 3]);
        assert_eq!(kept(&[0, 1, 2, 3, 4], 100), [1, 3]);
        assert_eq!(kept(&[0, 1, 2, 3, 4], 99), [1]);
        // The cheapest test runs even when it alone passes the cap.
        assert_eq!(kept(&[4, 0], 10), [0]);
        assert_eq!(kept(&[4, 9], 10), [4]);
        assert_eq!(kept(&[], 10), Vec::<usize>::new());
        assert_eq!(kept(&[9], 10), Vec::<usize>::new());
        let both = capped(&[target(&[0]), target(&[2, 1])], &cpu, 1_000);
        assert_eq!(both, [target(&[0]), target(&[1, 2])]);
    }

    // spec: none - phase plan E0, 6.10, "Cost", as changed by decision
    // U19-E1: the unit tests of the mutated file's own module come first,
    // cheapest first among them, then the other covering tests cheapest
    // first, all within the one cap.
    #[test]
    fn a_mutant_keeps_the_unit_tests_of_its_own_file_first() {
        let target = Target {
            id: (3, 4),
            covering: vec![0, 1, 2, 3],
        };
        let cpu = [50, 120, 90, 100];
        let kept = |own: &[usize], cap: u64| {
            capped_by(std::slice::from_ref(&target), &cpu, cap, &|_, test| {
                own.contains(&test)
            })
            .first()
            .map(|found| found.covering.clone())
            .unwrap_or_default()
        };
        // Alone by cost: 50 + 90 = 140; with 100, 240 > 200.
        assert_eq!(kept(&[], 200), [0, 2]);
        // Own first: 100 + 120 = 220 > 200; the first is always kept.
        assert_eq!(kept(&[1, 3], 200), [3]);
        assert_eq!(kept(&[1, 3], 220), [3, 1]);
        // 120, then 50: 170; then 90 would be 260.
        assert_eq!(kept(&[1], 200), [1, 0]);
        assert_eq!(kept(&[1], 100), [1]);
    }

    // spec: none - phase plan E0, 6.10, "Cost", as changed by decision
    // U28-E1: a file's unit tests may stand in a sibling module named after
    // it with `_tests` (pdf-syntax mounts `xref_tests.rs` beside `xref.rs`);
    // those are its own too, and no other module's.
    #[test]
    fn a_unit_test_is_its_files_own_when_it_lies_in_the_files_sibling_tests_module() {
        let xref = "crates/pdf-syntax/src/xref.rs";
        assert!(own_test(
            xref,
            "pdf-syntax",
            "pdf-syntax/pdf_syntax::xref_tests::a"
        ));
        assert!(own_test("crates/a/src/b/c.rs", "a", "a/a::b::c_tests::t"));
        assert!(own_test("crates/a/src/b/mod.rs", "a", "a/a::b_tests::t"));
        assert!(!own_test(
            xref,
            "pdf-syntax",
            "pdf-syntax/pdf_syntax::lexer_tests::a"
        ));
        assert!(!own_test(
            xref,
            "pdf-syntax",
            "pdf-syntax/pdf_syntax::xref_testsx::a"
        ));
        assert!(!own_test(
            xref,
            "pdf-syntax",
            "pdf-syntax/pdf_syntax::xref_tests"
        ));
        assert!(!own_test("crates/a/src/b/c.rs", "a", "a/a::c_tests::t"));
        assert!(!own_test("crates/a/src/lib.rs", "a", "a/a::_tests::t"));
    }

    // spec: none - phase plan E0, 6.10, "Cost", as changed by decision
    // U19-E1: a test is the file's own when it is of the file's package
    // and lies in the `tests` module of the file's module, as
    // `<package>/<program>::<module>::tests::…`.
    #[test]
    fn a_unit_test_is_its_files_own_when_it_lies_in_the_files_tests_module() {
        let store = "crates/pdf-doc/src/store.rs";
        assert!(own_test(
            store,
            "pdf-doc",
            "pdf-doc/pdf_doc::store::tests::a"
        ));
        assert!(own_test(
            store,
            "pdf-doc",
            "pdf-doc/pdf_doc::store::tests::b::c"
        ));
        assert!(!own_test(store, "pdf-doc", "pdf-doc/store::a"));
        assert!(!own_test(store, "pdf-doc", "pdf-doc/store::tests::a"));
        assert!(!own_test(
            store,
            "pdf-doc",
            "pdf-doc/pdf_doc::meta::tests::a"
        ));
        assert!(!own_test(store, "pdf-doc", "pdf-doc/pdf_doc::store::a"));
        assert!(!own_test(
            store,
            "pdf-doc",
            "pdf-doc/pdf_doc::store::testsx::a"
        ));
        assert!(!own_test(
            store,
            "pdf-doc",
            "pdf-io/pdf_io::store::tests::a"
        ));
        assert!(!own_test(
            store,
            "pdf-doc",
            "pdf-docs/pdf_doc::store::tests::a"
        ));
        let select = "tools/xtask/src/mutants/select.rs";
        assert!(own_test(
            select,
            "xtask",
            "xtask/xtask::mutants::select::tests::a"
        ));
        assert!(own_test(
            select,
            "xtask",
            "xtask/bin.xtask::mutants::select::tests::a"
        ));
        assert!(!own_test(select, "xtask", "xtask/xtask::select::tests::a"));
        assert!(own_test("crates/a/src/b/mod.rs", "a", "a/a::b::tests::t"));
        assert!(own_test("crates/a/src/lib.rs", "a", "a/a::tests::t"));
        assert!(own_test("crates/a/src/main.rs", "a", "a/bin.a::tests::t"));
        assert!(!own_test("crates/a/src/lib.rs", "a", "a/a::b::tests::t"));
        assert!(!own_test("crates/a/build.rs", "a", "a/a::tests::t"));
    }

    // spec: none - phase plan E0, 6.10, "Cost": the tests a mutant keeps
    // run in one process per program, a test of a serial group alone, and
    // mutants that run the same tests share the batch.
    #[test]
    fn a_mutant_runs_its_tests_in_one_process_per_program() {
        let target = |covering: &[usize]| Target {
            id: (1, 2),
            covering: covering.to_vec(),
        };
        let programs = [0, 0, 1, 0, 1];
        let serial = [None, None, None, Some(0), None];
        let found = batches(
            &[
                target(&[1, 3, 2, 0]),
                target(&[1, 0, 1]),
                target(&[4, 2]),
                target(&[]),
                target(&[9, 4]),
            ],
            &programs,
            &serial,
        );
        assert_eq!(
            found,
            Batches {
                batches: vec![vec![0, 1], vec![3], vec![2], vec![2, 4], vec![4]],
                of: vec![vec![0, 1, 2], vec![0], vec![3], vec![], vec![4]],
            }
        );
    }

    // spec: none - phase plan E0, 6.10, "Cost": a batch's limits are taken
    // from its tests' coverage runs, which it runs one after another in
    // one process.
    #[test]
    fn a_batch_takes_the_sum_of_its_times_and_the_largest_peak() {
        let baseline = |cpu_us, wall_us, peak| Baseline {
            cpu_us,
            wall_us,
            peak,
        };
        let baselines = [baseline(10, 100, 5), baseline(20, 50, 9), baseline(7, 3, 2)];
        assert_eq!(joined(&baselines, &[0, 1]), baseline(30, 150, 9));
        assert_eq!(joined(&baselines, &[2, 0, 9]), baseline(17, 103, 5));
        assert_eq!(joined(&baselines, &[]), baseline(0, 0, 0));
    }
}
