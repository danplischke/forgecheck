//! The unit tests of [`crate::cli`], cheap enough to run within the cap of
//! a mutant (U19-E1, U28-E1). Each runs a command on an empty tree or on
//! the accepting fixture held in memory, and compares the exit code and the
//! output with those phase plan E0, 2.6 and section 2 give for it.

use crate::check_tests::{base, edited};
use crate::cli::{USAGE, ranges, root};
use crate::{MemTree, Outcome, Tree, run};

fn cli(tree: &MemTree, arguments: &[&str]) -> Outcome {
    let arguments: Vec<String> = arguments.iter().map(|a| a.to_string()).collect();
    run(&arguments, tree)
}

fn strings(arguments: &[&str]) -> Vec<String> {
    arguments.iter().map(|a| a.to_string()).collect()
}

// spec: none - phase plan E0, 2.6: `spec-coverage [--root <dir>] ..`; the
// option and its value are taken out, in both spellings, and nothing after
// the `--` that ends the options is.
#[test]
fn root_is_taken_out_before_the_end_of_the_options() {
    let split = |arguments: &[&str]| root(&strings(arguments)).ok();
    assert_eq!(
        split(&["--root", "d", "check"]),
        Some((Some("d".to_string()), strings(&["check"])))
    );
    assert_eq!(
        split(&["--root=d", "check"]),
        Some((Some("d".to_string()), strings(&["check"])))
    );
    assert_eq!(
        split(&["check", "--root", "d"]),
        Some((Some("d".to_string()), strings(&["check"])))
    );
    assert_eq!(
        split(&["check", "--", "--root", "y"]),
        Some((None, strings(&["check", "--", "--root", "y"])))
    );
    assert_eq!(
        split(&["a", "--", "--", "--root", "y"]),
        Some((None, strings(&["a", "--", "--", "--root", "y"])))
    );
}

// spec: none - phase plan E0, 2.6: each option belongs to one command
// (`check [--generated ..]`, `report [--since-rows ..]`, `untested --phase
// ..`, `uncovered .. [--unrowed]`); any other use is a usage error, exit 2,
// found before a file is read.
#[test]
fn an_option_of_another_command_is_a_usage_error() {
    for (arguments, name) in [
        (&["report", "--generated", "a=b"][..], "report"),
        (&["check", "--since-rows", "x"][..], "check"),
        (&["check", "--phase", "E0a"][..], "check"),
        (&["check", "--unrowed"][..], "check"),
    ] {
        let outcome = cli(&MemTree::new(), arguments);
        assert_eq!(
            (outcome.code, outcome.stdout.as_str(), outcome.stderr),
            (
                2,
                "",
                format!(
                    "spec-coverage: usage: `{name}` is no command, or not with these arguments\n{USAGE}\n"
                )
            ),
            "{arguments:?}"
        );
    }
}

// spec: none - phase plan E0, 2.6: `check --generated <document>=<file>`
// compares the document's rows with the generated file, which must exist.
#[test]
fn a_generated_file_is_read() {
    let outcome = cli(&base(), &["check", "--generated", "guide=none.tsv"]);
    assert_eq!((outcome.code, outcome.stdout.as_str()), (2, ""));
    assert!(outcome.stderr.contains("none.tsv"), "{}", outcome.stderr);
}

// spec: none - phase plan E0, 2.6: `report --since-rows <old file>` lists
// the IDs the row file has gained, per section, in ascending order
// whatever the order of the rows in the file.
#[test]
fn report_lists_the_rows_the_older_copy_lacks_in_order() {
    let mut tree = base();
    let now = tree
        .need("spec-coverage/guide.tsv")
        .unwrap_or_default()
        .to_string();
    let gained = |line: &&str| {
        ["guide:limits:3\t", "guide:limits:4\t"]
            .iter()
            .any(|id| line.starts_with(id))
    };
    let old: String = now
        .lines()
        .filter(|line| !gained(line))
        .map(|line| format!("{line}\n"))
        .collect();
    let (third, fourth): (Vec<&str>, Vec<&str>) = now
        .lines()
        .filter(gained)
        .partition(|line| line.starts_with("guide:limits:3"));
    let swapped = now.replace(
        &format!("{}\n{}\n", third.join(""), fourth.join("")),
        &format!("{}\n{}\n", fourth.join(""), third.join("")),
    );
    assert_ne!(swapped, now);
    tree.insert("spec-coverage/guide.tsv", swapped);
    tree.insert("old/guide.tsv", old);
    let outcome = cli(&tree, &["report", "--since-rows", "old/guide.tsv"]);
    assert_eq!(outcome.code, 0);
    assert_eq!(outcome.stdout.lines().last(), Some("added limits: 3-4"));
}

// spec: none - phase plan E0, 2.6: the added IDs of a section are shown as
// ascending runs `a-b`, separated by commas.
#[test]
fn numbers_are_shown_as_runs() {
    assert_eq!(ranges(&[1, 3, 4, 5, 7]), "1,3-5,7");
    assert_eq!(ranges(&[2]), "2");
    assert_eq!(ranges(&[]), "");
}

// spec: none - phase plan E0, 2.6, SC015: `uncovered` exits 1 while any
// sentence it prints is not information, however many there are.
#[test]
fn two_uncovered_sentences_fail_as_one_does() {
    let tree = edited(&[
        (
            "docs/guide.md",
            "See the ledger for numbers.",
            "See the ledger for numbers. Then read the plan.",
        ),
        (
            "spec-coverage/unrowed.tsv",
            "guide\tL40\tL40\tlink\ta pointer to the ledger\n",
            "",
        ),
    ]);
    let outcome = cli(&tree, &["uncovered", "guide"]);
    assert_eq!(
        (outcome.code, outcome.stdout.as_str()),
        (
            1,
            "docs/guide.md:40: See the ledger for numbers.\n\
             docs/guide.md:40: Then read the plan.\n"
        )
    );
}

// spec: none - phase plan E0, 2.6: `untested --phase <p>` lists a `tested`
// row only when no test carries it; a row a test carries keeps no phase
// open.
#[test]
fn a_tested_row_that_a_test_carries_is_not_listed() {
    let tree = edited(&[(
        "spec-coverage/guide.tsv",
        "tested\t-\tcarried by glyph_limit_holds",
        "tested\tE2\tcarried by glyph_limit_holds",
    )]);
    let outcome = cli(&tree, &["untested", "--phase", "E2"]);
    assert_eq!(
        (
            outcome.code,
            outcome.stdout.as_str(),
            outcome.stderr.as_str()
        ),
        (0, "", "")
    );
}
