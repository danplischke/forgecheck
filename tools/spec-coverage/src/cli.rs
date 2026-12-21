//! The command line. Phase plan E0, 2.6:
//! `check | quote <id> | report [--since-rows <old file>] |
//! untested --phase <p> | uncovered <document> | close <phase>`.
//!
//! Exit codes: 0 pass, 1 findings, 2 usage or environment error.

use std::borrow::Cow;
use std::collections::BTreeMap;

use testkit::args::{Args, ArgsError};
use testkit::json::{Member, Number, Value, Writer};
use testkit::tsv;

use crate::check::{Checked, Options, check};
use crate::close::{Closing, close, untested};
use crate::rows::{Status, is_phase};
use crate::{Error, Finding, Tree};

/// The commands, for the usage message.
pub const USAGE: &str = "spec-coverage [--root <dir>] [--format text|json] check [--generated <document>=<file>]\n\
spec-coverage [--root <dir>] [--format text|json] quote <id>\n\
spec-coverage [--root <dir>] [--format text|json] report [--since-rows <old file>]\n\
spec-coverage [--root <dir>] [--format text|json] untested --phase <phase>\n\
spec-coverage [--root <dir>] [--format text|json] uncovered <document> [--unrowed]\n\
spec-coverage [--root <dir>] [--format text|json] close <phase>";

/// What a command produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The exit code: 0 pass, 1 findings, 2 usage or environment error.
    pub code: u8,
    /// What goes to standard output.
    pub stdout: String,
    /// What goes to standard error.
    pub stderr: String,
    /// The files `close` wants written: path below the root, and content.
    pub writes: Vec<(String, String)>,
}

/// What a command found, before it is formatted.
#[derive(Debug, Default)]
struct Report {
    command: &'static str,
    findings: Vec<Finding>,
    lines: Vec<String>,
    code: u8,
    writes: Vec<(String, String)>,
}

/// Takes `--root <dir>` out of the arguments: the directory, if given, and
/// the arguments that remain.
pub fn root(arguments: &[String]) -> Result<(Option<String>, Vec<String>), Error> {
    let mut args = Args::new(arguments.iter().cloned());
    let root = args.value("--root").map_err(usage)?;
    let mut rest = Vec::new();
    let mut literal = false;
    let mut skip = false;
    for argument in arguments {
        if skip {
            skip = false;
        } else if !literal && argument == "--root" {
            skip = true;
        } else if !literal && argument.starts_with("--root=") {
        } else {
            literal |= argument == "--";
            rest.push(argument.clone());
        }
    }
    Ok((root, rest))
}

fn usage(error: ArgsError) -> Error {
    Error::Usage(format!("{error}\n{USAGE}"))
}

/// Runs the command `arguments` (without the program name and without
/// `--root`) on `tree`.
pub fn run(arguments: &[String], tree: &dyn Tree) -> Outcome {
    let mut args = Args::new(arguments.iter().cloned());
    let json = match args.value("--format") {
        Ok(None) => false,
        Ok(Some(format)) if format == "text" => false,
        Ok(Some(format)) if format == "json" => true,
        Ok(Some(format)) => return failed(&Error::Usage(format!("no format `{format}`\n{USAGE}"))),
        Err(error) => return failed(&usage(error)),
    };
    match command(args, tree) {
        Ok(report) => Outcome {
            code: report.code,
            stdout: if json {
                as_json(&report)
            } else {
                as_text(&report)
            },
            stderr: String::new(),
            writes: report.writes,
        },
        Err(error) => failed(&error),
    }
}

fn failed(error: &Error) -> Outcome {
    Outcome {
        code: 2,
        stderr: format!("spec-coverage: {error}\n"),
        ..Outcome::default()
    }
}

fn command(mut args: Args, tree: &dyn Tree) -> Result<Report, Error> {
    let generated = args.value("--generated").map_err(usage)?;
    let since = args.value("--since-rows").map_err(usage)?;
    let phase = args.value("--phase").map_err(usage)?;
    let residue = args.flag("--unrowed").map_err(usage)?;
    let name = args.positional().map_err(usage)?;
    let operand = args.positional().map_err(usage)?;
    args.finish().map_err(usage)?;
    let wrong = |text: &str| Error::Usage(format!("{text}\n{USAGE}"));
    let name = name.ok_or_else(|| wrong("no command"))?;
    // Each option belongs to one command.
    let allowed = |own: &str| {
        (generated.is_none() || own == "check")
            && (since.is_none() || own == "report")
            && (phase.is_none() || own == "untested")
            && (!residue || own == "uncovered")
            && (operand.is_some() == ["quote", "uncovered", "close"].contains(&own))
    };
    if !allowed(&name) {
        return Err(wrong(&format!(
            "`{name}` is no command, or not with these arguments"
        )));
    }
    let mut options = Options::default();
    if let Some(pair) = &generated {
        let (document, file) = pair
            .split_once('=')
            .ok_or_else(|| wrong("--generated takes <document>=<file>"))?;
        options
            .generated
            .push((document.to_string(), file.to_string()));
    }
    let checked = check(tree, &options)?;
    let operand = operand.unwrap_or_default();
    match name.as_str() {
        "check" => Ok(check_report(checked)),
        "quote" => quote(tree, &checked, &operand),
        "report" => report(tree, &checked, since.as_deref()),
        "untested" => {
            let phase = phase.ok_or_else(|| wrong("`untested` needs --phase"))?;
            if !is_phase(&phase) {
                return Err(Error::Unknown(format!("phase `{phase}`")));
            }
            let lines = untested(&checked, &phase);
            Ok(Report {
                command: "untested",
                code: u8::from(!lines.is_empty()),
                lines,
                ..Report::default()
            })
        }
        "uncovered" => uncovered(&checked, &operand, residue),
        "close" => {
            if !is_phase(&operand) {
                return Err(Error::Unknown(format!("phase `{operand}`")));
            }
            match close(&checked, &operand) {
                None => Err(Error::Usage(format!("phase {operand} is closed already"))),
                Some(Closing::Refused(lines)) => Ok(Report {
                    command: "close",
                    code: 1,
                    lines,
                    ..Report::default()
                }),
                Some(Closing::Files(writes)) => Ok(Report {
                    command: "close",
                    lines: writes
                        .iter()
                        .map(|(path, _)| format!("wrote {path}"))
                        .collect(),
                    writes,
                    ..Report::default()
                }),
            }
        }
        _ => Err(wrong(&format!("`{name}` is no command"))),
    }
}

fn check_report(checked: Checked) -> Report {
    let mut lines = Vec::new();
    if let Some(phase) = checked
        .closed
        .last()
        .filter(|_| !checked.changed.is_empty())
    {
        lines.push(format!("rows whose source changed since {phase}:"));
        lines.extend(checked.changed.iter().cloned());
    }
    lines.push(format!(
        "{} rows of {} documents, {} findings",
        checked.rows.len(),
        checked.documents.len(),
        checked.findings.len()
    ));
    Report {
        command: "check",
        code: u8::from(!checked.findings.is_empty()),
        findings: checked.findings,
        lines,
        ..Report::default()
    }
}

/// `quote <id>`: where the row's quote stands, and the lines it stands on.
fn quote(tree: &dyn Tree, checked: &Checked, id: &str) -> Result<Report, Error> {
    let row = checked
        .rows
        .iter()
        .find(|row| row.id == id)
        .ok_or_else(|| Error::Unknown(format!("row `{id}`")))?;
    let mut lines = vec![format!("{} {}:{}", row.id, row.file, row.line)];
    let Some(source) = &row.source else {
        lines.push("the quote does not stand once where the row says".to_string());
        return Ok(Report {
            command: "quote",
            code: 1,
            lines,
            ..Report::default()
        });
    };
    let text = tree.need(&source.path)?;
    for (index, line) in text.split('\n').enumerate() {
        if (source.first..=source.last).contains(&(index + 1)) {
            lines.push(format!("{}:{}: {line}", source.path, index + 1));
        }
    }
    Ok(Report {
        command: "quote",
        lines,
        ..Report::default()
    })
}

/// `report`: rows per document by status and phase, the `not-applicable`
/// rows whose reason says that no tool can check the rule, and how many
/// rows are carried by how many tests (`tests <document> <tests>: <rows>`);
/// `// spec: none` tests
/// per crate, text without rows per class; with `--since-rows` the IDs the
/// row file has gained over an older copy.
fn report(tree: &dyn Tree, checked: &Checked, since: Option<&str>) -> Result<Report, Error> {
    let mut lines = Vec::new();
    for document in &checked.documents {
        let mut counts: BTreeMap<(Status, &str), usize> = BTreeMap::new();
        for row in checked.rows.iter().filter(|row| &row.document == document) {
            let phase = row.phase.as_deref().unwrap_or("-");
            *counts.entry((row.status, phase)).or_default() += 1;
        }
        let total: usize = counts.values().sum();
        lines.push(format!("rows {document}: {total}"));
        for ((status, phase), count) in counts {
            let status = status.name();
            lines.push(format!("rows {document} {status} {phase}: {count}"));
        }
        let rows = || checked.rows.iter().filter(|row| &row.document == document);
        let uncheckable = rows().filter(|row| row.uncheckable).count();
        lines.push(format!("not checkable {document}: {uncheckable}"));
        let mut tests: BTreeMap<usize, usize> = BTreeMap::new();
        for row in rows() {
            *tests.entry(row.tests).or_default() += 1;
        }
        for (carrying, count) in tests {
            lines.push(format!("tests {document} {carrying}: {count}"));
        }
    }
    for (krate, count) in &checked.none {
        lines.push(format!("spec: none {krate}: {count}"));
    }
    let mut classes: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for sentence in checked
        .unrowed
        .iter()
        .filter(|sentence| !sentence.information)
    {
        let class = sentence.class.as_deref().unwrap_or("unlisted");
        *classes.entry((&sentence.document, class)).or_default() += 1;
    }
    for ((document, class), count) in classes {
        lines.push(format!("unrowed {document} {class}: {count}"));
    }
    if let Some(old) = since {
        let old_text = tree.need(old)?;
        let known: std::collections::BTreeSet<&str> = tsv::rows(&old_text)
            .iter()
            .filter_map(|row| row.fields.first().copied())
            .collect();
        let document = known.iter().find_map(|id| {
            checked
                .documents
                .iter()
                .find(|d| id.starts_with(&format!("{d}:")))
        });
        let mut added: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for row in &checked.rows {
            if Some(&row.document) == document && !known.contains(row.id.as_str()) {
                added.entry(&row.section).or_default().push(row.number);
            }
        }
        for (section, mut numbers) in added {
            numbers.sort_unstable();
            lines.push(format!("added {section}: {}", ranges(&numbers)));
        }
    }
    Ok(Report {
        command: "report",
        lines,
        ..Report::default()
    })
}

/// Ascending numbers as `a-b` runs separated by commas.
pub(crate) fn ranges(numbers: &[usize]) -> String {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for &number in numbers {
        match runs.last_mut() {
            Some((_, last)) if *last + 1 == number => *last = number,
            _ => runs.push((number, number)),
        }
    }
    let shown: Vec<String> = runs
        .iter()
        .map(|&(first, last)| {
            if first == last {
                first.to_string()
            } else {
                format!("{first}-{last}")
            }
        })
        .collect();
    shown.join(",")
}

/// `uncovered <document>`: the sentences that neither a row nor
/// `unrowed.tsv` covers; with `--unrowed` also those a range holds, with
/// their class. On a page that a paged document cites but does not claim,
/// the list is information.
fn uncovered(checked: &Checked, document: &str, residue: bool) -> Result<Report, Error> {
    if !checked.documents.iter().any(|name| name == document) {
        return Err(Error::Unknown(format!("document `{document}`")));
    }
    let mut code = 0;
    let mut lines = Vec::new();
    for sentence in checked.unrowed.iter().filter(|s| s.document == document) {
        match &sentence.class {
            None => {
                code |= u8::from(!sentence.information);
                lines.push(format!(
                    "{}:{}: {}",
                    sentence.path, sentence.line, sentence.text
                ));
            }
            Some(class) if residue => lines.push(format!(
                "{}:{}: [{class}] {}",
                sentence.path, sentence.line, sentence.text
            )),
            Some(_) => {}
        }
    }
    Ok(Report {
        command: "uncovered",
        code,
        lines,
        ..Report::default()
    })
}

fn as_text(report: &Report) -> String {
    let mut out = String::new();
    for finding in &report.findings {
        out.push_str(&finding.to_string());
        out.push('\n');
    }
    for line in &report.lines {
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn member<'a>(name: &'static str, value: Value<'a>) -> Member<'a> {
    Member {
        name: Cow::Borrowed(name),
        // mutant-equivalent: (replace 0 with 1) the writer does not read the offset of a member.
        offset: 0,
        value,
    }
}

/// The report as one JSON object; its schema is
/// `tools/spec-coverage/schema/output.schema.json`.
fn as_json(report: &Report) -> String {
    let text = |text: &str| Value::String(Cow::Owned(text.to_string()));
    let findings = report
        .findings
        .iter()
        .map(|finding| {
            Value::Object(vec![
                member("code", text(finding.code)),
                member("file", text(&finding.file)),
                member(
                    "line",
                    Value::Number(Number::Int(i64::try_from(finding.line).unwrap_or(i64::MAX))),
                ),
                member("text", text(&finding.text)),
            ])
        })
        .collect();
    let value = Value::Object(vec![
        member("command", text(report.command)),
        member("findings", Value::Array(findings)),
        member(
            "lines",
            Value::Array(report.lines.iter().map(|l| text(l)).collect()),
        ),
    ]);
    match Writer::new().write(&value) {
        Ok(mut out) => {
            out.push('\n');
            out
        }
        // Not reachable: no repeated name, no number beyond 2^53, depth 3.
        Err(_) => String::from("{}\n"),
    }
}
