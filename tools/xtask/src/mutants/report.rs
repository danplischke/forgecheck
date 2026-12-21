//! The report of a run for machines, `target/gate/mutants.json`, and what
//! `mutants --record` reads of it. The schema is
//! `tools/xtask/schema/mutants.schema.json`. Nothing here runs a program.

use super::base;
use super::judge::{Counts, Verdict};
use crate::gate::json_string;
use testkit::json::{self, Document, Value};

/// Where the report is written, from the root.
pub const REPORT_FILE: &str = "target/gate/mutants.json";

/// A run, as the report states it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report<'a> {
    /// `changed` or `full`.
    pub mode: &'a str,
    /// The value of `--crate`; empty for the whole workspace.
    pub package: &'a str,
    /// True with `--unit`.
    pub unit: bool,
    /// The commit `HEAD` named when the run began.
    pub head: &'a str,
    /// The base revision of `--changed`; empty for `--full`.
    pub base: &'a str,
    /// Whether the tree had no uncommitted change when the run began.
    pub clean_tree: bool,
    /// The tool that ran the mutants, `xtask schemata`.
    pub tool: &'a str,
    /// How many test programs ran at once.
    pub jobs: usize,
    /// How long the run took, in whole seconds.
    pub seconds: u64,
}

impl Report<'_> {
    /// The report as JSON text, ending in a newline, given the judgement.
    pub fn to_json(&self, verdict: &Verdict) -> String {
        let mut text = String::from("{\n");
        for (key, value) in [
            ("mode", json_string(self.mode)),
            ("crate", json_string(self.package)),
            ("tests", json_string(if self.unit { "unit" } else { "all" })),
            ("head", json_string(self.head)),
            ("base", json_string(self.base)),
            ("clean_tree", self.clean_tree.to_string()),
            ("tool", json_string(self.tool)),
            ("jobs", self.jobs.to_string()),
            ("seconds", self.seconds.to_string()),
            (
                "result",
                json_string(if verdict.findings.is_empty() {
                    "pass"
                } else {
                    "fail"
                }),
            ),
        ]
        .into_iter()
        .chain(counts(&verdict.total))
        .chain([
            ("survived_without_reason", verdict.unexcused.to_string()),
            ("reasons", verdict.reasons.to_string()),
        ]) {
            text.push_str(&format!("  \"{key}\": {value},\n"));
        }
        let rows: Vec<String> = verdict
            .rows
            .iter()
            .map(|((package, genre), row)| {
                let members: Vec<String> = [
                    ("crate", json_string(package)),
                    ("genre", json_string(genre)),
                ]
                .into_iter()
                .chain(counts(row))
                .map(|(key, value)| format!("\"{key}\": {value}"))
                .collect();
                format!("    {{{}}}", members.join(", "))
            })
            .collect();
        let findings: Vec<String> = verdict
            .findings
            .iter()
            .map(|finding| {
                format!(
                    "    {{\"code\": {}, \"location\": {}, \"text\": {}}}",
                    json_string(finding.code),
                    json_string(&finding.location),
                    json_string(&finding.text)
                )
            })
            .collect();
        let array = |items: Vec<String>| {
            if items.is_empty() {
                "[]".to_string()
            } else {
                format!("[\n{}\n  ]", items.join(",\n"))
            }
        };
        text.push_str(&format!(
            "  \"rows\": {},\n  \"findings\": {}\n}}\n",
            array(rows),
            array(findings)
        ));
        text
    }
}

/// The counts of the report and of each of its rows, by their names.
fn counts(counts: &Counts) -> [(&'static str, String); 11] {
    [
        ("generated", counts.generated),
        ("unviable", counts.unviable),
        ("searched", counts.searched),
        ("site", counts.site),
        ("killed", counts.killed),
        ("survived", counts.survived),
        ("unreached", counts.unreached),
        ("cfg", counts.cfg),
        ("timed_out", counts.timed_out),
        ("undecided", counts.undecided),
        ("rerun", counts.rerun),
    ]
    .map(|(key, value)| (key, value.to_string()))
}

/// The text of [`base::CLEAN_FILE`] that `mutants --record` writes, given
/// the text of the last report (`None` when there is none), the commit
/// `HEAD` names now, and whether the tree has no uncommitted change now.
///
/// # Errors
///
/// Why the revision is not recorded: the last run did not pass, was not
/// whole (`--full` with `--crate`), was made on another
/// revision or on a tree with uncommitted changes, or the tree has such
/// changes now.
pub fn record(report: Option<&[u8]>, head: &str, clean: bool) -> Result<String, String> {
    let Some(report) = report else {
        return Err(format!("there is no report of a run, {REPORT_FILE}"));
    };
    let unusable = || format!("{REPORT_FILE} is not the report of a run");
    let document = json::parse(report)
        .ok()
        .and_then(|value| Document::strict(value).ok())
        .ok_or_else(unusable)?;
    let word = |name: &str| match document.get(name).map(|node| node.value()) {
        Some(Value::String(text)) => Ok(text.to_string()),
        _ => Err(unusable()),
    };
    let (result, mode, package, ran_at) = (
        word("result")?,
        word("mode")?,
        word("crate")?,
        word("head")?,
    );
    let flag = |name: &str| match document.get(name).map(|node| node.value()) {
        Some(Value::Bool(flag)) => Ok(*flag),
        _ => Err(unusable()),
    };
    let clean_then = flag("clean_tree")?;
    if result != "pass" {
        Err("the last run did not pass".to_string())
    } else if !package.is_empty() || !matches!(mode.as_str(), "full" | "changed") {
        Err(format!(
            "the last run was `--{mode} --crate {package}`, not the whole workspace"
        ))
    } else if !clean_then {
        Err("the last run was made on a tree with uncommitted changes".to_string())
    } else if ran_at != head || !base::is_commit_id(head) {
        Err(format!(
            "the last run was made at {ran_at} and HEAD is {head}"
        ))
    } else if !clean {
        Err("the tree has uncommitted changes".to_string())
    } else {
        Ok(base::clean_text(head))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Finding;

    const A: &str = "0123456789abcdef0123456789abcdef01234567";
    const B: &str = "89abcdef0123456789abcdef0123456789abcdef";

    fn verdict() -> Verdict {
        let counts = Counts {
            generated: 9,
            unviable: 3,
            searched: 1,
            site: 1,
            killed: 2,
            survived: 3,
            unreached: 2,
            cfg: 1,
            timed_out: 1,
            undecided: 0,
            rerun: 1,
        };
        Verdict {
            rows: [(("a".to_string(), "literal".to_string()), counts)].into(),
            total: counts,
            unexcused: 1,
            reasons: 2,
            findings: vec![Finding {
                code: "MU001",
                location: "a/src/lib.rs:6".to_string(),
                text: "the mutant `a \"b\"` survived".to_string(),
            }],
        }
    }

    // spec: none - CLAUDE.md, "Working as an agent on this project":
    // "Everything the CLI prints for machines has a committed schema and a
    // test"; the members are those of the report in phase plan E0, 6.10
    // ("generated, unviable ..., killed, survived, timed out", the count of
    // reasons), with what `--record` needs.
    #[test]
    fn the_report_is_json_of_the_committed_schema() {
        let verdict = verdict();
        let report = Report {
            mode: "changed",
            package: "",
            unit: true,
            head: A,
            base: B,
            clean_tree: false,
            tool: "xtask schemata",
            jobs: 4,
            seconds: 61,
        };
        let expected = format!(
            "{{
  \"mode\": \"changed\",
  \"crate\": \"\",
  \"tests\": \"unit\",
  \"head\": \"{A}\",
  \"base\": \"{B}\",
  \"clean_tree\": false,
  \"tool\": \"xtask schemata\",
  \"jobs\": 4,
  \"seconds\": 61,
  \"result\": \"fail\",
  \"generated\": 9,
  \"unviable\": 3,
  \"searched\": 1,
  \"site\": 1,
  \"killed\": 2,
  \"survived\": 3,
  \"unreached\": 2,
  \"cfg\": 1,
  \"timed_out\": 1,
  \"undecided\": 0,
  \"rerun\": 1,
  \"survived_without_reason\": 1,
  \"reasons\": 2,
  \"rows\": [
    {{\"crate\": \"a\", \"genre\": \"literal\", \"generated\": 9, \"unviable\": 3, \"searched\": 1, \"site\": 1, \"killed\": 2, \"survived\": 3, \"unreached\": 2, \"cfg\": 1, \"timed_out\": 1, \"undecided\": 0, \"rerun\": 1}}
  ],
  \"findings\": [
    {{\"code\": \"MU001\", \"location\": \"a/src/lib.rs:6\", \"text\": \"the mutant `a \\\"b\\\"` survived\"}}
  ]
}}
"
        );
        assert_eq!(report.to_json(&verdict), expected);
        let empty = Verdict::default();
        let passing = Report {
            mode: "full",
            package: "a",
            unit: false,
            clean_tree: true,
            base: "",
            ..report.clone()
        };
        let text = passing.to_json(&empty);
        assert!(text.contains("\"result\": \"pass\""), "{text}");
        assert!(text.contains("\"tests\": \"all\""), "{text}");
        assert!(text.contains("\"crate\": \"a\""), "{text}");
        assert!(
            text.ends_with("  \"rows\": [],\n  \"findings\": []\n}\n"),
            "{text}"
        );
        let schema = include_str!("../../schema/mutants.schema.json");
        let schema = Document::strict(json::parse(schema.as_bytes()).unwrap()).unwrap();
        for text in [text, expected] {
            let document = Document::strict(json::parse(text.as_bytes()).unwrap()).unwrap();
            assert_eq!(json::check_schema(&document, &schema), Ok(()));
        }
    }

    // spec: none - CLAUDE.md, "Everything the CLI prints for machines has a
    // committed schema and a test": each code a run reports, `MU001` to
    // `MU010` (the last added in step A20, plan 6.10 "Cost"), is one the
    // schema admits.
    #[test]
    fn every_code_of_a_run_is_in_the_schema() {
        let schema = include_str!("../../schema/mutants.schema.json");
        let schema = Document::strict(json::parse(schema.as_bytes()).unwrap()).unwrap();
        let report = Report {
            mode: "full",
            package: "",
            unit: false,
            head: A,
            base: "",
            clean_tree: true,
            tool: "xtask schemata",
            jobs: 1,
            seconds: 1,
        };
        for code in [
            "MU001", "MU002", "MU003", "MU004", "MU005", "MU006", "MU007", "MU008", "MU009",
            "MU010",
        ] {
            let verdict = Verdict {
                findings: vec![Finding {
                    code,
                    location: "a".to_string(),
                    text: "b".to_string(),
                }],
                ..Verdict::default()
            };
            let text = report.to_json(&verdict);
            let document = Document::strict(json::parse(text.as_bytes()).unwrap()).unwrap();
            assert_eq!(json::check_schema(&document, &schema), Ok(()), "{code}");
        }
    }

    // spec: none - phase plan E0, 6.10: `target/gate/mutants-clean.json`
    // holds "the last revision at which a run was clean, written by
    // `xtask mutants --record`". What makes a run one that may be
    // recorded is this step's reading (row A16): it passed, it was whole,
    // and it was made on this very revision with nothing uncommitted.
    #[test]
    fn only_a_clean_whole_run_on_this_revision_is_recorded() {
        let empty = Verdict::default();
        let whole = Report {
            mode: "full",
            package: "",
            unit: false,
            head: A,
            base: "",
            clean_tree: true,
            tool: "xtask schemata",
            jobs: 1,
            seconds: 0,
        };
        let recorded = |report: &Report, verdict: &Verdict, head: &str, clean: bool| {
            record(Some(report.to_json(verdict).as_bytes()), head, clean)
        };
        let expected = format!("{{\"head\": \"{A}\"}}\n");
        assert_eq!(recorded(&whole, &empty, A, true), Ok(expected.clone()));
        let changed = Report {
            mode: "changed",
            base: B,
            unit: true,
            ..whole.clone()
        };
        assert_eq!(recorded(&changed, &empty, A, true), Ok(expected));
        let failed = verdict();
        for (report, verdict, head, clean, why) in [
            (whole.clone(), &failed, A, true, "the last run did not pass"),
            (
                Report {
                    package: "a",
                    ..whole.clone()
                },
                &empty,
                A,
                true,
                "the last run was `--full --crate a`, not the whole workspace",
            ),
            (
                Report {
                    clean_tree: false,
                    ..whole.clone()
                },
                &empty,
                A,
                true,
                "the last run was made on a tree with uncommitted changes",
            ),
            (
                whole.clone(),
                &empty,
                B,
                true,
                "the last run was made at 0123456789abcdef0123456789abcdef01234567 and HEAD is 89abcdef0123456789abcdef0123456789abcdef",
            ),
            (
                whole.clone(),
                &empty,
                A,
                false,
                "the tree has uncommitted changes",
            ),
        ] {
            assert_eq!(
                recorded(&report, verdict, head, clean),
                Err(why.to_string())
            );
        }
        assert_eq!(
            record(None, A, true),
            Err("there is no report of a run, target/gate/mutants.json".to_string())
        );
        for text in ["", "[]", "{}", "{\"result\": \"pass\"}"] {
            assert_eq!(
                record(Some(text.as_bytes()), A, true),
                Err("target/gate/mutants.json is not the report of a run".to_string()),
                "{text}"
            );
        }
    }
}
