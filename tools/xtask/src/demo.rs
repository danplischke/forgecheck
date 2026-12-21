//! The demos of phase plan E0, 4.9: for every gate, a test that shows the
//! gate rejecting a failing example and a test that shows it accepting the
//! good twin. The list is [`DEMOS_FILE`]; `xtask demos` checks it against
//! the table of 4.9 and the test sources (`DM001`), and `xtask demo` runs
//! the tests it names (`DM002`). Nothing here runs a program.

use crate::error::Finding;
use crate::process::finding;
use std::collections::{BTreeMap, BTreeSet};
use testkit::tsv;

/// The list of demos, from the root.
pub const DEMOS_FILE: &str = "tools/xtask/demos.tsv";

/// The phase plan whose section 4.9 names the gates, from the root.
pub const PLAN_FILE: &str = "docs/phases/E0-plan.md";

/// The header of [`DEMOS_FILE`].
pub const HEADER: [&str; 6] = ["gate", "expected", "package", "test", "twin", "where"];

/// Where a demo runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// On the host only.
    Host,
    /// On the host and in the arm64 container.
    Both,
    /// In the arm64 container only.
    Linux,
}

impl Place {
    /// Whether a demo of this place runs on the host (`true`) or in the
    /// container (`false`).
    pub fn runs_on(self, host: bool) -> bool {
        match self {
            Place::Host => host,
            Place::Both => true,
            Place::Linux => !host,
        }
    }
}

/// A test, as a row names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestName {
    /// The file, relative to the package directory.
    pub file: String,
    /// The name the test harness reports.
    pub name: String,
}

impl TestName {
    /// The harness the test is in: `--lib` for a file under `src/`, else
    /// the integration test program.
    pub fn harness(&self) -> Harness {
        if self.file.starts_with("src/") {
            Harness::Lib
        } else {
            Harness::Integration
        }
    }

    /// The name of the function: the last part of the harness's name.
    pub fn function(&self) -> &str {
        self.name.rsplit("::").next().unwrap_or(&self.name)
    }
}

/// A test program of a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Harness {
    /// The unit tests, `--lib`.
    Lib,
    /// The integration tests, `--test integration`.
    Integration,
}

impl Harness {
    /// The words that select it after `cargo test -p <package>`.
    pub fn words(self) -> &'static [&'static str] {
        match self {
            Harness::Lib => &["--lib"],
            Harness::Integration => &["--test", "integration"],
        }
    }
}

/// One row of [`DEMOS_FILE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Demo {
    /// The line of the row.
    pub line: usize,
    /// The gate of 4.9.
    pub gate: String,
    /// The words the gate prints, which the test's body contains.
    pub expected: Vec<String>,
    /// The package of both tests.
    pub package: String,
    /// The test that shows the rejection.
    pub test: TestName,
    /// The test that shows the good twin accepted.
    pub twin: TestName,
    /// Where it runs.
    pub place: Place,
}

/// The gates of section 4.9 of the plan text, in order, without those
/// marked E0b: the first cell of each line of its table, without
/// backticks; a cell that begins with `—` is the gate above followed by
/// the cell.
pub fn gates(plan: &str) -> Vec<String> {
    let mut gates = Vec::new();
    let mut gate = String::new();
    let section = plan
        .lines()
        .skip_while(|line| !line.starts_with("### 4.9 "))
        .skip(1)
        .take_while(|line| !line.starts_with("### "));
    // The header and the separator are the first two lines of the table.
    for line in section.filter(|line| line.starts_with('|')).skip(2) {
        let cell = line.split('|').nth(1).unwrap_or("").trim().replace('`', "");
        if cell.contains("(E0b)") {
            continue;
        }
        if cell.starts_with('—') {
            gates.push(format!("{gate} {cell}"));
        } else {
            gate.clone_from(&cell);
            gates.push(cell);
        }
    }
    gates
}

/// The rows of the text of [`DEMOS_FILE`], and a `DM001` finding for each
/// line that is not a row.
pub fn parse(text: &str) -> (Vec<Demo>, Vec<Finding>) {
    let at = |line: usize| format!("{DEMOS_FILE}:{line}");
    let mut rows = tsv::rows(text).into_iter();
    match rows.next() {
        Some(first) if first.fields == HEADER => {}
        _ => {
            let text = format!("the header is not {}", HEADER.join("<tab>"));
            return (Vec::new(), vec![finding("DM001", at(1), text)]);
        }
    }
    let mut demos = Vec::new();
    let mut findings = Vec::new();
    for row in rows.filter(|row| row.fields != [""]) {
        match demo_of(row.line, &row.fields) {
            Ok(demo) => demos.push(demo),
            Err(why) => findings.push(finding("DM001", at(row.line), why)),
        }
    }
    (demos, findings)
}

/// The demo the row at `line` names, or why it names none.
fn demo_of(line: usize, fields: &[&str]) -> Result<Demo, String> {
    let [gate, expected, package, test, twin, place] = fields else {
        return Err(format!("{} fields; a row has 6 fields", fields.len()));
    };
    let test_name = |what: &str, cell: &str| match cell.split_once(':') {
        Some((file, name)) if !file.is_empty() && !name.is_empty() => Ok(TestName {
            file: file.to_string(),
            name: name.to_string(),
        }),
        _ => Err(format!("the {what} `{cell}` is not <file>:<name>")),
    };
    let words: Vec<String> = expected.split(", ").map(str::to_string).collect();
    if words
        .iter()
        .any(|word| word.is_empty() || word.contains(','))
    {
        return Err(format!(
            "the expected words `{expected}` are not words separated by `, `"
        ));
    }
    if gate.is_empty() {
        return Err("the gate is empty".to_string());
    }
    if package.is_empty() {
        return Err("the package is empty".to_string());
    }
    let place = match *place {
        "host" => Place::Host,
        "both" => Place::Both,
        "linux" => Place::Linux,
        other => return Err(format!("where `{other}` is not host, both or linux")),
    };
    Ok(Demo {
        line,
        gate: gate.to_string(),
        expected: words,
        package: package.to_string(),
        test: test_name("test", test)?,
        twin: test_name("twin", twin)?,
        place,
    })
}

/// `DM001`: the gates without a row, the rows whose gate is not a gate,
/// and the rows whose tests are not in the sources. `directory` gives a
/// package's directory from the root, `source` the text of a file from
/// the root.
pub fn check(
    demos: &[Demo],
    gates: &[String],
    directory: impl Fn(&str) -> Option<String>,
    source: impl Fn(&str) -> Option<String>,
) -> Vec<Finding> {
    let mut findings: Vec<Finding> = gates
        .iter()
        .filter(|gate| !demos.iter().any(|demo| demo.gate == **gate))
        .map(|gate| {
            finding(
                "DM001",
                PLAN_FILE,
                format!("the gate `{gate}` of 4.9 has no row in {DEMOS_FILE}"),
            )
        })
        .collect();
    for demo in demos {
        if let Err(why) = check_demo(demo, gates, &directory, &source) {
            let text = format!("`{}`: {why}", demo.gate);
            findings.push(finding(
                "DM001",
                format!("{DEMOS_FILE}:{}", demo.line),
                text,
            ));
        }
    }
    findings
}

/// Why one row fails `DM001`, if it does.
fn check_demo(
    demo: &Demo,
    gates: &[String],
    directory: &impl Fn(&str) -> Option<String>,
    source: &impl Fn(&str) -> Option<String>,
) -> Result<(), String> {
    if !gates.contains(&demo.gate) {
        return Err("not a gate of 4.9".to_string());
    }
    let package = directory(&demo.package)
        .ok_or_else(|| format!("there is no package `{}`", demo.package))?;
    let body = |test: &TestName| {
        let path = format!("{package}/{}", test.file);
        let text = source(&path).ok_or_else(|| format!("there is no file {path}"))?;
        test_body(&text, test.function())
            .ok_or_else(|| format!("{} is not a #[test] function of {path}", test.name))
    };
    body(&demo.twin)?;
    let text = body(&demo.test)?;
    match demo
        .expected
        .iter()
        .find(|word| !text.contains(word.as_str()))
    {
        Some(word) => Err(format!(
            "the body of {} does not contain `{word}`",
            demo.test.name
        )),
        None => Ok(()),
    }
}

/// The lines of the `#[test]` function `name` of `text`, from its `fn`
/// line to the `}` at its indentation; none when there is no such test.
fn test_body<'t>(text: &'t str, name: &str) -> Option<String> {
    let lines: Vec<&'t str> = text.lines().collect();
    let head = format!("fn {name}(");
    let start = lines.iter().enumerate().position(|(index, line)| {
        line.trim_start().starts_with(&head)
            && lines
                .get(..index)
                .unwrap_or_default()
                .iter()
                .rev()
                .map(|line| line.trim())
                .take_while(|line| line.starts_with("#["))
                .any(|line| line == "#[test]")
    })?;
    let first = lines.get(start)?;
    let indent = &first[..first.len() - first.trim_start().len()];
    let end = format!("{indent}}}");
    let length = lines
        .get(start..)?
        .iter()
        .position(|line| *line == end || (line.ends_with('}') && *line == *first))?;
    Some(lines.get(start..=start + length)?.join("\n"))
}

/// The names the harness output reports as passed (`test <name> ... ok`).
pub fn passed(output: &str) -> BTreeSet<String> {
    output
        .lines()
        .filter_map(|line| line.strip_prefix("test ")?.strip_suffix(" ... ok"))
        .map(str::to_string)
        .collect()
}

/// The test runs the demos need: one per package and harness, with the
/// names to run, each once, in order.
pub fn runs(demos: &[&Demo]) -> BTreeMap<(String, Harness), BTreeSet<String>> {
    let mut runs: BTreeMap<(String, Harness), BTreeSet<String>> = BTreeMap::new();
    for demo in demos {
        for test in [&demo.test, &demo.twin] {
            runs.entry((demo.package.clone(), test.harness()))
                .or_default()
                .insert(test.name.clone());
        }
    }
    runs
}

/// The account of the demos given the names that passed: one line per
/// demo whose tests passed, and a `DM002` finding for each test that did
/// not.
pub fn account(demos: &[&Demo], passed: &BTreeSet<String>) -> (Vec<String>, Vec<Finding>) {
    let mut lines = Vec::new();
    let mut findings = Vec::new();
    for demo in demos {
        let mut failed = false;
        for (what, test) in [("test", &demo.test), ("twin", &demo.twin)] {
            let repeated = what == "twin" && demo.twin.name == demo.test.name;
            if !passed.contains(&test.name) && !repeated {
                failed = true;
                findings.push(finding(
                    "DM002",
                    format!("{DEMOS_FILE}:{}", demo.line),
                    format!(
                        "`{}`: the {what} {} {} did not pass",
                        demo.gate, demo.package, test.name
                    ),
                ));
            }
        }
        if !failed {
            lines.push(format!(
                "{}: rejected ({}) in {} {}; twin accepted in {} {}",
                demo.gate,
                demo.expected.join(", "),
                demo.package,
                demo.test.name,
                demo.package,
                demo.twin.name
            ));
        }
    }
    (lines, findings)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = "\
### 4.8 Before

| Gate | x |
|---|---|
| Not this one | x |

### 4.9 A failing example for every gate

Some text.

| Gate | Failing example | Expected |
|---|---|---|
| Untested requirement | row | `SC003` |
| `unsafe` outside allowed crates | x | `US001` |
| Test surviving a mutation | weak | `MU001` |
| — constants | const | `MU001` |
| Calibration table (E0b) | one | x |

### 4.10 After

| Gate | x |
|---|---|
| Not this one either | x |
";

    fn name(file: &str, name: &str) -> TestName {
        TestName {
            file: file.to_string(),
            name: name.to_string(),
        }
    }

    fn demo(line: usize, gate: &str, test: &str, twin: &str, place: Place) -> Demo {
        Demo {
            line,
            gate: gate.to_string(),
            expected: vec!["SC003".to_string()],
            package: "spec-coverage".to_string(),
            test: name("tests/tags.rs", test),
            twin: name("tests/rows.rs", twin),
            place,
        }
    }

    // spec: none - phase plan E0, 4.9, as built in A19: the gates are the
    // first cells of the table of 4.9, without backticks; a cell beginning
    // with `—` follows the gate above; the rows marked E0b and the tables
    // of other sections are not gates of E0a.
    #[test]
    fn the_gates_are_the_first_cells_of_the_table_of_4_9() {
        assert_eq!(
            gates(PLAN),
            [
                "Untested requirement",
                "unsafe outside allowed crates",
                "Test surviving a mutation",
                "Test surviving a mutation — constants",
            ]
        );
        assert!(gates("### 4.9 x\n\nno table\n").is_empty());
        // A table may begin on the line after the heading.
        assert_eq!(
            gates("### 4.9 x\n| Gate | x |\n|---|---|\n| One | x |\n"),
            ["One"]
        );
        assert!(gates("").is_empty());
    }

    // spec: none - phase plan E0, 4.9, as built in A19: the header is
    // `gate expected package test twin where`; `expected` is words
    // separated by `, `; `test` and `twin` are `<file>:<name>`; `where` is
    // `host`, `both` or `linux`. Every other line is DM001 (codes table).
    #[test]
    fn a_row_names_its_gate_words_package_tests_and_place() {
        let text = "gate\texpected\tpackage\ttest\ttwin\twhere\n\
            Untested requirement\tSC003, tested\tspec-coverage\ttests/tags.rs:tags::a\ttests/rows.rs:rows::b\thost\n\
            Rare ordering bug\tI2\tsim\tsrc/cli_tests.rs:cli::tests::c\tsrc/cli_tests.rs:cli::tests::c\tlinux\n";
        let (demos, findings) = parse(text);
        assert_eq!(findings, []);
        assert_eq!(
            demos[0],
            Demo {
                line: 2,
                gate: "Untested requirement".to_string(),
                expected: vec!["SC003".to_string(), "tested".to_string()],
                package: "spec-coverage".to_string(),
                test: name("tests/tags.rs", "tags::a"),
                twin: name("tests/rows.rs", "rows::b"),
                place: Place::Host,
            }
        );
        assert_eq!(demos[1].line, 3);
        assert_eq!(demos[1].place, Place::Linux);
        assert_eq!(demos[1].test.function(), "c");
        assert_eq!(demos[1].test.harness(), Harness::Lib);
        assert_eq!(demos[0].test.harness(), Harness::Integration);
        assert_eq!(demos.len(), 2);

        let header = "gate\texpected\tpackage\ttest\ttwin\twhere\n";
        for (row, why) in [
            (
                "g\tX\tp\ttests/a.rs:a\ttests/a.rs:b\tboth\textra",
                "6 fields",
            ),
            ("g\tX\tp\ttests/a.rs:a\ttests/a.rs:b\tsomewhere", "where"),
            ("g\tX\tp\ttests/a.rs\ttests/a.rs:b\thost", "test"),
            ("g\tX\tp\ttests/a.rs:a\t:b\thost", "twin"),
            ("g\t\tp\ttests/a.rs:a\ttests/a.rs:b\thost", "expected"),
            ("g\tX,Y\tp\ttests/a.rs:a\ttests/a.rs:b\thost", "expected"),
            ("\tX\tp\ttests/a.rs:a\ttests/a.rs:b\thost", "gate"),
            ("g\tX\t\ttests/a.rs:a\ttests/a.rs:b\thost", "package"),
        ] {
            let (demos, findings) = parse(&format!("{header}{row}\n"));
            assert!(demos.is_empty(), "{row}");
            assert_eq!(findings.len(), 1, "{row}");
            assert_eq!(findings[0].code, "DM001");
            assert_eq!(findings[0].location, "tools/xtask/demos.tsv:2", "{row}");
            assert!(
                findings[0].text.contains(why),
                "{row}: {}",
                findings[0].text
            );
        }
        let (demos, findings) = parse("gate\texpected\n");
        assert!(demos.is_empty());
        assert_eq!(findings[0].code, "DM001");
        assert_eq!(findings[0].location, "tools/xtask/demos.tsv:1");
        assert!(findings[0].text.contains("header"), "{}", findings[0].text);
        assert_eq!(parse("").1.len(), 1);
    }

    const TAGS: &str = "\
// spec: x
#[test]
fn a() {
    assert_eq!(code, \"SC003\");
}

fn helper() {
    let _ = \"SC005\";
}

#[test]
#[cfg(unix)]
fn c() {
    let inner = || {
    };
    \"SC005\"
}

mod inner {
    #[test]
    fn d() {
        \"SC003\"
    }
}
";

    const ROWS: &str = "\
#[test]
fn b() {}
";

    fn files(path: &str) -> Option<String> {
        match path {
            "tools/spec-coverage/tests/tags.rs" => Some(TAGS.to_string()),
            "tools/spec-coverage/tests/rows.rs" => Some(ROWS.to_string()),
            _ => None,
        }
    }

    fn directory(package: &str) -> Option<String> {
        (package == "spec-coverage").then(|| "tools/spec-coverage".to_string())
    }

    fn gate_list(names: &[&str]) -> Vec<String> {
        names.iter().map(|g| g.to_string()).collect()
    }

    // spec: none - phase plan E0, 4.9: "A gate without a row in
    // `demos.tsv` fails `xtask check`"; codes table, DM001: a row whose
    // gate is not a gate of 4.9; a row whose test or twin is not a
    // `#[test]` function of the file it names, or whose test's body lacks
    // one of the row's expected words.
    #[test]
    fn dm001_finds_gates_without_rows_and_rows_without_tests() {
        let good = demo(2, "Untested requirement", "tags::a", "rows::b", Place::Host);
        let gates = gate_list(&["Untested requirement"]);
        assert_eq!(
            check(std::slice::from_ref(&good), &gates, directory, files),
            []
        );
        // A test in a module, and one with a second attribute.
        let nested = Demo {
            test: name("tests/tags.rs", "tags::inner::d"),
            ..good.clone()
        };
        assert_eq!(check(&[nested], &gates, directory, files), []);

        let only = |demos: &[Demo], gates: &[String]| {
            let findings = check(demos, gates, directory, files);
            assert_eq!(findings.len(), 1, "{findings:?}");
            assert_eq!(findings[0].code, "DM001");
            findings[0].clone()
        };
        let missing = only(
            std::slice::from_ref(&good),
            &gate_list(&["Untested requirement", "Other"]),
        );
        assert_eq!(missing.location, "docs/phases/E0-plan.md");
        assert!(missing.text.contains("`Other`"), "{}", missing.text);

        let stray = only(std::slice::from_ref(&good), &gate_list(&[]));
        assert_eq!(stray.location, "tools/xtask/demos.tsv:2");
        assert!(
            stray.text.contains("Untested requirement"),
            "{}",
            stray.text
        );

        for (bad, why) in [
            (
                Demo {
                    test: name("tests/tags.rs", "tags::helper"),
                    ..good.clone()
                },
                "tags::helper",
            ),
            (
                Demo {
                    twin: name("tests/rows.rs", "rows::nothing"),
                    ..good.clone()
                },
                "rows::nothing",
            ),
            (
                Demo {
                    twin: name("tests/gone.rs", "gone::b"),
                    ..good.clone()
                },
                "tests/gone.rs",
            ),
            (
                Demo {
                    package: "nowhere".to_string(),
                    ..good.clone()
                },
                "nowhere",
            ),
            (
                Demo {
                    expected: vec!["SC003".to_string(), "SC005".to_string()],
                    ..good.clone()
                },
                "SC005",
            ),
            (
                // The word stands after the body of `a`, in `helper`.
                Demo {
                    expected: vec!["SC005".to_string()],
                    ..good.clone()
                },
                "SC005",
            ),
        ] {
            let found = only(&[bad], &gates);
            assert_eq!(found.location, "tools/xtask/demos.tsv:2");
            assert!(found.text.contains(why), "{why}: {}", found.text);
        }
        // The body of `c` runs past the closure's `}` to its own.
        let closure = Demo {
            test: name("tests/tags.rs", "tags::c"),
            expected: vec!["SC005".to_string()],
            ..good
        };
        assert_eq!(check(&[closure], &gates, directory, files), []);
    }

    // spec: none - phase plan E0, 4.9, as built in A19: `demo` reads the
    // harness's `test <name> ... ok` lines; an ignored or failed test is
    // not passed.
    #[test]
    fn only_tests_reported_ok_have_passed() {
        let output = "\nrunning 4 tests\n\
            test tags::a ... ok\n\
            test tags::b ... FAILED\n\
            test tags::c ... ignored\n\
            test cli::tests::d ... ok\n\
            test tags::e ... ok extra\n\
            \ntest result: FAILED. 2 passed; 1 failed; 1 ignored\n";
        assert_eq!(
            passed(output).into_iter().collect::<Vec<_>>(),
            ["cli::tests::d", "tags::a"]
        );
        assert!(passed("").is_empty());
    }

    // spec: none - phase plan E0, 4.9, as built in A19: one `cargo test`
    // per package and harness, with each name once.
    #[test]
    fn one_run_per_package_and_harness() {
        let a = demo(2, "g", "tags::a", "rows::b", Place::Host);
        let b = Demo {
            test: name("src/lib.rs", "tests::c"),
            twin: name("tests/rows.rs", "rows::b"),
            ..a.clone()
        };
        let c = Demo {
            package: "sim".to_string(),
            twin: name("tests/x.rs", "tags::a"),
            ..a.clone()
        };
        let runs = runs(&[&a, &b, &c]);
        let names = |package: &str, harness| {
            runs[&(package.to_string(), harness)]
                .iter()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(runs.len(), 3);
        assert_eq!(
            names("spec-coverage", Harness::Integration),
            ["rows::b", "tags::a"]
        );
        assert_eq!(names("spec-coverage", Harness::Lib), ["tests::c"]);
        assert_eq!(names("sim", Harness::Integration), ["tags::a"]);
        assert_eq!(Harness::Lib.words(), ["--lib"]);
        assert_eq!(Harness::Integration.words(), ["--test", "integration"]);
        assert!(Place::Host.runs_on(true) && !Place::Host.runs_on(false));
        assert!(Place::Both.runs_on(true) && Place::Both.runs_on(false));
        assert!(!Place::Linux.runs_on(true) && Place::Linux.runs_on(false));
    }

    // spec: none - phase plan E0, 4.9, as built in A19: a line
    // `<gate>: rejected (<expected>) in <test>; twin accepted in <twin>`
    // per demo; codes table, DM002: a test or twin not reported as passed.
    #[test]
    fn the_account_names_each_demo_and_dm002_each_test_that_did_not_pass() {
        let a = Demo {
            expected: vec!["SC003".to_string(), "tested".to_string()],
            ..demo(2, "Untested requirement", "tags::a", "rows::b", Place::Host)
        };
        let b = demo(3, "Untagged test", "tags::c", "tags::c", Place::Both);
        let ok: BTreeSet<String> = ["tags::a", "rows::b", "tags::c"]
            .into_iter()
            .map(str::to_string)
            .collect();
        let (lines, findings) = account(&[&a, &b], &ok);
        assert_eq!(findings, []);
        assert_eq!(
            lines,
            [
                "Untested requirement: rejected (SC003, tested) in spec-coverage tags::a; twin accepted in spec-coverage rows::b",
                "Untagged test: rejected (SC003) in spec-coverage tags::c; twin accepted in spec-coverage tags::c",
            ]
        );
        let some: BTreeSet<String> = ["tags::a"].into_iter().map(str::to_string).collect();
        let (lines, findings) = account(&[&a, &b], &some);
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(
            findings,
            [
                finding(
                    "DM002",
                    "tools/xtask/demos.tsv:2",
                    "`Untested requirement`: the twin spec-coverage rows::b did not pass"
                ),
                finding(
                    "DM002",
                    "tools/xtask/demos.tsv:3",
                    "`Untagged test`: the test spec-coverage tags::c did not pass"
                ),
            ]
        );
    }
}
