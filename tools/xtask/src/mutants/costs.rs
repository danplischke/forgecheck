//! The recorded CPU cost of each test, by which a mutant's covering tests
//! are chosen under the cap. Phase plan E0, 6.10, "Cost", as changed in
//! step A20: the choice must be the same for the same tree, so it cannot
//! come from the times measured in the run itself, which vary from run to
//! run; it comes from `mutants-costs.tsv`, which is part of the tree.
//! Nothing here runs a program.
//!
//! The list is tab-separated with the header `test`, `cpu_us`: a test,
//! named `<package>/<program>::<path>`, and the CPU time in µs of its run
//! in the pass without traces. `mutants --costs` writes it from the coverage table
//! of the last run ([`merge`]).

use super::runner::Target;
use std::collections::{BTreeMap, BTreeSet};

/// Where the list lives, from the root of the tree.
pub const COSTS_FILE: &str = "tools/xtask/mutants-costs.tsv";

/// The header line of the list.
pub const HEADER: &str = "test\tcpu_us";

/// A recorded cost is kept while the measured one is within this factor
/// of it, either way, so that the list changes only when a test's cost
/// has changed and not with the noise of each run.
pub const DRIFT: u64 = 2;

/// Reads the list.
///
/// # Errors
///
/// The first line that is not a row, or names a test a second time, with
/// its 1-based number.
pub fn read(text: &str) -> Result<BTreeMap<String, u64>, String> {
    let mut costs = BTreeMap::new();
    for (number, line) in (1_usize..).zip(text.lines()) {
        if number == 1 {
            if line != HEADER {
                return Err(format!("line 1: the header is not `{HEADER}`"));
            }
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let [test, cost] = fields.as_slice() else {
            return Err(format!("line {number}: {} fields, not 2", fields.len()));
        };
        let Ok(cost) = cost.parse::<u64>() else {
            return Err(format!(
                "line {number}: the cost {cost:?} is not a whole number of µs"
            ));
        };
        if !program(test).contains('/') || !test.contains("::") {
            return Err(format!(
                "line {number}: the test {test:?} is not `<package>/<program>::<path>`"
            ));
        }
        if costs.insert((*test).to_string(), cost).is_some() {
            return Err(format!(
                "line {number}: the test `{test}` has a row already"
            ));
        }
    }
    Ok(costs)
}

/// The list's text for `costs`, ordered by test.
pub fn write(costs: &BTreeMap<String, u64>) -> String {
    let mut text = format!("{HEADER}\n");
    for (test, cost) in costs {
        text.push_str(&format!("{test}\t{cost}\n"));
    }
    text
}

/// The costs by test of the coverage table `coverage.tsv` that a run
/// writes ([`super::select::table`]).
///
/// # Errors
///
/// The first line that is not a row of the table, with its 1-based number.
pub fn measured(text: &str) -> Result<BTreeMap<String, u64>, String> {
    let mut costs = BTreeMap::new();
    for (number, line) in (1_usize..).zip(text.lines()) {
        if number == 1 {
            if line != "test\tcpu_us\twall_us\tpeak\treached" {
                return Err("line 1: not the header of a coverage table".to_string());
            }
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let row = match fields.as_slice() {
            [test, cpu, rest @ ..] if rest.len() == 3 => cpu
                .parse::<u64>()
                .ok()
                .map(|cpu| ((*test).to_string(), cpu)),
            _ => None,
        };
        let Some((test, cpu)) = row else {
            return Err(format!(
                "line {number}: not a row of a coverage table: {line:?}"
            ));
        };
        costs.insert(test, cpu);
    }
    Ok(costs)
}

/// The cost by which each test of `names` is chosen: the recorded one,
/// and for a test without one its cost `measured` in this run; and the
/// indices of the tests without a recorded cost.
pub fn chosen(
    names: &[String],
    measured: &[u64],
    recorded: &BTreeMap<String, u64>,
) -> (Vec<u64>, Vec<usize>) {
    let mut missing = Vec::new();
    let cost = (0_usize..)
        .zip(names.iter().zip(measured))
        .map(|(index, (name, measured))| {
            recorded.get(name).copied().unwrap_or_else(|| {
                missing.push(index);
                *measured
            })
        })
        .collect();
    (cost, missing)
}

/// Of the tests `missing` (indices into `names`), the names of those that
/// reach a mutant of `targets`, ascending: they decide which tests a
/// mutant runs, by a cost that is not recorded (`MU010`).
pub fn reaching(names: &[String], missing: &[usize], targets: &[Target]) -> Vec<String> {
    let reached: BTreeSet<usize> = targets
        .iter()
        .flat_map(|target| target.covering.iter().copied())
        .collect();
    let named: BTreeSet<&String> = missing
        .iter()
        .filter(|test| reached.contains(test))
        .filter_map(|test| names.get(*test))
        .collect();
    named.into_iter().cloned().collect()
}

/// What [`merge`] made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Merged {
    /// The new list.
    pub costs: BTreeMap<String, u64>,
    /// Tests that had no row.
    pub added: usize,
    /// Rows whose cost moved by more than [`DRIFT`].
    pub changed: usize,
    /// Rows of a program that the run asked, naming a test it no longer
    /// has.
    pub dropped: usize,
}

/// The list `recorded` brought up to the costs `measured` in a run: a test
/// without a row gets one, a row whose measured cost lies more than a
/// factor [`DRIFT`] from it takes the measured cost, and a row of a
/// program the run asked that names a test the run did not have goes;
/// every other row stays as it is.
pub fn merge(recorded: &BTreeMap<String, u64>, measured: &BTreeMap<String, u64>) -> Merged {
    let asked: BTreeSet<&str> = measured.keys().map(|test| program(test)).collect();
    let mut merged = Merged::default();
    for (test, old) in recorded {
        if asked.contains(program(test)) && !measured.contains_key(test) {
            merged.dropped += 1;
        } else {
            merged.costs.insert(test.clone(), *old);
        }
    }
    for (test, new) in measured {
        match merged.costs.get_mut(test) {
            None => {
                merged.costs.insert(test.clone(), *new);
                merged.added += 1;
            }
            Some(old) => {
                if *new > old.saturating_mul(DRIFT) || new.saturating_mul(DRIFT) < *old {
                    *old = *new;
                    merged.changed += 1;
                }
            }
        }
    }
    merged
}

/// The program `<package>/<program>` of a test's name.
fn program(test: &str) -> &str {
    test.split_once("::").map_or(test, |(program, _)| program)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn costs(rows: &[(&str, u64)]) -> BTreeMap<String, u64> {
        rows.iter()
            .map(|(test, cost)| ((*test).to_string(), *cost))
            .collect()
    }

    // spec: none - phase plan E0, 6.10, "Cost", as changed in step A20:
    // the list is `test`, `cpu_us` under its header; a row that is not a
    // test and a whole number, and a test named twice, are refused with
    // the line, as in `mutants-tests.tsv`.
    #[test]
    fn the_list_is_read_and_a_bad_row_is_refused_with_its_line() {
        let text = "test\tcpu_us\na/a::t::one\t120\n\na/it::two\t0\n";
        assert_eq!(
            read(text),
            Ok(costs(&[("a/a::t::one", 120), ("a/it::two", 0)]))
        );
        assert_eq!(read("test\tcpu_us\n"), Ok(BTreeMap::new()));
        assert_eq!(read(""), Ok(BTreeMap::new()));
        assert_eq!(
            read("test\tcost\n"),
            Err("line 1: the header is not `test\tcpu_us`".to_string())
        );
        assert_eq!(
            read("test\tcpu_us\na/a::t\t12\tx\n"),
            Err("line 2: 3 fields, not 2".to_string())
        );
        assert_eq!(
            read("test\tcpu_us\na/a::t\t-1\n"),
            Err("line 2: the cost \"-1\" is not a whole number of µs".to_string())
        );
        assert_eq!(
            read("test\tcpu_us\nt\t1\n"),
            Err("line 2: the test \"t\" is not `<package>/<program>::<path>`".to_string())
        );
        // Each half alone is not enough: a program without a path, and a
        // path without a package.
        assert_eq!(
            read("test\tcpu_us\na/a\t1\n"),
            Err("line 2: the test \"a/a\" is not `<package>/<program>::<path>`".to_string())
        );
        assert_eq!(
            read("test\tcpu_us\na::t\t1\n"),
            Err("line 2: the test \"a::t\" is not `<package>/<program>::<path>`".to_string())
        );
        assert_eq!(
            read("test\tcpu_us\na/a::t\t1\na/a::t\t2\n"),
            Err("line 3: the test `a/a::t` has a row already".to_string())
        );
    }

    // spec: none - phase plan E0, 6.10, "Cost", as changed in step A20:
    // `--costs` writes the list ordered by test, so that a new row is one
    // line of a diff; what it writes reads back the same.
    #[test]
    fn the_list_is_written_in_order_and_reads_back() {
        let list = costs(&[("b/b::z", 7), ("a/a::t::one", 120)]);
        let text = write(&list);
        assert_eq!(text, "test\tcpu_us\na/a::t::one\t120\nb/b::z\t7\n");
        assert_eq!(read(&text), Ok(list));
        assert_eq!(write(&BTreeMap::new()), "test\tcpu_us\n");
    }

    // spec: none - phase plan E0, 6.10, "Cost": the coverage table a run
    // writes, `test`, `cpu_us`, `wall_us`, `peak`, `reached`, gives each
    // test's measured CPU time; anything else is refused with its line.
    #[test]
    fn the_measured_costs_come_from_the_coverage_table() {
        let table = "test\tcpu_us\twall_us\tpeak\treached\n\
                     a/b::c\t1500\t2000\t4096\t1\n\
                     a/b::d\t7\t9\t0\t2\n";
        assert_eq!(
            measured(table),
            Ok(costs(&[("a/b::c", 1_500), ("a/b::d", 7)]))
        );
        assert_eq!(
            measured("test\tcpu_us\n"),
            Err("line 1: not the header of a coverage table".to_string())
        );
        assert_eq!(
            measured("test\tcpu_us\twall_us\tpeak\treached\na/b::c\tx\t1\t1\t1\n"),
            Err("line 2: not a row of a coverage table: \"a/b::c\\tx\\t1\\t1\\t1\"".to_string())
        );
        assert_eq!(
            measured("test\tcpu_us\twall_us\tpeak\treached\na/b::c\t1\t1\t1\n"),
            Err("line 2: not a row of a coverage table: \"a/b::c\\t1\\t1\\t1\"".to_string())
        );
    }

    // spec: none - phase plan E0, 6.10, "Cost", as changed in step A20: a
    // test is chosen by its recorded cost whatever this run measured, so
    // the choice is the same in every run of the same tree; a test without
    // a row is chosen by its measured cost and named.
    #[test]
    fn a_recorded_cost_replaces_the_measured_one() {
        let names = [
            "a/a::one".to_string(),
            "a/a::two".to_string(),
            "a/a::three".to_string(),
        ];
        let recorded = costs(&[("a/a::two", 150_000), ("a/a::one", 10), ("b/b::x", 4)]);
        assert_eq!(
            chosen(&names, &[11, 199_000, 30], &recorded),
            (vec![10, 150_000, 30], vec![2])
        );
        assert_eq!(
            chosen(&names, &[11, 201_000, 33], &recorded),
            (vec![10, 150_000, 33], vec![2])
        );
        assert_eq!(
            chosen(&names, &[1, 2, 3], &BTreeMap::new()),
            (vec![1, 2, 3], vec![0, 1, 2])
        );
    }

    // spec: none - phase plan E0, 6.10, "Cost", as changed in step A20 (the
    // instability seen on `--full --crate sim`): with the costs recorded,
    // a covering test whose measured cost moves across the cap from run to
    // run is kept, or left out, in both runs alike.
    #[test]
    fn the_tests_under_the_cap_do_not_move_with_the_measured_costs() {
        let names = ["s/s::cheap".to_string(), "s/s::near".to_string()];
        let recorded = costs(&[("s/s::cheap", 20_000), ("s/s::near", 170_000)]);
        let target = Target {
            id: (1, 2),
            covering: vec![0, 1],
        };
        let kept = |measured: [u64; 2]| {
            let (cost, _) = chosen(&names, &measured, &recorded);
            super::super::select::capped(
                std::slice::from_ref(&target),
                &cost,
                super::super::select::MUTANT_CPU_US,
            )
        };
        let first = kept([25_000, 160_000]);
        let second = kept([22_000, 190_000]);
        assert_eq!(first, second);
        assert_eq!(
            first.first().map(|found| found.covering.clone()),
            Some(vec![0, 1])
        );
    }

    // spec: none - phase plan E0, 6.10, "Cost", as changed in step A20: a
    // test without a recorded cost is `MU010` only when it reaches a
    // mutant of the run, since only then does its cost choose anything.
    #[test]
    fn only_a_test_without_a_row_that_reaches_a_mutant_is_named() {
        let names = [
            "a/a::z".to_string(),
            "a/a::y".to_string(),
            "a/a::x".to_string(),
        ];
        let target = |covering: &[usize]| Target {
            id: (1, 0),
            covering: covering.to_vec(),
        };
        let targets = [target(&[0, 1]), target(&[0]), target(&[])];
        assert_eq!(
            reaching(&names, &[0, 1, 2], &targets),
            ["a/a::y".to_string(), "a/a::z".to_string()]
        );
        assert_eq!(reaching(&names, &[2], &targets), Vec::<String>::new());
        assert_eq!(reaching(&names, &[1, 7], &targets), ["a/a::y".to_string()]);
    }

    // spec: none - phase plan E0, 6.10, "Cost", as changed in step A20:
    // `--costs` adds a row for each new test, replaces a cost only when
    // the measured one lies more than a factor of two from it (either
    // way), drops the row of a test that a program the run asked no longer
    // has, and keeps the rows of programs the run did not ask.
    #[test]
    fn merging_adds_new_tests_follows_real_drift_and_drops_gone_tests() {
        let recorded = costs(&[
            ("a/a::half", 100),
            ("a/a::double", 100),
            ("a/a::below", 100),
            ("a/a::above", 100),
            ("a/a::zero", 0),
            ("a/a::gone", 5),
            ("a/it::kept", 9),
            ("b/b::other", 3),
        ]);
        let measured = costs(&[
            ("a/a::half", 50),
            ("a/a::double", 200),
            ("a/a::below", 49),
            ("a/a::above", 201),
            ("a/a::zero", 0),
            ("a/a::new", 77),
            ("a/it::kept", 9),
        ]);
        assert_eq!(
            merge(&recorded, &measured),
            Merged {
                costs: costs(&[
                    ("a/a::half", 100),
                    ("a/a::double", 100),
                    ("a/a::below", 49),
                    ("a/a::above", 201),
                    ("a/a::zero", 0),
                    ("a/a::new", 77),
                    ("a/it::kept", 9),
                    ("b/b::other", 3),
                ]),
                added: 1,
                changed: 2,
                dropped: 1,
            }
        );
        // From nothing, every measured test is added.
        let fresh = merge(&BTreeMap::new(), &measured);
        assert_eq!(
            (fresh.costs, fresh.added),
            (measured.clone(), measured.len())
        );
        // A zero that becomes one is a real change.
        let one = merge(&costs(&[("a/a::zero", 0)]), &costs(&[("a/a::zero", 1)]));
        assert_eq!((one.costs, one.changed), (costs(&[("a/a::zero", 1)]), 1));
    }

    // spec: none - phase plan E0, 6.10, "Tests and `mutants-tests.tsv`": a
    // test is named `<package>/<program>::<path>`.
    #[test]
    fn the_program_of_a_test_is_the_part_before_the_first_separator() {
        assert_eq!(program("a/it::t::one"), "a/it");
        assert_eq!(program("a/it"), "a/it");
    }
}
