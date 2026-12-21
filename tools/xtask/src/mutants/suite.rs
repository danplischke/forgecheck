//! The tests of a mutant run: what each test program lists, and the
//! committed list of the tests that the run treats specially. Phase plan
//! E0, 6.10, "Tests and `mutants-tests.tsv`".
//!
//! The list is tab-separated with the header `test`, `kind`, `reason`. A
//! test is named `<package>/<program>::<path>`; kind `skip` means it is not
//! run, `serial:<group>` that it never runs beside another test of the
//! same group. The reason is for the reader and must be there.

use super::build::Executable;
use super::exclude::MIN_REASON;

/// Where the list lives, from the root of the tree.
pub const TESTS_FILE: &str = "tools/xtask/mutants-tests.tsv";

/// The header line of the list.
pub const HEADER: &str = "test\tkind\treason";

/// How the run treats a listed test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Not run.
    Skip,
    /// Never run beside another test of this group.
    Serial(String),
}

/// One row of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Special {
    /// `<package>/<program>::<path>`.
    pub test: String,
    /// How it is treated.
    pub kind: Kind,
}

/// The tests that `<program> --list --format terse` printed, in its order.
///
/// # Errors
///
/// A line that is not `<path>: test`, with its 1-based number.
pub fn listed(text: &str) -> Result<Vec<String>, String> {
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            line.strip_suffix(": test")
                .filter(|path| !path.is_empty() && !path.contains(char::is_whitespace))
                .map(str::to_string)
                .ok_or_else(|| format!("line {}: not `<path>: test`: {line:?}", index + 1))
        })
        .collect()
}

/// The prefix `<package>/<program>` of the tests of each program, in
/// order; `programs` pairs each with the name of its package. A program
/// is named by its target, a binary's unit tests as `bin.<target>`, since a
/// package may have a library and a binary of the same name (`corpus`,
/// `sim`, `xtask`).
///
/// # Errors
///
/// Two programs of a package with the same name.
pub fn prefixes(programs: &[(&str, &Executable)]) -> Result<Vec<String>, String> {
    let mut seen = std::collections::BTreeSet::new();
    programs
        .iter()
        .map(|(package, program)| {
            let name = match program.kind.as_str() {
                "bin" => format!("bin.{}", program.target),
                _ => program.target.clone(),
            };
            let prefix = format!("{package}/{name}");
            if seen.insert(prefix.clone()) {
                Ok(prefix)
            } else {
                Err(format!(
                    "two test programs of the package {package} are named {name}"
                ))
            }
        })
        .collect()
}

/// Reads the list of special tests.
///
/// # Errors
///
/// The first line that is not a row, or names a test a second time, with
/// its 1-based number.
pub fn special(text: &str) -> Result<Vec<Special>, String> {
    let mut rows: Vec<Special> = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let fail = |text: String| Err(format!("line {}: {text}", index + 1));
        if index == 0 {
            if line != HEADER {
                return fail(format!("the header is not `{HEADER}`"));
            }
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let [test, kind, reason] = fields.as_slice() else {
            return fail(format!("{} fields, not 3", fields.len()));
        };
        let kind = match (*kind, kind.strip_prefix("serial:")) {
            ("skip", _) => Kind::Skip,
            (_, Some(group)) => {
                let name = !group.is_empty()
                    && group
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
                if !name {
                    return fail(format!(
                        "the group {group:?} is not a name of letters, digits, `-` and `_`"
                    ));
                }
                Kind::Serial(group.to_string())
            }
            (other, None) => {
                return fail(format!(
                    "the kind {other:?} is not `skip` or `serial:<group>`"
                ));
            }
        };
        let length = reason.chars().count();
        if length < MIN_REASON {
            return fail(format!(
                "the reason has {length} characters, fewer than {MIN_REASON}"
            ));
        }
        let named = test
            .split_once('/')
            .and_then(|(package, rest)| Some((package, rest.split_once("::")?)))
            .is_some_and(|(package, (program, path))| {
                !package.is_empty() && !program.is_empty() && !path.is_empty()
            });
        if !named {
            return fail(format!(
                "the test {test:?} is not `<package>/<program>::<path>`"
            ));
        }
        if rows.iter().any(|row| row.test == *test) {
            return fail(format!("the test {test:?} is named a second time"));
        }
        rows.push(Special {
            test: (*test).to_string(),
            kind,
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn executable(kind: &str, target: &str) -> Executable {
        Executable {
            package: "tools/p".to_string(),
            kind: kind.to_string(),
            target: target.to_string(),
            path: format!("/b/{target}-0123"),
        }
    }

    // spec: none - phase plan E0, 6.10, "Tests and `mutants-tests.tsv`":
    // a test is named `<package>/<program>::<path>`; cargo names the unit
    // tests of a library and of a binary of the same name alike (seen in
    // `corpus`, `sim` and `xtask`, cargo 1.100.1), so the binary's are
    // `bin.<name>`.
    #[test]
    fn a_program_is_named_by_its_target_and_a_binary_apart() {
        let lib = executable("lib", "p");
        let bin = executable("bin", "p");
        let it = executable("test", "integration");
        let other = executable("lib", "q");
        assert_eq!(
            prefixes(&[("p", &lib), ("p", &bin), ("p", &it), ("q", &other)]).unwrap(),
            ["p/p", "p/bin.p", "p/integration", "q/q"]
        );
        assert_eq!(
            prefixes(&[("p", &lib), ("q", &executable("lib", "p"))]).unwrap(),
            ["p/p", "q/p"]
        );
    }

    // spec: none - phase plan E0, 6.10: two programs of a package under one
    // name would share their tests' names, so the list and the report
    // could not tell them apart; the run refuses.
    #[test]
    fn two_programs_of_a_package_with_one_name_are_an_error() {
        let lib = executable("lib", "bin.p");
        let bin = executable("bin", "p");
        assert_eq!(
            prefixes(&[("p", &lib), ("p", &bin)]),
            Err("two test programs of the package p are named bin.p".to_string())
        );
    }

    // spec: none - libtest's `--list --format terse` prints one line
    // `<path>: test` per test and nothing else (seen on the test programs
    // of this workspace, Rust 1.100.1); phase plan E0, 6.10, "Tests and
    // `mutants-tests.tsv`".
    #[test]
    fn a_terse_list_gives_the_paths_in_order() {
        let text = "tests::b_second: test\nlimit::tests::a_first: test\n";
        assert_eq!(
            listed(text).unwrap(),
            ["tests::b_second", "limit::tests::a_first"]
        );
        assert_eq!(listed("").unwrap(), Vec::<String>::new());
    }

    // spec: none - a line the run does not understand must stop it, not
    // drop a test silently (phase plan E0, 6.10): a program that is not
    // libtest, or a benchmark of `#[bench]`, is not a list of tests.
    #[test]
    fn a_line_that_is_no_test_is_an_error() {
        for (text, error) in [
            (
                "a: test\n2 tests, 0 benchmarks\n",
                "line 2: not `<path>: test`: \"2 tests, 0 benchmarks\"",
            ),
            (
                "a: benchmark\n",
                "line 1: not `<path>: test`: \"a: benchmark\"",
            ),
            (": test\n", "line 1: not `<path>: test`: \": test\""),
            ("a b: test\n", "line 1: not `<path>: test`: \"a b: test\""),
        ] {
            assert_eq!(listed(text), Err(error.to_string()), "{text:?}");
        }
    }

    // spec: none - phase plan E0, 6.10, "Tests and `mutants-tests.tsv`":
    // columns `test`, `kind` (`skip` or `serial:<group>`) and `reason`.
    #[test]
    fn a_row_skips_a_test_or_puts_it_in_a_serial_group() {
        let text = "test\tkind\treason\n\
                    xtask/mutants::a_run_builds\tskip\tstarts cargo and takes seconds by design\n\
                    \n\
                    pdf-env/pdf_env::fs::tests::lock\tserial:cwd\tholds the process-wide lock on the cwd\n";
        assert_eq!(
            special(text).unwrap(),
            [
                Special {
                    test: "xtask/mutants::a_run_builds".to_string(),
                    kind: Kind::Skip
                },
                Special {
                    test: "pdf-env/pdf_env::fs::tests::lock".to_string(),
                    kind: Kind::Serial("cwd".to_string())
                },
            ]
        );
        for empty in ["", "test\tkind\treason\n"] {
            assert_eq!(special(empty).unwrap(), Vec::new());
        }
        // A reason of exactly MIN_REASON (20) characters is enough.
        let least = "test\tkind\treason\nx/y::z\tskip\ttwenty characters ok\n";
        assert_eq!(special(least).map(|rows| rows.len()), Ok(1));
    }

    // spec: none - phase plan E0, 6.10: a row that cannot be read, that
    // gives no reason of 20 characters, or that names a test twice must
    // not be dropped or applied silently.
    #[test]
    fn a_line_that_is_no_row_is_an_error_that_names_the_line() {
        let reason = "a reason of twenty characters";
        let row = |test: &str, kind: &str, reason: &str| {
            format!("test\tkind\treason\n{test}\t{kind}\t{reason}\n")
        };
        for (text, error) in [
            (
                format!("x/y::z\tskip\t{reason}\n"),
                "line 1: the header is not `test\tkind\treason`".to_string(),
            ),
            (
                "test\tkind\treason\nx/y::z\tskip\n".to_string(),
                "line 2: 2 fields, not 3".to_string(),
            ),
            (
                row("x/y::z", "slow", reason),
                "line 2: the kind \"slow\" is not `skip` or `serial:<group>`".to_string(),
            ),
            (
                row("x/y::z", "serial:", reason),
                "line 2: the group \"\" is not a name of letters, digits, `-` and `_`".to_string(),
            ),
            (
                row("x/y::z", "serial:a b", reason),
                "line 2: the group \"a b\" is not a name of letters, digits, `-` and `_`"
                    .to_string(),
            ),
            (
                row("x/y::z", "skip", "nineteen characters"),
                "line 2: the reason has 19 characters, fewer than 20".to_string(),
            ),
            (
                row("y::z", "skip", reason),
                "line 2: the test \"y::z\" is not `<package>/<program>::<path>`".to_string(),
            ),
            (
                row("x/::z", "skip", reason),
                "line 2: the test \"x/::z\" is not `<package>/<program>::<path>`".to_string(),
            ),
            (
                row("/y::z", "skip", reason),
                "line 2: the test \"/y::z\" is not `<package>/<program>::<path>`".to_string(),
            ),
            (
                row("x/y::", "skip", reason),
                "line 2: the test \"x/y::\" is not `<package>/<program>::<path>`".to_string(),
            ),
            (
                row("x/y", "skip", reason),
                "line 2: the test \"x/y\" is not `<package>/<program>::<path>`".to_string(),
            ),
            (
                format!("test\tkind\treason\nx/y::z\tskip\t{reason}\nx/y::z\tserial:g\t{reason}\n"),
                "line 3: the test \"x/y::z\" is named a second time".to_string(),
            ),
        ] {
            assert_eq!(special(&text), Err(error), "{text:?}");
        }
    }
}
