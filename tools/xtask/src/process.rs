//! The process checks of `cargo xtask process` (phase plan E0, 2.1):
//! `PH001` to `PH005` on the phase files, `TK001` on the kinds of test each
//! crate has, `EX001` on the expectation files and `PV004` on the source
//! notes of engine crates.
//!
//! The checks are functions of [`Facts`], the files of the tree that they
//! read; [`facts`] gathers them, [`check`] judges them. No check needs
//! `git`, the clock or the network.
//!
//! The file formats, as fixed in step A7a:
//!
//! - `docs/phases/phases.tsv`: the header `phase plan crate approved
//!   closed` and one line per crate. `plan` is the stem of the plan file
//!   (`docs/phases/<plan>-plan.md`; E0a and E0b share the plan `E0`),
//!   `approved` and `closed` are a date `YYYY-MM-DD` or `-`.
//! - Review files of a plan: `<plan>-review.md` (number 1),
//!   `<plan>-review-<n>.md`, and the check of the fixes
//!   `<plan>-check-<n>.md`, which holds the line `full review: requested`
//!   or `full review: not requested`. A file is later than another when
//!   its number is greater. A finding is a heading, a list item `- **` or
//!   a paragraph `**` that begins with an ID (`S1`, `M2`, `m3`, with an
//!   optional prefix such as `R2-`) and a full stop; its severity word is
//!   the heading it stands under (`Severe`, `Major`, `Minor`).
//! - `docs/phases/<phase>-report.md`: the lines `criterion <id>: met:
//!   <evidence>` or `criterion <id>: not met: <evidence>` (the second is
//!   a finding of its own: a closed phase has every criterion met), `gate report:
//!   <file>.json <sha256>`, `tree hash: <sha256>` and `dependencies
//!   revisited: ...`.
//! - `tools/xtask/test-kinds.tsv`: the header `crate kind reason`.
//! - `tests/expected/CHANGES.tsv`: the header `path sha256 reason`.

use crate::error::{Finding, XtaskError};
use crate::gate::ReportFacts;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use testkit::{rustlex, tsv};

/// The table of phases, crates and dates, relative to the root.
pub const PHASES_FILE: &str = "docs/phases/phases.tsv";
/// The table of the test kinds a crate has no test of, with the reason.
pub const KINDS_FILE: &str = "tools/xtask/test-kinds.tsv";
/// The table of the changes of expectation files.
pub const CHANGES_FILE: &str = "tests/expected/CHANGES.tsv";
/// The corpus manifest (phase plan E0, 6.12).
pub const MANIFEST_FILE: &str = "tools/corpus/manifest.tsv";
/// The document registry of `spec-coverage`.
pub const REGISTRY_FILE: &str = "spec-coverage/documents.tsv";
/// The eight kinds of test (CLAUDE.md, "Test-driven development").
pub const KINDS: [&str; 8] = [
    "unit",
    "integration",
    "expectation",
    "oracle",
    "property",
    "fuzz",
    "simulation",
    "benchmark",
];
/// The least number of characters of a reason.
pub const REASON_LENGTH: usize = 20;
/// The position of `fuzz` in [`KINDS`].
const FUZZ: usize = 5;
/// The position of `simulation` in [`KINDS`].
const SIMULATION: usize = 6;
/// The reason that answers the `simulation` kind of a crate marked pure in
/// [`crate::deps::LAYERS_FILE`] (phase plan E1, row plan:3.14:43).
pub const PURE_REASON: &str = "pure (plan 3.14)";

const PHASES_HEADER: [&str; 5] = ["phase", "plan", "crate", "approved", "closed"];
const KINDS_HEADER: [&str; 3] = ["crate", "kind", "reason"];
const CHANGES_HEADER: [&str; 3] = ["path", "sha256", "reason"];
const PHASE_DIR: &str = "docs/phases";
const EXPECTED_DIR: &str = "tests/expected/";
const GATE_DIR: &str = "target/gate";
/// The parts a plan has a heading for: the name the finding prints and the
/// words a heading must contain, in lower case.
const PLAN_PARTS: [(&str, &str); 8] = [
    ("scope", "scope"),
    ("public API", "public api"),
    ("specification sections", "specification"),
    ("test list", "test list"),
    ("resource budget", "resource"),
    (
        "data structures and algorithms",
        "data structures and algorithms",
    ),
    ("risks", "risk"),
    ("exit criteria", "exit criteria"),
];

/// The files of a tree the process checks read: path relative to the root,
/// with `/` between the parts, and content. A file whose content no check
/// reads (anything below a crate that is neither Rust source nor the
/// manifest) is present with empty content.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// Path and content.
    pub files: BTreeMap<String, Vec<u8>>,
}

impl Facts {
    pub(crate) fn text(&self, path: &str) -> Option<&str> {
        self.files
            .get(path)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
    }

    /// The paths below `prefix`, which ends with `/`, with their content.
    pub(crate) fn below<'a>(
        &'a self,
        prefix: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a [u8])> + 'a {
        self.files
            .range(prefix.to_string()..)
            .take_while(move |(path, _)| path.starts_with(prefix))
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
    }

    /// The directories directly below `crates/` and `tools/` that hold a
    /// `Cargo.toml`.
    pub(crate) fn crates(&self) -> BTreeSet<String> {
        self.files
            .keys()
            .filter_map(|path| path.strip_suffix("/Cargo.toml"))
            .filter(|dir| {
                dir.strip_prefix("crates/")
                    .or_else(|| dir.strip_prefix("tools/"))
                    .is_some_and(|name| !name.is_empty() && !name.contains('/'))
            })
            .map(str::to_string)
            .collect()
    }
}

pub(crate) fn finding(
    code: &'static str,
    location: impl Into<String>,
    text: impl Into<String>,
) -> Finding {
    Finding {
        code,
        location: location.into(),
        text: text.into(),
    }
}

pub(crate) fn environment(text: String) -> XtaskError {
    XtaskError::Environment(text)
}

/// The rows of a table after its header line. A file that is missing, not
/// text, not a strict table of `N` columns or without the header is an
/// environment error: a gate that cannot read its data has not run.
fn table<'a, const N: usize>(
    facts: &'a Facts,
    path: &str,
    header: [&str; N],
) -> Result<Vec<tsv::Row<'a>>, XtaskError> {
    let text = facts
        .text(path)
        .ok_or_else(|| environment(format!("{path}: missing or not text")))?;
    rows_of(text, path, header)
}

/// The rows of the table `text`, read from `path`, after its header line;
/// as [`table`].
fn rows_of<'a, const N: usize>(
    text: &'a str,
    path: &str,
    header: [&str; N],
) -> Result<Vec<tsv::Row<'a>>, XtaskError> {
    let mut rows = tsv::rows_strict(text, N)
        .map_err(|error| environment(format!("{path}: {error}")))?
        .into_iter();
    match rows.next() {
        Some(first) if first.fields == header => Ok(rows.collect()),
        _ => Err(environment(format!(
            "{path}: line 1: the header is not {}",
            header.join("<tab>")
        ))),
    }
}

/// The crate directories a tree has at the end of `phase`: those that
/// `text`, the content of `docs/phases/phases.tsv`, gives that phase or a
/// phase on an earlier line, in the table's order. A phase the table does
/// not name is an environment error: there is nothing to judge it by.
pub(crate) fn crates_at_end_of(text: &str, phase: &str) -> Result<Vec<String>, XtaskError> {
    let rows = rows_of(text, PHASES_FILE, PHASES_HEADER)?;
    let last = rows
        .iter()
        .rposition(|row| row.fields.first() == Some(&phase))
        .ok_or_else(|| environment(format!("{PHASES_FILE}: no line names the phase {phase}")))?;
    Ok(rows
        .iter()
        .take(last + 1)
        .filter_map(|row| row.fields.get(2).map(|krate| (*krate).to_string()))
        .collect())
}

/// One line of `docs/phases/phases.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PhaseRow<'a> {
    line: usize,
    phase: &'a str,
    plan: &'a str,
    krate: &'a str,
    approved: &'a str,
    closed: &'a str,
}

fn phase_rows(facts: &Facts) -> Result<Vec<PhaseRow<'_>>, XtaskError> {
    Ok(table(facts, PHASES_FILE, PHASES_HEADER)?
        .into_iter()
        .filter_map(|row| match row.fields.as_slice() {
            [phase, plan, krate, approved, closed] => Some(PhaseRow {
                line: row.line,
                phase,
                plan,
                krate,
                approved,
                closed,
            }),
            _ => None,
        })
        .collect())
}

/// Whether `text` is a date `YYYY-MM-DD` with a month of 1 to 12 and a day
/// of 1 to 31. No calendar is consulted: the check is on the form.
pub(crate) fn is_date(text: &str) -> bool {
    let mut parts = text.split('-');
    let mut number = |digits: usize, low: u32, high: u32| {
        parts.next().is_some_and(|part| {
            part.len() == digits
                && part.bytes().all(|b| b.is_ascii_digit())
                && part.parse().is_ok_and(|n: u32| (low..=high).contains(&n))
        })
    };
    // mutant-equivalent: (9999 with 10000) a part of four digits is at most
    // 9999, so the bound 10000 accepts the same parts.
    number(4, 0, 9999) && number(2, 1, 12) && number(2, 1, 31) && parts.next().is_none()
}

/// A heading of a Markdown text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Heading<'a> {
    line: usize,
    level: usize,
    text: &'a str,
}

/// The lines of a Markdown text outside fenced code blocks, numbered from 1.
fn prose_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut fenced = false;
    text.lines().enumerate().filter_map(move |(index, line)| {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            return None;
        }
        (!fenced).then_some((index + 1, line))
    })
}

fn heading(line: usize, text: &str) -> Option<Heading<'_>> {
    let rest = text.trim_start_matches('#');
    let level = text.len() - rest.len();
    ((1..=6).contains(&level) && rest.starts_with(' ')).then(|| Heading {
        line,
        level,
        text: rest.trim(),
    })
}

fn headings(text: &str) -> Vec<Heading<'_>> {
    prose_lines(text)
        .filter_map(|(line, text)| heading(line, text))
        .collect()
}

/// The lines `first..end` of the section the heading at `index` opens: it
/// ends before the next heading of the same or a higher level.
fn section(headings: &[Heading<'_>], index: usize) -> (usize, usize) {
    let Some(opening) = headings.get(index) else {
        return (0, 0);
    };
    let end = headings
        .iter()
        .skip(index + 1)
        .find(|next| next.level <= opening.level)
        .map_or(usize::MAX, |next| next.line);
    (opening.line, end)
}

/// The section of the first heading that contains `words` (lower case).
fn section_named(headings: &[Heading<'_>], words: &str) -> Option<(usize, usize)> {
    headings
        .iter()
        .position(|heading| heading.text.to_lowercase().contains(words))
        .map(|index| section(headings, index))
}

/// The section of the exit criteria of `phase`: the subsection of the
/// exit-criteria section whose heading names the phase as a word, or the
/// whole section when no subsection does.
fn criteria_section(headings: &[Heading<'_>], phase: &str) -> Option<(usize, usize)> {
    let whole = section_named(headings, "exit criteria")?;
    let own = headings.iter().position(|heading| {
        heading.line > whole.0
            && heading.line < whole.1
            && heading
                .text
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| word == phase)
    });
    Some(own.map_or(whole, |index| section(headings, index)))
}

/// The IDs of the exit criteria: the first cell of every table line of the
/// section after the two lines that head each table.
fn criteria(plan: &str, lines: (usize, usize)) -> Vec<&str> {
    let mut ids = Vec::new();
    // mutant-equivalent: (0usize with 1usize) the line `lines.0` is a
    // heading, at least line 1, which comes before every table line of the
    // section and sets the run to 0.
    let mut run = 0usize;
    for (line, text) in prose_lines(plan) {
        // mutant-equivalent: (`<=` with `<`, `>=` with `>`) the lines
        // `lines.0` and `lines.1` are headings, which do not begin with `|`
        // and set the run to 0 either way.
        if line <= lines.0 || line >= lines.1 || !text.starts_with('|') {
            run = 0;
            continue;
        }
        run += 1;
        let cell = text.split('|').nth(1).map_or("", str::trim);
        if run > 2 && !cell.is_empty() {
            ids.push(cell);
        }
    }
    ids
}

/// `PH001` for one plan file: a heading for each of the eight parts, and
/// the test list before the data structures.
fn plan_findings(path: &str, plan: &str) -> Vec<Finding> {
    let headings = headings(plan);
    let place = |words: &str| {
        headings
            .iter()
            .find(|heading| heading.text.to_lowercase().contains(words))
            .map(|heading| heading.line)
    };
    let mut findings: Vec<Finding> = PLAN_PARTS
        .iter()
        .filter(|(_, words)| place(words).is_none())
        .map(|(name, _)| finding("PH001", path, format!("no heading for: {name}")))
        .collect();
    if let (Some(tests), Some(data)) = (place("test list"), place("data structures and algorithms"))
        && tests > data
    {
        findings.push(finding(
            "PH001",
            format!("{path}:{tests}"),
            format!("the test-list heading comes after the data-structures heading (line {data})"),
        ));
    }
    findings
}

/// The ID a finding line begins with: an optional prefix of one capital
/// letter, digits and a hyphen (`R2-`), one of `S`, `M`, `m`, and digits,
/// followed by a full stop.
fn finding_id(text: &str) -> Option<&str> {
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    let mut length = 0usize;
    let mut rest = text;
    if let Some(after) = rest.strip_prefix(|c: char| c.is_ascii_uppercase()) {
        let count = digits(after);
        if count > 0 && after.get(count..).is_some_and(|tail| tail.starts_with('-')) {
            length = 2 + count;
            rest = after.get(count + 1..)?;
        }
    }
    let after = rest.strip_prefix(['S', 'M', 'm'])?;
    let count = digits(after);
    if count == 0 || !after.get(count..)?.starts_with('.') {
        return None;
    }
    text.get(..length + 1 + count)
}

/// Whether `id` stands in `text` as a whole: not inside a longer ID or word.
fn names(text: &str, id: &str) -> bool {
    text.match_indices(id).any(|(start, _)| {
        let before = text.get(..start).and_then(|head| head.chars().next_back());
        let after = text
            .get(start + id.len()..)
            .and_then(|tail| tail.chars().next());
        !before.is_some_and(|c| c.is_alphanumeric() || c == '-')
            && !after.is_some_and(char::is_alphanumeric)
    })
}

/// A finding of a review or check file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Noted {
    line: usize,
    id: String,
    severe: bool,
}

/// What a review or check file holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Review {
    noted: Vec<Noted>,
    findings: Vec<Finding>,
    /// The line of `full review: requested` or `full review: not
    /// requested`, and whether it is the former.
    verdict: Option<(usize, bool)>,
}

/// The severity a heading names: its first word is `Severe` (true),
/// `Major` or `Minor` (false).
fn severity(heading: &str) -> Option<bool> {
    let word = heading
        .split(|c: char| !c.is_alphabetic())
        .find(|word| !word.is_empty())?
        .to_lowercase();
    match word.as_str() {
        "severe" => Some(true),
        "major" | "minor" => Some(false),
        _ => None,
    }
}

fn read_review(path: &str, text: &str) -> Review {
    let mut review = Review::default();
    // The level of the severity heading in force, and whether it is Severe.
    let mut under: Option<(usize, bool)> = None;
    for (line, content) in prose_lines(text) {
        match content.trim() {
            "full review: requested" => review.verdict = Some((line, true)),
            "full review: not requested" => review.verdict = Some((line, false)),
            _ => {}
        }
        let title = heading(line, content);
        if let Some(title) = title {
            if under.is_some_and(|(level, _)| title.level <= level) {
                under = None;
            }
            if under.is_none()
                && let Some(severe) = severity(title.text)
            {
                under = Some((title.level, severe));
                continue;
            }
        }
        let item = content.strip_prefix("- **");
        let candidate = match (title, item) {
            (Some(title), _) => title.text,
            (None, Some(item)) => item,
            (None, None) => match content.strip_prefix("**") {
                Some(paragraph) => paragraph,
                None => continue,
            },
        };
        let place = format!("{path}:{line}");
        match (finding_id(candidate), under) {
            (Some(id), Some((_, severe))) => review.noted.push(Noted {
                line,
                id: id.to_string(),
                severe,
            }),
            (Some(id), None) => {
                review.findings.push(finding(
                    "PH002",
                    place,
                    format!(
                        "the finding {id} stands under no severity heading (Severe, Major, Minor)"
                    ),
                ));
                review.noted.push(Noted {
                    line,
                    id: id.to_string(),
                    severe: false,
                });
            }
            (None, Some(_)) if title.is_some() || item.is_some() => {
                review
                    .findings
                    .push(finding("PH002", place, "a finding line without an ID"));
            }
            (None, _) => {}
        }
    }
    review
}

/// The number and kind of a review or check file of the plan `stem`:
/// `<stem>-review.md` is review 1, `<stem>-review-<n>.md` review `n`,
/// `<stem>-check-<n>.md` check `n`. The second part is true for a check.
fn review_file(stem: &str, path: &str) -> Option<(u32, bool)> {
    let name = path
        .strip_prefix(PHASE_DIR)?
        .strip_prefix('/')?
        .strip_prefix(stem)?
        .strip_suffix(".md")?;
    if name == "-review" {
        return Some((1, false));
    }
    let (number, check) = match name.strip_prefix("-review-") {
        Some(number) => (number, false),
        None => (name.strip_prefix("-check-")?, true),
    };
    // An empty number has all its digits and fails to parse.
    number
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| number.parse().ok())
        .flatten()
        .map(|number| (number, check))
}

/// `PH002` for one plan and its review and check files.
fn review_findings(facts: &Facts, stem: &str, plan_path: &str, plan: &str) -> Vec<Finding> {
    let mut files: Vec<(u32, bool, &str, Review)> = facts
        .below("docs/phases/")
        .filter_map(|(path, bytes)| {
            let (number, check) = review_file(stem, path)?;
            let text = String::from_utf8_lossy(bytes);
            Some((number, check, path, read_review(path, &text)))
        })
        .collect();
    files.sort_by(|a, b| (a.0, a.2).cmp(&(b.0, b.2)));
    if !files.iter().any(|(_, check, _, _)| !check) {
        return vec![finding(
            "PH002",
            plan_path,
            format!("the phase has no review file {PHASE_DIR}/{stem}-review.md"),
        )];
    }
    let block: String = section_named(&headings(plan), "review resolution")
        .map(|(first, end)| {
            prose_lines(plan)
                .filter(|(line, _)| *line > first && *line < end)
                .map(|(_, text)| format!("{text}\n"))
                .collect()
        })
        .unwrap_or_default();
    let mut findings = Vec::new();
    for (number, check, path, review) in &files {
        findings.extend(review.findings.iter().cloned());
        for noted in &review.noted {
            if !names(&block, &noted.id) {
                findings.push(finding(
                    "PH002",
                    format!("{path}:{}", noted.line),
                    format!(
                        "the resolution block of {plan_path} does not name the finding {}",
                        noted.id
                    ),
                ));
            }
        }
        let later = |review_only: bool| {
            files
                .iter()
                .any(|(other, is_check, _, _)| other > number && !(review_only && *is_check))
        };
        let severe = review.noted.iter().find(|noted| noted.severe);
        if *check {
            match review.verdict {
                None => findings.push(finding(
                    "PH002",
                    *path,
                    "a check file holds the line \"full review: requested\" or \"full review: \
                     not requested\"; this one has neither",
                )),
                Some((line, true)) if !later(true) => findings.push(finding(
                    "PH002",
                    format!("{path}:{line}"),
                    "the check asks for the full review and the phase has no later review file",
                )),
                Some(_) => {}
            }
            if let Some(noted) = severe.filter(|_| !later(true)) {
                findings.push(finding(
                    "PH002",
                    format!("{path}:{}", noted.line),
                    format!(
                        "the check records the severe finding {} and the phase has no later \
                         review file",
                        noted.id
                    ),
                ));
            }
        } else if let Some(noted) = severe.filter(|_| !later(false)) {
            findings.push(finding(
                "PH002",
                format!("{path}:{}", noted.line),
                format!(
                    "the finding {} is severe and the phase has no later check file or review \
                     file",
                    noted.id
                ),
            ));
        }
    }
    findings
}

/// `PH005` for one plan: every corpus set its exit criteria name (`--set
/// <name>`) has a file in the manifest.
fn corpus_findings(facts: &Facts, plan_path: &str, plan: &str) -> Vec<Finding> {
    let Some((first, end)) = section_named(&headings(plan), "exit criteria") else {
        return Vec::new();
    };
    let listed: Option<BTreeSet<&str>> = facts.text(MANIFEST_FILE).map(|text| {
        let mut rows = tsv::rows(text).into_iter();
        let column = rows
            .next()
            .and_then(|header| header.fields.iter().position(|name| *name == "sets"));
        rows.filter_map(|row| column.and_then(|column| row.fields.get(column).copied()))
            .flat_map(|sets| sets.split(','))
            .map(str::trim)
            .collect()
    });
    let mut findings = Vec::new();
    for (line, text) in prose_lines(plan).filter(|(line, _)| *line > first && *line < end) {
        for (_, after) in text
            .match_indices("--set ")
            .filter_map(|(at, word)| text.get(at + word.len()..).map(|after| (at, after)))
        {
            let length = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .unwrap_or(after.len());
            let set = after.get(..length).unwrap_or_default();
            let problem = match &listed {
                _ if set.is_empty() => continue,
                None => "is missing",
                Some(sets) if !sets.contains(set) => "lists no file of it",
                Some(_) => continue,
            };
            findings.push(finding(
                "PH005",
                format!("{plan_path}:{line}"),
                format!(
                    "the exit criteria name the corpus set {set:?} and {MANIFEST_FILE} {problem}"
                ),
            ));
        }
    }
    findings
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `PH004` for one closed phase: the phase report and the gate reports it
/// cites.
fn report_findings(facts: &Facts, row: &PhaseRow<'_>, plan: Option<&str>) -> Vec<Finding> {
    let path = format!("{PHASE_DIR}/{}-report.md", row.phase);
    let Some(report) = facts.text(&path) else {
        return vec![finding(
            "PH004",
            format!("{PHASES_FILE}:{}", row.line),
            format!("the phase {} is closed and {path} is missing", row.phase),
        )];
    };
    let wanted: Vec<&str> = plan
        .and_then(|plan| {
            Some(criteria(
                plan,
                criteria_section(&headings(plan), row.phase)?,
            ))
        })
        .unwrap_or_default();
    let mut findings = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut gates: Vec<(usize, &str, &str)> = Vec::new();
    let mut tree: Option<&str> = None;
    let mut revisited = false;
    for (index, raw) in report.lines().enumerate() {
        let place = format!("{path}:{}", index + 1);
        let line = raw.strip_prefix("- ").unwrap_or(raw);
        if let Some(rest) = line.strip_prefix("criterion ") {
            let parsed = rest.split_once(": ").and_then(|(id, tail)| {
                let (met, evidence) = match tail.strip_prefix("met: ") {
                    Some(evidence) => (true, evidence),
                    None => (false, tail.strip_prefix("not met: ")?),
                };
                (!evidence.trim().is_empty()).then_some((id, met))
            });
            match parsed {
                None => findings.push(finding(
                    "PH004",
                    place,
                    "a criterion line reads \"criterion <id>: met: <evidence>\" or \"criterion \
                     <id>: not met: <evidence>\"",
                )),
                Some((id, _)) if !wanted.contains(&id) => findings.push(finding(
                    "PH004",
                    place,
                    format!("the plan has no exit criterion {id}"),
                )),
                Some((id, met)) => {
                    if !seen.insert(id) {
                        findings.push(finding(
                            "PH004",
                            place,
                            format!("a second line for the exit criterion {id}"),
                        ));
                    } else if !met {
                        // docs/plan.md, section 4: a phase is done when
                        // every criterion "is reported as met".
                        findings.push(finding(
                            "PH004",
                            place,
                            format!(
                                "the phase {} is closed and its exit criterion {id} is reported \
                                 as not met",
                                row.phase
                            ),
                        ));
                    }
                }
            }
        } else if let Some(rest) = line.strip_prefix("gate report: ") {
            match rest.split_once(' ') {
                Some((file, hash))
                    if file.ends_with(".json") && !file.contains('/') && is_sha256(hash) =>
                {
                    gates.push((index + 1, file, hash));
                }
                _ => findings.push(finding(
                    "PH004",
                    place,
                    "a gate-report line reads \"gate report: <file>.json <sha256>\"",
                )),
            }
        } else if let Some(rest) = line.strip_prefix("tree hash: ") {
            if is_sha256(rest) {
                tree = Some(rest);
            } else {
                findings.push(finding(
                    "PH004",
                    place,
                    "a tree-hash line reads \"tree hash: <sha256>\"",
                ));
            }
        } else if line.starts_with("dependencies revisited:") {
            revisited = true;
        }
    }
    for (line, file, hash) in &gates {
        let cited = format!("{GATE_DIR}/{file}");
        let Some(bytes) = facts.files.get(&cited) else {
            continue;
        };
        let place = format!("{path}:{line}");
        match crate::tree::text_hash(bytes) {
            Ok(actual) if actual == *hash => {}
            Ok(actual) => findings.push(finding(
                "PH004",
                place.clone(),
                format!("the SHA-256 of {cited} is {actual}, the phase report says {hash}"),
            )),
            Err(error) => findings.push(finding("PH004", place.clone(), error.to_string())),
        }
        match ReportFacts::parse(bytes) {
            Err(error) => findings.push(finding(
                "PH004",
                place,
                format!("{cited} is no gate report: {error}"),
            )),
            Ok(gate) => {
                if let Some(tree) = tree.filter(|tree| *tree != gate.tree_hash) {
                    findings.push(finding(
                        "PH004",
                        place.clone(),
                        format!(
                            "the tree hash of {cited} is {}, the phase report says {tree}",
                            gate.tree_hash
                        ),
                    ));
                }
                if !gate.pass {
                    findings.push(finding(
                        "PH004",
                        place,
                        format!("the result of {cited} is not pass"),
                    ));
                }
            }
        }
    }
    let missing = |text: String| finding("PH004", path.clone(), text);
    for id in wanted.iter().filter(|id| !seen.contains(*id)) {
        findings.push(missing(format!("no line for the exit criterion {id}")));
    }
    if !gates
        .iter()
        .any(|(_, file, _)| file.ends_with("-nightly.json"))
    {
        findings.push(missing(
            "no line \"gate report: <triple>-nightly.json <sha256>\"".to_string(),
        ));
    }
    if tree.is_none() {
        findings.push(missing("no line \"tree hash: <sha256>\"".to_string()));
    }
    if !revisited {
        findings.push(missing("no line \"dependencies revisited:\"".to_string()));
    }
    findings
}

/// Whether a Rust source text holds a function with `#[test]`. A text the
/// item scanner cannot read holds none.
fn has_test(text: &str) -> bool {
    rustlex::items(text).is_ok_and(|items| items.functions.iter().any(|function| function.test))
}

/// Whether a Rust source text calls `prop::check` or
/// `prop::check_regressions`: the tokens `prop`, `::`, the name, `(` in a
/// row, comments and white space aside.
fn calls_prop_check(text: &str) -> bool {
    let words: Vec<&str> = rustlex::tokens(text)
        .iter()
        .filter(|token| !token.kind.is_trivia())
        .filter_map(|token| token.span.text(text))
        .collect();
    words.windows(4).any(|window| match window {
        ["prop", "::", name, "("] => matches!(*name, "check" | "check_regressions"),
        _ => false,
    })
}

/// The kinds of test the crate in `dir` has, found by place (phase plan E0,
/// 2.1, `TK001`), in the order of [`KINDS`].
fn kinds_present(facts: &Facts, dir: &str) -> [bool; 8] {
    let mut present = [false; 8];
    let prefix = format!("{dir}/");
    for (path, bytes) in facts.below(&prefix) {
        let Some(local) = path.strip_prefix(prefix.as_str()) else {
            continue;
        };
        let rust = local.ends_with(".rs");
        let text = String::from_utf8_lossy(bytes);
        let [
            unit,
            integration,
            expectation,
            oracle,
            property,
            fuzz,
            simulation,
            benchmark,
        ] = &mut present;
        if let Some(below) = local.strip_prefix("tests/") {
            *integration |= rust && has_test(&text);
            *expectation |= below.starts_with("expected/");
            *oracle |= below.starts_with("oracle");
            *property |= rust && calls_prop_check(&text);
        } else if local.starts_with("src/") {
            *unit |= rust && has_test(&text);
            *property |= rust && calls_prop_check(&text);
        } else {
            *fuzz |= rust && local.starts_with("fuzz/");
            *simulation |= rust && local.starts_with("sim/");
            *benchmark |= rust && local.starts_with("benches/");
        }
    }
    present
}

/// The row of [`crate::deps::LAYERS_FILE`] of each crate directory that
/// has one; none when the file is missing, since `xtask deps` demands it
/// (`DP005`). A package is named by its manifest's `package.name`,
/// otherwise by the last part of its directory.
fn crate_layers<'a>(
    facts: &Facts,
    crates: &'a BTreeSet<String>,
) -> Result<BTreeMap<&'a str, crate::deps::Layer>, XtaskError> {
    let path = crate::deps::LAYERS_FILE;
    if !facts.files.contains_key(path) {
        return Ok(BTreeMap::new());
    }
    let text = facts
        .text(path)
        .ok_or_else(|| environment(format!("{path}: not text")))?;
    let layers =
        crate::deps::parse_layers(text).map_err(|error| environment(format!("{path}: {error}")))?;
    Ok(crates
        .iter()
        .filter_map(|dir| {
            let named = facts
                .text(&format!("{dir}/Cargo.toml"))
                .and_then(|text| crate::manifest::parse(text).ok())
                .and_then(|manifest| manifest.name);
            let base = dir.rsplit('/').next().unwrap_or(dir);
            let name = named.as_deref().unwrap_or(base);
            let layer = layers.iter().find(|layer| layer.name == name)?;
            Some((dir.as_str(), layer.clone()))
        })
        .collect())
}

/// `TK001`: every crate has, for each kind, a test or a line with a reason;
/// the `simulation` kind of a crate marked pure is answered by
/// [`PURE_REASON`]; the `fuzz` kind of a crate marked `parser` or `decoder`
/// is answered only by a fuzz target (CLAUDE.md, rule 9).
fn kind_findings(facts: &Facts, crates: &BTreeSet<String>) -> Result<Vec<Finding>, XtaskError> {
    let present: BTreeMap<&str, [bool; 8]> = crates
        .iter()
        .map(|dir| (dir.as_str(), kinds_present(facts, dir)))
        .collect();
    let layers = crate_layers(facts, crates)?;
    let pure = |dir: &str| layers.get(dir).is_some_and(|layer| layer.pure);
    let parses = |dir: &str| layers.get(dir).and_then(|layer| layer.parses);
    let mut findings = Vec::new();
    let mut excused: BTreeSet<(&str, usize)> = BTreeSet::new();
    for row in table(facts, KINDS_FILE, KINDS_HEADER)? {
        let [krate, kind, reason] = row.fields.as_slice() else {
            continue;
        };
        let mut reject = |text: String| {
            findings.push(finding("TK001", format!("{KINDS_FILE}:{}", row.line), text));
        };
        let Some(index) = KINDS.iter().position(|known| known == kind) else {
            reject(format!("{kind:?} is none of the eight test kinds"));
            continue;
        };
        let Some(has) = present.get(krate) else {
            reject(format!("{krate} is not a crate"));
            continue;
        };
        if reason.chars().count() < REASON_LENGTH {
            reject(format!(
                "the reason has fewer than {REASON_LENGTH} characters"
            ));
        } else if has.get(index).copied().unwrap_or(false) {
            reject(format!(
                "the crate {krate} has a {kind} test; the line is stale"
            ));
        } else if let (FUZZ, Some(mark)) = (index, parses(krate)) {
            reject(format!(
                "the crate {krate} is marked {} in {}; a reason does not answer its {kind} \
                 kind (rule 9)",
                mark.mark(),
                crate::deps::LAYERS_FILE
            ));
        } else if index == SIMULATION && pure(krate) {
            reject(format!(
                "the crate {krate} is marked pure in {}, which answers its {kind} kind \
                 ({PURE_REASON}); the line is stale",
                crate::deps::LAYERS_FILE
            ));
        } else {
            excused.insert((krate, index));
        }
    }
    for (dir, has) in &present {
        for (index, kind) in KINDS.iter().enumerate() {
            let answered = index == SIMULATION && pure(dir);
            if has.get(index).copied().unwrap_or(false) || answered {
                continue;
            }
            if let (FUZZ, Some(mark)) = (index, parses(dir)) {
                findings.push(finding(
                    "TK001",
                    *dir,
                    format!(
                        "marked {} in {} and has no fuzz target (rule 9: a fuzz target \
                         from the first commit)",
                        mark.mark(),
                        crate::deps::LAYERS_FILE
                    ),
                ));
            } else if !excused.contains(&(*dir, index)) {
                findings.push(finding(
                    "TK001",
                    *dir,
                    format!("no {kind} test and no line with a reason in {KINDS_FILE}"),
                ));
            }
        }
    }
    Ok(findings)
}

/// `EX001`: the SHA-256 of every file under `tests/expected/` is that of
/// the newest line for its path in `tests/expected/CHANGES.tsv`.
fn expectation_findings(facts: &Facts) -> Result<Vec<Finding>, XtaskError> {
    let files: Vec<(&str, &[u8])> = facts
        .below(EXPECTED_DIR)
        .filter(|(path, _)| *path != CHANGES_FILE)
        .collect();
    if !facts.files.contains_key(CHANGES_FILE) {
        return Ok(files
            .iter()
            .map(|(path, _)| finding("EX001", *path, format!("{CHANGES_FILE} is missing")))
            .collect());
    }
    let mut findings = Vec::new();
    let mut newest: BTreeMap<&str, (usize, &str)> = BTreeMap::new();
    for row in table(facts, CHANGES_FILE, CHANGES_HEADER)? {
        let [path, hash, reason] = row.fields.as_slice() else {
            continue;
        };
        if reason.chars().count() < REASON_LENGTH {
            findings.push(finding(
                "EX001",
                format!("{CHANGES_FILE}:{}", row.line),
                format!("the reason has fewer than {REASON_LENGTH} characters"),
            ));
        }
        newest.insert(path, (row.line, hash));
    }
    for (path, bytes) in files {
        let actual = crate::tree::text_hash(bytes)?;
        match newest.get(path) {
            None => findings.push(finding("EX001", path, format!("no line in {CHANGES_FILE}"))),
            Some((_, hash)) if *hash == actual => {}
            Some((line, hash)) => findings.push(finding(
                "EX001",
                path,
                format!(
                    "its SHA-256 is {actual}; the newest line for it in {CHANGES_FILE} (line \
                     {line}) says {hash}"
                ),
            )),
        }
    }
    Ok(findings)
}

/// `PV004`: a source file of an engine crate (a crate below `crates/`) with
/// a `// spec:` tag other than `none` has a `// source:` line that names a
/// registered document and a section, or `paper:` and a citation.
fn source_findings(facts: &Facts, crates: &BTreeSet<String>) -> Vec<Finding> {
    let registered: BTreeSet<&str> = facts
        .text(REGISTRY_FILE)
        .map(|text| {
            tsv::rows(text)
                .into_iter()
                .skip(1)
                .filter_map(|row| row.fields.first().copied())
                .collect()
        })
        .unwrap_or_default();
    let names_source = |line: &str| {
        let Some(rest) = line.trim().strip_prefix("// source:") else {
            return false;
        };
        let mut words = rest.split_whitespace();
        match words.next() {
            Some("paper:") => words.next().is_some(),
            Some(document) => registered.contains(document) && words.next().is_some(),
            None => false,
        }
    };
    let mut findings = Vec::new();
    for dir in crates.iter().filter(|dir| dir.starts_with("crates/")) {
        let prefix = format!("{dir}/");
        for (path, bytes) in facts
            .below(&prefix)
            .filter(|(path, _)| path.ends_with(".rs"))
        {
            let text = String::from_utf8_lossy(bytes);
            let tagged = text.lines().position(|line| {
                line.trim()
                    .strip_prefix("// spec:")
                    .is_some_and(|rest| rest.split_whitespace().next() != Some("none"))
            });
            if let Some(index) = tagged.filter(|_| !text.lines().any(names_source)) {
                findings.push(finding(
                    "PV004",
                    format!("{path}:{}", index + 1),
                    "the file has `// spec:` tags and no `// source:` line that names a \
                     registered document with a section, or `paper:` with a citation",
                ));
            }
        }
    }
    findings
}

/// Judges the facts: every finding of `PH001` to `PH005`, `TK001`, `EX001`
/// and `PV004`, in that order. A data file that cannot be read as its
/// table is an environment error.
pub fn check(facts: &Facts) -> Result<Vec<Finding>, XtaskError> {
    let rows = phase_rows(facts)?;
    let crates = facts.crates();
    let plan_path = |stem: &str| format!("{PHASE_DIR}/{stem}-plan.md");
    let mut findings = Vec::new();
    let mut plans: Vec<&str> = Vec::new();
    for row in &rows {
        let path = plan_path(row.plan);
        if facts.text(&path).is_none() {
            findings.push(finding(
                "PH001",
                format!("{PHASES_FILE}:{}", row.line),
                format!(
                    "the crate {} is assigned to the phase {} and {path} is missing",
                    row.krate, row.phase
                ),
            ));
        } else if !plans.contains(&row.plan) {
            plans.push(row.plan);
        }
    }
    let texts: Vec<(&str, String, &str)> = plans
        .iter()
        .filter_map(|stem| {
            let path = plan_path(stem);
            let text = facts.text(&path)?;
            Some((*stem, path, text))
        })
        .collect();
    for (_, path, plan) in &texts {
        findings.extend(plan_findings(path, plan));
    }
    for (stem, path, plan) in &texts {
        findings.extend(review_findings(facts, stem, path, plan));
    }
    for row in &rows {
        let place = format!("{PHASES_FILE}:{}", row.line);
        if row.approved != "-" && !is_date(row.approved) {
            findings.push(finding(
                "PH003",
                place,
                format!(
                    "the approval date {:?} is neither a date YYYY-MM-DD nor \"-\"",
                    row.approved
                ),
            ));
        } else if row.approved == "-" && crates.contains(row.krate) {
            findings.push(finding(
                "PH003",
                place,
                format!(
                    "the crate {} exists and the phase {} has no approval date for it",
                    row.krate, row.phase
                ),
            ));
        } else if row.approved == "-" && is_date(row.closed) {
            findings.push(finding(
                "PH003",
                place,
                format!(
                    "the phase {} is closed and has no approval date for the crate {}",
                    row.phase, row.krate
                ),
            ));
        } else if is_date(row.approved) && is_date(row.closed) && row.closed < row.approved {
            // Dates of the form YYYY-MM-DD order as text.
            findings.push(finding(
                "PH003",
                place,
                format!(
                    "the phase {} was closed on {}, before its approval for the crate {} on {}",
                    row.phase, row.closed, row.krate, row.approved
                ),
            ));
        }
    }
    for dir in &crates {
        if !rows.iter().any(|row| row.krate == dir) {
            findings.push(finding(
                "PH003",
                PHASES_FILE,
                format!("the crate {dir} exists and has no row"),
            ));
        }
    }
    let mut closed: Vec<&str> = Vec::new();
    for row in rows.iter().filter(|row| row.closed != "-") {
        if !is_date(row.closed) {
            findings.push(finding(
                "PH004",
                format!("{PHASES_FILE}:{}", row.line),
                format!(
                    "the closing date {:?} is neither a date YYYY-MM-DD nor \"-\"",
                    row.closed
                ),
            ));
        }
        if !closed.contains(&row.phase) {
            closed.push(row.phase);
            let plan = facts.text(&plan_path(row.plan));
            findings.extend(report_findings(facts, row, plan));
        }
    }
    for (_, path, plan) in &texts {
        findings.extend(corpus_findings(facts, path, plan));
    }
    findings.extend(kind_findings(facts, &crates)?);
    findings.extend(expectation_findings(facts)?);
    findings.extend(source_findings(facts, &crates));
    Ok(findings)
}

/// The names in a directory, sorted; none when it does not exist.
fn names_in(directory: &Path) -> Result<Vec<(String, std::fs::FileType)>, XtaskError> {
    let error = |e: std::io::Error| environment(format!("{}: {e}", directory.display()));
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(error(e)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(error)?;
        let kind = entry.file_type().map_err(error)?;
        names.push((entry.file_name().to_string_lossy().into_owned(), kind));
    }
    names.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(names)
}

/// Adds the files below `root/directory` to `facts`. `content` says for a
/// path whether its bytes are read; `deep` whether directories are entered.
/// Symbolic links are not followed and not listed; a directory `target` is
/// not entered.
pub(crate) fn gather(
    facts: &mut Facts,
    root: &Path,
    directory: &str,
    deep: bool,
    content: &dyn Fn(&str) -> bool,
) -> Result<(), XtaskError> {
    let mut pending = vec![directory.to_string()];
    while let Some(current) = pending.pop() {
        for (name, kind) in names_in(&root.join(&current))? {
            let path = format!("{current}/{name}");
            if kind.is_dir() {
                if deep && name != "target" {
                    pending.push(path);
                }
            } else if kind.is_file() {
                let bytes = if content(&path) {
                    let full = root.join(&path);
                    std::fs::read(&full)
                        .map_err(|e| environment(format!("{}: {e}", full.display())))?
                } else {
                    Vec::new()
                };
                facts.files.insert(path, bytes);
            }
        }
    }
    Ok(())
}

/// Gathers the facts from the tree below `root`.
pub fn facts(root: &Path) -> Result<Facts, XtaskError> {
    let mut facts = Facts::default();
    let source = |path: &str| path.ends_with(".rs");
    gather(&mut facts, root, "crates", true, &source)?;
    gather(&mut facts, root, "tools", true, &source)?;
    gather(&mut facts, root, PHASE_DIR, false, &|_| true)?;
    gather(&mut facts, root, "tests/expected", true, &|_| true)?;
    gather(&mut facts, root, GATE_DIR, false, &|path| {
        path.ends_with(".json")
    })?;
    for path in [
        KINDS_FILE,
        MANIFEST_FILE,
        REGISTRY_FILE,
        crate::deps::LAYERS_FILE,
    ] {
        match std::fs::read(root.join(path)) {
            Ok(bytes) => {
                facts.files.insert(path.to_string(), bytes);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(environment(format!("{path}: {e}"))),
        }
    }
    Ok(facts)
}

/// The findings of `cargo xtask process` on the tree below `root`.
pub fn findings(root: &Path) -> Result<Vec<Finding>, XtaskError> {
    check(&facts(root)?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    // spec: plan:3.7:8
    // Design plan, 3.7: "Absolute times are re-measured on the reference
    // machine at the end of each phase". At a phase's end the tree has the
    // crates of that phase and of the phases on earlier lines of
    // `phases.tsv`, in the table's order; a later phase's are not there.
    #[test]
    fn the_crates_at_the_end_of_a_phase_are_its_own_and_the_earlier_ones() {
        let table = "phase\tplan\tcrate\tapproved\tclosed\n\
            P0\tP0\ttools/z\t2026-01-01\t-\n\
            P1\tP1\ttools/a\t2026-01-02\t-\n\
            P1\tP1\ttools/b\t2026-01-02\t-\n\
            P2\tP2\tcrates/c\t2026-01-03\t-\n";
        assert_eq!(crates_at_end_of(table, "P0").unwrap(), ["tools/z"]);
        assert_eq!(
            crates_at_end_of(table, "P1").unwrap(),
            ["tools/z", "tools/a", "tools/b"]
        );
        assert_eq!(
            crates_at_end_of(table, "P2").unwrap(),
            ["tools/z", "tools/a", "tools/b", "crates/c"]
        );
        let unknown = crates_at_end_of(table, "P9").unwrap_err();
        assert!(
            unknown.to_string().contains("no line names the phase P9"),
            "{unknown}"
        );
        assert!(crates_at_end_of("phase\tplan\n", "P0").is_err());
    }

    const PHASES: &str = "phase\tplan\tcrate\tapproved\tclosed\nP1\tP1\ttools/a\t2026-01-02\t-\n";
    const PLAN: &str = "\
# Phase P1

## 1. Scope
## 2. Public API
## 3. Specification sections
## 4. Test list
## 5. Resource budget
## 6. Data structures and algorithms
## 7. Risks
## 8. Exit criteria

| # | Command | Result |
|---|---|---|
| 1 | `cargo test` | exit 0 |
| 2a | `cargo xtask check` | exit 0 |

## 9. Review resolution

- **S1**: accepted.
- **M1**, **m1**: accepted.
";
    const REVIEW: &str = "\
# Review of P1

## Severe

### S1. The plan is wrong

**Fix.** Change it.

## Major

### M1. Another

## Minor

- **m1.** Small.
";
    const CHECK: &str = "\
# Check of P1, revision 2

Every fix was read.

full review: not requested
";
    const LIB: &str = "\
#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        testkit::prop::check(\"n\", 1, |s| s.size(1), |_| Ok(()));
    }
}
";
    const TREE_HASH: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    // `shasum -a 256` of the text of `gate("pass")` and of `gate("fail")`.
    const PASS_HASH: &str = "2bf3704f7407d17afacf646d5d7fdc0d70db0362f513015048ef7b3ff480eb78";
    const FAIL_HASH: &str = "7c90a946e8e7a3b55c6735a82423fd2a7f0ce9813910a424268526c9004854bb";
    // FIPS 180-4 example: the SHA-256 of "abc"; and `shasum -a 256` of "abd".
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const ABD: &str = "a52d159f262b2c6ddb724a61840befc36eb30c88877a4030b65cbe86298449c9";
    const NIGHTLY: &str = "target/gate/aarch64-apple-darwin-nightly.json";

    fn gate(result: &str) -> String {
        format!("{{\"head\": \"h\", \"tree_hash\": \"{TREE_HASH}\", \"result\": \"{result}\"}}\n")
    }

    fn report() -> String {
        format!(
            "# Report of P1\n\n\
             criterion 1: met: `cargo test` exited 0\n\
             criterion 2a: met: the gate exited 0\n\
             gate report: aarch64-apple-darwin-nightly.json {PASS_HASH}\n\
             tree hash: {TREE_HASH}\n\
             dependencies revisited: none added, none removed\n"
        )
    }

    #[derive(Clone)]
    struct Tree(Facts);

    impl Tree {
        /// A tree with one phase, one crate and nothing to object to.
        fn good() -> Tree {
            let mut tree = Tree(Facts::default());
            for (path, text) in [
                ("docs/phases/phases.tsv", PHASES),
                ("docs/phases/P1-plan.md", PLAN),
                ("docs/phases/P1-review.md", REVIEW),
                ("docs/phases/P1-check-2.md", CHECK),
                ("tools/xtask/test-kinds.tsv", "crate\tkind\treason\n"),
                (
                    "spec-coverage/documents.tsv",
                    "name\tkind\nISO32000-1\tpaged\n",
                ),
            ] {
                tree = tree.set(path, text);
            }
            tree.with_crate("tools/a")
        }

        /// A crate with a test of each of the eight kinds.
        fn with_crate(self, dir: &str) -> Tree {
            let mut tree = self;
            for (path, text) in [
                ("Cargo.toml", "[package]\n"),
                ("src/lib.rs", LIB),
                ("tests/it.rs", "#[test]\nfn t() {}\n"),
                ("tests/expected/out.txt", "x\n"),
                ("tests/oracle.rs", "#[test]\nfn o() {}\n"),
                ("fuzz/f.rs", "fn main() {}\n"),
                ("sim/w.rs", "fn main() {}\n"),
                ("benches/b.rs", "fn main() {}\n"),
            ] {
                tree = tree.set(&format!("{dir}/{path}"), text);
            }
            tree
        }

        /// The good tree with the phase closed and its report written.
        fn closed() -> Tree {
            Tree::good()
                .replace("docs/phases/phases.tsv", "\t-\n", "\t2026-02-03\n")
                .set("docs/phases/P1-report.md", &report())
                .set(NIGHTLY, &gate("pass"))
        }

        fn set(mut self, path: &str, text: &str) -> Tree {
            self.0
                .files
                .insert(path.to_string(), text.as_bytes().to_vec());
            self
        }

        fn without(mut self, path: &str) -> Tree {
            assert!(self.0.files.remove(path).is_some(), "{path} is not there");
            self
        }

        fn replace(self, path: &str, from: &str, to: &str) -> Tree {
            let text = String::from_utf8(self.0.files[path].clone()).unwrap();
            assert!(text.contains(from), "{path} does not contain {from:?}");
            self.set(path, &text.replace(from, to))
        }

        fn lines(&self) -> Vec<String> {
            check(&self.0)
                .unwrap()
                .iter()
                .map(ToString::to_string)
                .collect()
        }
    }

    // spec: rules:never-broken:14 rules:phase-gate:21 plan:4:16 plan:4:17 plan:4:18
    // CLAUDE.md, "Rules that are never broken", rule 2: "No phase starts
    // without a reviewed plan."; "Phase gate", step 1: "It writes
    // `docs/phases/<phase>-plan.md` containing:"; docs/plan.md, section 4,
    // "the phase plan was written by one subagent, reviewed critically by
    // another, and approved". The accepting fixture of every code: a phase
    // with plan, review, check, approval date and a crate with all eight
    // kinds of test has no finding, open or closed.
    #[test]
    fn a_phase_with_plan_review_approval_and_tests_passes() {
        assert_eq!(Tree::good().lines(), [] as [&str; 0]);
        assert_eq!(Tree::closed().lines(), [] as [&str; 0]);
    }

    // spec: rules:phase-gate:2 rules:phase-gate:21 plan:4:16
    // CLAUDE.md, "Phase gate", step 1: "**Plan.** Start a `Plan` subagent."
    // and "It writes `docs/phases/<phase>-plan.md` containing:". PH001: a
    // crate assigned to a phase whose plan file is missing, whether or not
    // the crate exists yet.
    #[test]
    fn ph001_a_crate_assigned_to_a_phase_without_a_plan_file() {
        let expected = "PH001 docs/phases/phases.tsv:2: the crate tools/a is assigned to the \
                        phase P1 and docs/phases/P1-plan.md is missing";
        let tree = Tree::good().without("docs/phases/P1-plan.md");
        assert!(
            tree.lines().contains(&expected.to_string()),
            "{:?}",
            tree.lines()
        );
        let planned = Tree::good()
            .without("docs/phases/P1-review.md")
            .without("docs/phases/P1-check-2.md")
            .set(
                "docs/phases/phases.tsv",
                &format!("{PHASES}P2\tP2\ttools/b\t-\t-\n"),
            );
        assert_eq!(
            planned
                .clone()
                .set("docs/phases/P1-review.md", REVIEW)
                .set("docs/phases/P1-check-2.md", CHECK)
                .lines(),
            [
                "PH001 docs/phases/phases.tsv:3: the crate tools/b is assigned to the phase P2 \
              and docs/phases/P2-plan.md is missing"
            ]
        );
    }

    // spec: rules:phase-gate:3 rules:phase-gate:4 rules:phase-gate:5 rules:phase-gate:6 rules:phase-gate:7 rules:phase-gate:8 rules:phase-gate:9
    // CLAUDE.md, "Phase gate", step 1, the list of what the plan contains:
    // "scope, and what is explicitly out of scope", "the public API of each
    // crate touched", "the specification sections implemented, by document
    // and section, and", "the test list, written before any design detail:
    // unit, integration,", "the resource budget for the phase (see below)
    // and how it is measured", "data structures and algorithms, with the
    // alternatives considered", "risks, and the exit criteria that make the
    // phase done". PH001: each part has a heading.
    #[test]
    fn ph001_a_plan_without_one_of_the_eight_headings() {
        for (heading, name) in [
            ("## 1. Scope\n", "scope"),
            ("## 2. Public API\n", "public API"),
            ("## 3. Specification sections\n", "specification sections"),
            ("## 4. Test list\n", "test list"),
            ("## 5. Resource budget\n", "resource budget"),
            (
                "## 6. Data structures and algorithms\n",
                "data structures and algorithms",
            ),
            ("## 7. Risks\n", "risks"),
        ] {
            let tree = Tree::good().replace("docs/phases/P1-plan.md", heading, "");
            assert_eq!(
                tree.lines(),
                [format!(
                    "PH001 docs/phases/P1-plan.md: no heading for: {name}"
                )]
            );
        }
        // Without the heading for the exit criteria the plan has none.
        let tree = Tree::good().replace("docs/phases/P1-plan.md", "## 8. Exit criteria\n", "");
        assert_eq!(
            tree.lines(),
            ["PH001 docs/phases/P1-plan.md: no heading for: exit criteria"]
        );
        // A line of text that names the part is not a heading, and neither
        // is a heading inside a code block.
        let tree = Tree::good().replace(
            "docs/phases/P1-plan.md",
            "## 7. Risks\n",
            "The risks are small.\n```\n## Risks\n```\n",
        );
        assert_eq!(
            tree.lines(),
            ["PH001 docs/phases/P1-plan.md: no heading for: risks"]
        );
        // The headings of the real plan are found: "Specifications and
        // requirement rows", "Resources", "Public API and command lines".
        let tree = Tree::good()
            .replace(
                "docs/phases/P1-plan.md",
                "## 3. Specification sections",
                "## 3. Specifications and requirement rows",
            )
            .replace(
                "docs/phases/P1-plan.md",
                "## 5. Resource budget",
                "## 5. Resources",
            )
            .replace(
                "docs/phases/P1-plan.md",
                "## 2. Public API",
                "## 2. Public API and command lines",
            );
        assert_eq!(tree.lines(), [] as [&str; 0]);
    }

    // spec: rules:phase-gate:6
    // CLAUDE.md, "Phase gate", step 1: "the test list, written before any
    // design detail: unit, integration,". PH001: the test-list heading
    // comes before the data-structures heading.
    #[test]
    fn ph001_the_test_list_after_the_data_structures() {
        let tree = Tree::good()
            .replace("docs/phases/P1-plan.md", "## 4. Test list\n", "")
            .replace(
                "docs/phases/P1-plan.md",
                "## 7. Risks\n",
                "## 4. Test list\n## 7. Risks\n",
            );
        assert_eq!(
            tree.lines(),
            [
                "PH001 docs/phases/P1-plan.md:8: the test-list heading comes after the \
              data-structures heading (line 7)"
            ]
        );
    }

    // spec: rules:phase-gate:10 rules:phase-gate:11 plan:4:17
    // CLAUDE.md, "Phase gate", step 2: "**Critical review.** Start a second,
    // fresh subagent that did not write the" plan; "It writes
    // `docs/phases/<phase>-review.md` with findings ranked by severity."
    // PH002: no review file.
    #[test]
    fn ph002_a_phase_without_a_review_file() {
        let tree = Tree::good().without("docs/phases/P1-review.md");
        assert_eq!(
            tree.lines(),
            ["PH002 docs/phases/P1-plan.md: the phase has no review file docs/phases/P1-review.md"]
        );
    }

    // spec: rules:phase-gate:11
    // CLAUDE.md, "Phase gate", step 2: "It writes
    // `docs/phases/<phase>-review.md` with findings ranked by severity."
    // PH002: a finding line without an ID and a severity word. The severity
    // word is the heading the finding stands under.
    #[test]
    fn ph002_a_finding_line_without_an_id_or_without_a_severity_word() {
        let review = "docs/phases/P1-review.md";
        let tree = Tree::good().replace(review, "### S1. The plan", "### The plan");
        assert_eq!(
            tree.lines(),
            ["PH002 docs/phases/P1-review.md:5: a finding line without an ID"]
        );
        let tree = Tree::good().replace(review, "- **m1.** Small.", "- **Small.** Really.");
        assert_eq!(
            tree.lines(),
            ["PH002 docs/phases/P1-review.md:15: a finding line without an ID"]
        );
        let tree = Tree::good().replace(review, "## Major\n", "## Others\n");
        assert_eq!(
            tree.lines(),
            [
                "PH002 docs/phases/P1-review.md:11: the finding M1 stands under no severity heading \
              (Severe, Major, Minor)"
            ]
        );
        // The three forms findings have in the reviews of E0, and severity
        // headings at a lower level with a remark after the word.
        let forms = "# Review\n\n## 2. Findings\n\n### Severe (blocks approval)\n\n\
                     **S1. Wrong.** Text.\n\n**Where:** there.\n\n### Major\n\n\
                     **M1. Wrong too.**\n\n### Minor\n\n- **m1.** Small.\n\n## 3. Summary\n";
        let tree = Tree::good().set(review, forms);
        assert_eq!(tree.lines(), [] as [&str; 0]);
    }

    // spec: rules:phase-gate:12 plan:4:17
    // CLAUDE.md, "Phase gate", step 3: "**Resolve.** Change the plan for
    // every finding, or write next to the finding" why it does not apply.
    // PH002: a finding ID of any review file that the plan's resolution
    // block does not name.
    #[test]
    fn ph002_a_finding_the_resolution_block_does_not_name() {
        let plan = "docs/phases/P1-plan.md";
        let tree = Tree::good().replace(
            plan,
            "- **M1**, **m1**: accepted.\n",
            "- **m1**: accepted.\n",
        );
        assert_eq!(
            tree.lines(),
            [
                "PH002 docs/phases/P1-review.md:11: the resolution block of docs/phases/P1-plan.md \
              does not name the finding M1"
            ]
        );
        // A longer ID that contains the ID does not name it, and neither
        // does a mention outside the resolution block.
        let tree = Tree::good()
            .replace(
                plan,
                "- **S1**: accepted.\n",
                "- **S10**, **R2-S1**, **xS1**: accepted.\n",
            )
            .replace(plan, "## 7. Risks\n", "## 7. Risks\nS1 is a risk.\n");
        assert_eq!(
            tree.lines(),
            [
                "PH002 docs/phases/P1-review.md:5: the resolution block of docs/phases/P1-plan.md \
              does not name the finding S1"
            ]
        );
        // Without the block no finding is named.
        let tree = Tree::good().replace(plan, "## 9. Review resolution\n", "");
        assert_eq!(tree.lines().len(), 3, "{:?}", tree.lines());
        // The findings of a second review and of a check count as well.
        let second = "# Second review\n\n## Major\n\n### R2-M1. More\n";
        let tree = Tree::good().set("docs/phases/P1-review-3.md", second);
        assert_eq!(
            tree.lines(),
            [
                "PH002 docs/phases/P1-review-3.md:5: the resolution block of docs/phases/P1-plan.md \
              does not name the finding R2-M1"
            ]
        );
    }

    // spec: rules:phase-gate:13
    // CLAUDE.md, "Phase gate", step 3: "If any finding was severe, a fresh
    // subagent that" wrote neither the plan nor the review then checks the
    // changed text. PH002: a review with a finding marked severe and no
    // later file of the same phase that is the check or a full review.
    #[test]
    fn ph002_a_severe_finding_without_a_later_check_or_review() {
        let tree = Tree::good().without("docs/phases/P1-check-2.md");
        assert_eq!(
            tree.lines(),
            [
                "PH002 docs/phases/P1-review.md:5: the finding S1 is severe and the phase has no \
              later check file or review file"
            ]
        );
        // A full review is as good as the check.
        let second = "# Second review\n\n## Minor\n\n- **m1.** Still small.\n";
        let tree = Tree::good()
            .without("docs/phases/P1-check-2.md")
            .set("docs/phases/P1-review-2.md", second);
        assert_eq!(tree.lines(), [] as [&str; 0]);
        // An earlier file is not a later one: the severe finding of the
        // second review has nothing after it.
        let severe = "# Second review\n\n## Severe\n\n### R2-S1. Bad\n";
        let tree = Tree::good()
            .set("docs/phases/P1-review-3.md", severe)
            .replace(
                "docs/phases/P1-plan.md",
                "- **S1**:",
                "- **S1**, **R2-S1**:",
            );
        assert_eq!(
            tree.lines(),
            [
                "PH002 docs/phases/P1-review-3.md:5: the finding R2-S1 is severe and the phase has \
              no later check file or review file"
            ]
        );
        // A review without a severe finding needs nothing after it.
        let tree = Tree::good().without("docs/phases/P1-check-2.md").replace(
            "docs/phases/P1-review.md",
            "## Severe\n",
            "## Major\n",
        );
        assert_eq!(tree.lines(), [] as [&str; 0]);
    }

    // spec: rules:phase-gate:20
    // CLAUDE.md, "Phase gate", step 3: "fix of every finding; the full
    // review is repeated only when that check" finds something severe or
    // asks for it. PH002: a check file that records a severe finding or
    // asks for the full review, and no later review file.
    #[test]
    fn ph002_a_check_that_asks_for_the_full_review_without_one() {
        let check = "docs/phases/P1-check-2.md";
        let tree = Tree::good().replace(check, "not requested", "requested");
        assert_eq!(
            tree.lines(),
            [
                "PH002 docs/phases/P1-check-2.md:5: the check asks for the full review and the \
              phase has no later review file"
            ]
        );
        let severe = format!("{CHECK}\n## Severe\n\n### C2-S1. The fix of S1 is wrong\n");
        let named = Tree::good().replace(
            "docs/phases/P1-plan.md",
            "- **S1**:",
            "- **S1**, **C2-S1**:",
        );
        let tree = named.clone().set(check, &severe);
        assert_eq!(
            tree.lines(),
            [
                "PH002 docs/phases/P1-check-2.md:9: the check records the severe finding C2-S1 and \
              the phase has no later review file"
            ]
        );
        // A later check is not a review; a later review is.
        let tree = named
            .clone()
            .set(check, &severe)
            .set("docs/phases/P1-check-3.md", CHECK);
        assert_eq!(tree.lines().len(), 1, "{:?}", tree.lines());
        let third = "# Third review\n\n## Minor\n\n- **m1.** Still small.\n";
        let tree = named
            .set(check, &severe)
            .set("docs/phases/P1-review-3.md", third);
        assert_eq!(tree.lines(), [] as [&str; 0]);
        // A check says which of the two it is.
        let tree = Tree::good().replace(check, "full review: not requested\n", "");
        assert_eq!(
            tree.lines(),
            [
                "PH002 docs/phases/P1-check-2.md: a check file holds the line \"full review: \
              requested\" or \"full review: not requested\"; this one has neither"
            ]
        );
    }

    // spec: rules:phase-gate:1 rules:phase-gate:14 plan:4:18
    // CLAUDE.md, "Phase gate": "Before the first code of any phase (E0–E12,
    // A1–A6), in this order:" and step 4: "**Approval.** Show the user the
    // plan and the review outcome. Start coding" only after the user
    // agrees. PH003: a crate of the phase exists and `phases.tsv` has no
    // approval date for it.
    #[test]
    fn ph003_a_crate_without_an_approval_date() {
        let phases = "docs/phases/phases.tsv";
        let tree = Tree::good().replace(phases, "2026-01-02", "-");
        assert_eq!(
            tree.lines(),
            [
                "PH003 docs/phases/phases.tsv:2: the crate tools/a exists and the phase P1 has no \
              approval date for it"
            ]
        );
        // A crate nobody assigned to a phase has no approval date either.
        let tree = Tree::good().with_crate("crates/b");
        assert_eq!(
            tree.lines(),
            ["PH003 docs/phases/phases.tsv: the crate crates/b exists and has no row"]
        );
        // The order is that of the dates: a phase is not closed before it
        // was approved; the same day is in order.
        let tree = Tree::closed().replace(phases, "2026-02-03", "2026-01-01");
        assert_eq!(
            tree.lines(),
            [
                "PH003 docs/phases/phases.tsv:2: the phase P1 was closed on 2026-01-01, before \
              its approval for the crate tools/a on 2026-01-02"
            ]
        );
        let tree = Tree::closed().replace(phases, "2026-02-03", "2026-01-02");
        assert_eq!(tree.lines(), [] as [&str; 0]);
        let tree = Tree::closed()
            .without("tools/a/Cargo.toml")
            .replace(phases, "2026-01-02", "-");
        assert_eq!(
            tree.lines(),
            [
                "PH003 docs/phases/phases.tsv:2: the phase P1 is closed and has no approval date \
              for the crate tools/a"
            ]
        );
        // A crate that is planned and not yet there needs no date.
        let tree = Tree::good().set(phases, &format!("{PHASES}P1\tP1\ttools/b\t-\t-\n"));
        assert_eq!(tree.lines(), [] as [&str; 0]);
        // What stands in the column is a date or the hyphen.
        for wrong in [
            "soon",
            "2026-13-01",
            "2026-00-01",
            "2026-01-32",
            "2026-01-00",
            "2026-1-2",
            "20260102",
            "",
        ] {
            let tree = Tree::good().replace(phases, "2026-01-02", wrong);
            assert_eq!(
                tree.lines(),
                [format!(
                    "PH003 docs/phases/phases.tsv:2: the approval date {wrong:?} is neither a \
                     date YYYY-MM-DD nor \"-\""
                )]
            );
        }
    }

    // spec: rules:phase-gate:16 plan:4:19
    // CLAUDE.md, "Phase gate": "At the end, check every exit criterion and
    // report each one as met or" not met, with evidence; docs/plan.md,
    // section 4: "and approved; every exit criterion in it is reported as
    // met, with evidence". PH004: a phase marked closed without a report
    // holding one line per exit-criterion ID.
    #[test]
    fn ph004_a_closed_phase_without_a_line_per_criterion() {
        let report = "docs/phases/P1-report.md";
        assert_eq!(
            Tree::closed().without(report).lines(),
            [
                "PH004 docs/phases/phases.tsv:2: the phase P1 is closed and \
              docs/phases/P1-report.md is missing"
            ]
        );
        let tree = Tree::closed().replace(report, "criterion 2a: met: the gate exited 0\n", "");
        assert_eq!(
            tree.lines(),
            ["PH004 docs/phases/P1-report.md: no line for the exit criterion 2a"]
        );
        for wrong in [
            "criterion 1: met:",
            "criterion 1: met: ",
            "criterion 1: done: yes",
            "criterion 1: met",
        ] {
            let tree =
                Tree::closed().replace(report, "criterion 1: met: `cargo test` exited 0", wrong);
            assert_eq!(
                tree.lines(),
                [
                    "PH004 docs/phases/P1-report.md:3: a criterion line reads \"criterion <id>: \
                     met: <evidence>\" or \"criterion <id>: not met: <evidence>\"",
                    "PH004 docs/phases/P1-report.md: no line for the exit criterion 1"
                ],
                "{wrong:?}"
            );
        }
        let tree = Tree::closed().replace(
            report,
            "criterion 2a: met",
            "criterion 1: met: again\ncriterion 9: met: x\ncriterion 2a: met",
        );
        assert_eq!(
            tree.lines(),
            [
                "PH004 docs/phases/P1-report.md:4: a second line for the exit criterion 1",
                "PH004 docs/phases/P1-report.md:5: the plan has no exit criterion 9"
            ]
        );
        // docs/plan.md, section 4: a phase is done when "every exit
        // criterion in it is reported as met". The report may say "not
        // met"; the phase is then not closed.
        let tree = Tree::closed().replace(
            report,
            "criterion 2a: met: the gate exited 0",
            "criterion 2a: not met: the gate printed TC001",
        );
        assert_eq!(
            tree.lines(),
            [
                "PH004 docs/phases/P1-report.md:4: the phase P1 is closed and its exit criterion \
              2a is reported as not met"
            ]
        );
        // The criteria of a phase are those of the section that names it.
        let plan = "docs/phases/P1-plan.md";
        let tree = Tree::closed().replace(
            plan,
            "| 2a | `cargo xtask check` | exit 0 |\n",
            "\n### 8.1 P1\n\n| # | Result |\n|---|---|\n| 7 | exit 0 |\n\n### 8.2 P1b\n\n| # | Result |\n|---|---|\n| 8 | exit 0 |\n",
        );
        assert_eq!(
            tree.lines(),
            [
                "PH004 docs/phases/P1-report.md:3: the plan has no exit criterion 1",
                "PH004 docs/phases/P1-report.md:4: the plan has no exit criterion 2a",
                "PH004 docs/phases/P1-report.md: no line for the exit criterion 7"
            ]
        );
        // A later section that names the phase is not its exit criteria.
        let tree = Tree::closed().set(
            plan,
            &format!("{PLAN}\n## 10. Notes on P1\n\n| # | Note |\n|---|---|\n| 7 | x |\n"),
        );
        assert_eq!(tree.lines(), [] as [&str; 0]);
        // An open phase needs no report.
        assert_eq!(Tree::good().lines(), [] as [&str; 0]);
    }

    // spec: rules:tdd:31 rules:agent:12 plan:intro:2
    // CLAUDE.md, "Test-driven development": "never report "done" on a red
    // build."; "Working as an agent on this project": "**Reports.** State
    // what was run and what it printed. Distinguish measured"; docs/plan.md,
    // line 9: "`cargo xtask check`; 'nightly' means its nightly tier, which
    // is started by" hand. PH004: the report holds the hashes of the passing
    // gate reports, one of them of the nightly tier, and the tree hash; a
    // cited report that is present must have that hash, that tree hash and
    // the result `pass`.
    #[test]
    fn ph004_the_gate_reports_and_the_tree_hash() {
        let report = "docs/phases/P1-report.md";
        let gate_line = format!("gate report: aarch64-apple-darwin-nightly.json {PASS_HASH}\n");
        let tree = Tree::closed().replace(report, &gate_line, "");
        assert_eq!(
            tree.lines(),
            [
                "PH004 docs/phases/P1-report.md: no line \"gate report: <triple>-nightly.json \
              <sha256>\""
            ]
        );
        let tree = Tree::closed().replace(report, "-nightly.json", "-commit.json");
        assert_eq!(
            tree.lines(),
            [
                "PH004 docs/phases/P1-report.md: no line \"gate report: <triple>-nightly.json \
              <sha256>\""
            ]
        );
        let tree = Tree::closed().replace(report, &gate_line, "gate report: x.json 12ab\n");
        assert_eq!(
            tree.lines().first().map(String::as_str),
            Some(
                "PH004 docs/phases/P1-report.md:5: a gate-report line reads \"gate report: \
                  <file>.json <sha256>\""
            )
        );
        let tree = Tree::closed().replace(report, &format!("tree hash: {TREE_HASH}\n"), "");
        assert_eq!(
            tree.lines(),
            ["PH004 docs/phases/P1-report.md: no line \"tree hash: <sha256>\""]
        );
        // A clone without `target/` passes: the format is all that is seen.
        assert_eq!(Tree::closed().without(NIGHTLY).lines(), [] as [&str; 0]);
        // The cited report is there and is another file.
        let tree = Tree::closed().set(NIGHTLY, &gate("fail"));
        assert_eq!(
            tree.lines(),
            [
                format!(
                    "PH004 docs/phases/P1-report.md:5: the SHA-256 of {NIGHTLY} is {FAIL_HASH}, \
                     the phase report says {PASS_HASH}"
                ),
                format!("PH004 docs/phases/P1-report.md:5: the result of {NIGHTLY} is not pass")
            ]
        );
        let other = "2".repeat(64);
        let tree = Tree::closed().replace(
            report,
            &format!("tree hash: {TREE_HASH}"),
            &format!("tree hash: {other}"),
        );
        assert_eq!(
            tree.lines(),
            [format!(
                "PH004 docs/phases/P1-report.md:5: the tree hash of {NIGHTLY} is {TREE_HASH}, \
                 the phase report says {other}"
            )]
        );
        let tree = Tree::closed().set(NIGHTLY, "{}");
        assert_eq!(tree.lines().len(), 2, "{:?}", tree.lines());
        assert!(tree.lines()[1].starts_with(&format!(
            "PH004 docs/phases/P1-report.md:5: {NIGHTLY} is no gate report: "
        )));
    }

    // spec: rules:dependencies:19
    // CLAUDE.md, "Dependencies": "Revisit the list at the end of each phase;
    // remove what is no longer needed". PH004: the phase report has a line
    // `dependencies revisited:`; its presence is all a tool can check.
    #[test]
    fn ph004_the_line_dependencies_revisited() {
        let tree = Tree::closed().replace(
            "docs/phases/P1-report.md",
            "dependencies revisited: none added, none removed\n",
            "The dependencies were revisited.\n",
        );
        assert_eq!(
            tree.lines(),
            ["PH004 docs/phases/P1-report.md: no line \"dependencies revisited:\""]
        );
    }

    // spec: plan:4:28 plan:6:49
    // docs/plan.md, section 6: "The size and composition of each set is
    // fixed in the plan of the phase that first uses it": a set an exit
    // criterion names must be a manifest listing, which fixes its files.
    // docs/plan.md, section 4: "Named file sets (`render`, `damaged`,
    // `text`, …) are the sets of the corpus" manifest. PH005: a phase plan
    // that names a corpus set for an exit criterion without a manifest
    // listing that fixes the set's files.
    #[test]
    fn ph005_a_corpus_set_without_a_manifest_listing() {
        let plan = "docs/phases/P1-plan.md";
        let manifest = "tools/corpus/manifest.tsv";
        let header = "path\tsha256\tbytes\turl\tlicence\tsets\tfast\tpages\tnote\n";
        let named =
            Tree::good().replace(plan, "| `cargo test` |", "| `corpus verify --set smoke` |");
        assert_eq!(
            named.lines(),
            [
                "PH005 docs/phases/P1-plan.md:14: the exit criteria name the corpus set \"smoke\" \
              and tools/corpus/manifest.tsv is missing"
            ]
        );
        let row = |sets: &str| format!("{header}a.pdf\t{ABC}\t3\t-\tMIT\t{sets}\tyes\t1\t-\n");
        for sets in ["render", "smoker,render", "-"] {
            assert_eq!(
                named.clone().set(manifest, &row(sets)).lines(),
                [
                    "PH005 docs/phases/P1-plan.md:14: the exit criteria name the corpus set \
                  \"smoke\" and tools/corpus/manifest.tsv lists no file of it"
                ]
            );
        }
        for sets in ["smoke", "render,smoke"] {
            assert_eq!(
                named.clone().set(manifest, &row(sets)).lines(),
                [] as [&str; 0]
            );
        }
        // A set named elsewhere in the plan is not named for a criterion.
        let tree = Tree::good().replace(
            plan,
            "## 7. Risks\n",
            "## 7. Risks\n`--set smoke` is slow.\n",
        );
        assert_eq!(tree.lines(), [] as [&str; 0]);
    }

    // spec: rules:tdd:13 rules:tdd:15 rules:tdd:16 rules:tdd:45 rules:tdd:46 rules:tdd:50 rules:tdd:53 plan:4:20 plan:4:21 plan:4:22 plan:4:23 plan:4:24 plan:4:25 plan:4:26 plan:4:27 plan:6:13 plan:6:14 plan:6:15 plan:6:16 plan:6:17 plan:6:18 plan:6:19 plan:6:20
    // CLAUDE.md, "Test-driven development": "A change is not done until
    // every kind of test below that applies to it exists" and the table of
    // kinds ("| Unit | One function or type behaves as", "`#[cfg(test)]`
    // next to the code"; "| Integration | Crates work together through
    // their public", "`crates/<name>/tests/`, and `example/tests/` for
    // end-to-end"; "`testkit::prop` (our own harness) in the crate";
    // "`benches/` per crate; see "Resource accounting""); docs/plan.md,
    // section 4: "every test kind that applies exists and passes: unit,
    // integration," "expectation, oracle, property, fuzz, simulation,
    // benchmark", and section 6: "**Test kinds**: unit, integration,
    // expectation, oracle, property, fuzz," "simulation (section 3.14) and
    // benchmark." TK001: a crate for which a kind has neither a test, found
    // by its place, nor a line with a reason.
    #[test]
    fn tk001_a_crate_without_a_test_of_a_kind_and_without_a_reason() {
        let kinds = "tools/xtask/test-kinds.tsv";
        let missing = |kind: &str| {
            format!(
                "TK001 tools/a: no {kind} test and no line with a reason in \
                 tools/xtask/test-kinds.tsv"
            )
        };
        let cases: [(&str, Tree); 8] = [
            (
                "unit",
                Tree::good().replace("tools/a/src/lib.rs", "#[test]", "#[cfg(any())]"),
            ),
            (
                "integration",
                Tree::good()
                    .without("tools/a/tests/it.rs")
                    .without("tools/a/tests/oracle.rs")
                    .set("tools/a/tests/oracle/main.txt", "#[test]\nfn t() {}\n"),
            ),
            (
                "expectation",
                Tree::good().without("tools/a/tests/expected/out.txt"),
            ),
            ("oracle", Tree::good().without("tools/a/tests/oracle.rs")),
            (
                "property",
                Tree::good().replace("tools/a/src/lib.rs", "prop::check", "prop::cases"),
            ),
            ("fuzz", Tree::good().without("tools/a/fuzz/f.rs")),
            ("simulation", Tree::good().without("tools/a/sim/w.rs")),
            ("benchmark", Tree::good().without("tools/a/benches/b.rs")),
        ];
        for (kind, tree) in cases {
            assert_eq!(tree.lines(), [missing(kind)], "{kind}");
            let reason =
                format!("crate\tkind\treason\ntools/a\t{kind}\tnothing here can be tested so\n");
            assert_eq!(
                tree.clone().set(kinds, &reason).lines(),
                [] as [&str; 0],
                "{kind}"
            );
            // 20 characters are a reason, 19 are not.
            let least = format!("crate\tkind\treason\ntools/a\t{kind}\tnothing to test now.\n");
            assert_eq!(
                tree.clone().set(kinds, &least).lines(),
                [] as [&str; 0],
                "{kind}"
            );
            let short = format!("crate\tkind\treason\ntools/a\t{kind}\tnothing to test now\n");
            assert_eq!(
                tree.set(kinds, &short).lines(),
                [
                    "TK001 tools/xtask/test-kinds.tsv:2: the reason has fewer than 20 characters"
                        .to_string(),
                    missing(kind)
                ],
                "{kind}"
            );
        }
        // The place decides, not the words: `#[test]` in a string or a
        // comment is no test, and `prop::check` in a comment is no call.
        let tree = Tree::good().set(
            "tools/a/src/lib.rs",
            "// #[test] and prop::check(\nconst T: &str = \"#[test] fn t() {} prop::check(\";\n",
        );
        assert_eq!(tree.lines(), [missing("unit"), missing("property")]);
        // A property test may stand among the integration tests, and an
        // oracle test may be a directory.
        let tree = Tree::good()
            .replace("tools/a/src/lib.rs", "testkit::prop::check", "check")
            .without("tools/a/tests/oracle.rs")
            .set(
                "tools/a/tests/oracle/json.rs",
                "#[test]\nfn o() { prop::check(1) }\n",
            );
        assert_eq!(tree.lines(), [] as [&str; 0]);
        // A property with a regression file calls `prop::check_regressions`
        // (testkit, phase plan E0 2.10), which is a property test too.
        let tree = Tree::good().replace(
            "tools/a/src/lib.rs",
            "testkit::prop::check(",
            "testkit::prop::check_regressions(",
        );
        assert_eq!(tree.lines(), [] as [&str; 0]);
    }

    // spec: rules:tdd:13
    // CLAUDE.md, "Test-driven development": "A change is not done until
    // every kind of test below that applies to it exists". TK001: a second
    // test of a kind does not take away the first, and a manifest below a
    // crate (a fuzz package) is no crate of its own.
    #[test]
    fn tk001_two_tests_of_a_kind_are_still_a_test_of_it() {
        // Two property tests next to the code alone.
        let tree = Tree::good().set("tools/a/src/m.rs", LIB);
        assert_eq!(tree.lines(), [] as [&str; 0]);
        let mut tree = Tree::good();
        for (path, text) in [
            ("src/m.rs", LIB),
            ("tests/p.rs", LIB),
            ("tests/expected/two.txt", "y\n"),
            ("tests/oracle_two.txt", "z\n"),
            ("fuzz/g.rs", "fn main() {}\n"),
            ("fuzz/Cargo.toml", "[package]\n"),
            ("sim/x.rs", "fn main() {}\n"),
            ("benches/c.rs", "fn main() {}\n"),
        ] {
            tree = tree.set(&format!("tools/a/{path}"), text);
        }
        assert_eq!(tree.lines(), [] as [&str; 0]);
    }

    // spec: rules:tdd:13
    // CLAUDE.md, "Test-driven development": "A change is not done until
    // every kind of test below that applies to it exists". TK001: the lines
    // of `test-kinds.tsv` name a crate and one of the eight kinds, and a
    // line for a kind the crate has a test of is stale.
    #[test]
    fn tk001_a_line_that_names_no_crate_no_kind_or_a_kind_that_is_there() {
        let kinds = "tools/xtask/test-kinds.tsv";
        let reason = "nothing here can be tested so";
        let text = format!(
            "crate\tkind\treason\ntools/a\tfuzzing\t{reason}\ntools/zz\tfuzz\t{reason}\n\
             tools/a\tfuzz\t{reason}\n"
        );
        assert_eq!(
            Tree::good().set(kinds, &text).lines(),
            [
                "TK001 tools/xtask/test-kinds.tsv:2: \"fuzzing\" is none of the eight test kinds",
                "TK001 tools/xtask/test-kinds.tsv:3: tools/zz is not a crate",
                "TK001 tools/xtask/test-kinds.tsv:4: the crate tools/a has a fuzz test; the \
                 line is stale"
            ]
        );
        // A file that is no table of three columns stops the check.
        for wrong in [
            "crate\tkind\n",
            "crate\tkind\treason\ntools/a\tfuzz\n",
            "a\tb\tc\n",
            "",
        ] {
            let error = check(&Tree::good().set(kinds, wrong).0).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{wrong:?}");
            assert!(
                error.to_string().contains("tools/xtask/test-kinds.tsv"),
                "{error}"
            );
        }
        let error = check(&Tree::good().without(kinds).0).unwrap_err();
        assert_eq!(error.exit_code(), 2);
    }

    // spec: rules:never-broken:12 plan:6:63
    // CLAUDE.md, rule 9: "Parsers and decoders return errors, respect the
    // limits in plan section 3.1, and have a fuzz target from the first
    // commit." docs/plan.md, section 6: "Fuzzing: one target per parser and
    // decoder". A crate marked `parser` or `decoder` in the column `parses`
    // of tools/xtask/layers.tsv needs a fuzz target: TK001 names it when it
    // has none, and a line of test-kinds.tsv with a reason does not excuse
    // it. An unmarked crate may still answer its fuzz kind with a reason.
    #[test]
    fn tk001_a_crate_marked_parser_or_decoder_needs_a_fuzz_target_and_no_reason_does() {
        let layers = "tools/xtask/layers.tsv";
        let kinds = "tools/xtask/test-kinds.tsv";
        let marked = |mark: &str| {
            Tree::good().set(
                layers,
                &format!("crate\tlayer\tpure\tparses\na\tcore\t-\t{mark}\n"),
            )
        };
        let reason = "crate\tkind\treason\ntools/a\tfuzz\tit reads no format from outside at all\n";
        for mark in ["parser", "decoder"] {
            assert_eq!(marked(mark).lines(), [] as [&str; 0], "{mark}");
            let without = marked(mark).without("tools/a/fuzz/f.rs");
            let missing = format!(
                "TK001 tools/a: marked {mark} in tools/xtask/layers.tsv and has no fuzz \
                 target (rule 9: a fuzz target from the first commit)"
            );
            assert_eq!(without.lines(), std::slice::from_ref(&missing), "{mark}");
            assert_eq!(
                without.set(kinds, reason).lines(),
                [
                    format!(
                        "TK001 tools/xtask/test-kinds.tsv:2: the crate tools/a is marked {mark} \
                         in tools/xtask/layers.tsv; a reason does not answer its fuzz kind \
                         (rule 9)"
                    ),
                    missing,
                ],
                "{mark}"
            );
        }
        // An unmarked crate answers its fuzz kind with a reason, as before.
        let unmarked = marked("-").without("tools/a/fuzz/f.rs");
        assert_eq!(
            unmarked.lines(),
            ["TK001 tools/a: no fuzz test and no line with a reason in \
              tools/xtask/test-kinds.tsv"]
        );
        assert_eq!(unmarked.set(kinds, reason).lines(), [] as [&str; 0]);
        // A layers file that cannot be read stops the check.
        let error = check(&marked("lexer").0).unwrap_err();
        assert_eq!(error.exit_code(), 2);
        assert_eq!(
            error.to_string(),
            "environment: tools/xtask/layers.tsv: line 2: the mark \"lexer\" in the \
             column parses is not parser, decoder or -"
        );
    }

    // spec: plan:3.14:43
    // docs/plan.md, 3.14: "Parsers, decoders and the rasteriser's inner
    // loops are pure and" "are covered by unit, property and fuzz tests
    // instead." Phase plan E1, row plan:3.14:43: "TK001 treats the
    // `simulation` kind as answered for a crate marked pure, with the
    // generated reason "pure (plan 3.14)". Unit, property and fuzz remain
    // required for those crates. Tested: a pure crate without a fuzz test
    // still fails TK001."
    #[test]
    fn tk001_a_crate_marked_pure_needs_no_simulation_and_still_needs_fuzz() {
        let layers = "tools/xtask/layers.tsv";
        let kinds = "tools/xtask/test-kinds.tsv";
        let missing = |kind: &str| {
            format!(
                "TK001 tools/a: no {kind} test and no line with a reason in \
                 tools/xtask/test-kinds.tsv"
            )
        };
        let marked = |mark: &str| {
            Tree::good().without("tools/a/sim/w.rs").set(
                layers,
                &format!("crate\tlayer\tpure\tparses\na\tcore\t{mark}\t-\n"),
            )
        };
        assert_eq!(marked("yes").lines(), [] as [&str; 0]);
        assert_eq!(marked("-").lines(), [missing("simulation")]);
        // Without the layers file no crate is pure (`xtask deps` demands
        // the file, `DP005`).
        assert_eq!(
            Tree::good().without("tools/a/sim/w.rs").lines(),
            [missing("simulation")]
        );
        // Unit, property and fuzz are still demanded.
        assert_eq!(
            marked("yes").without("tools/a/fuzz/f.rs").lines(),
            [missing("fuzz")]
        );
        assert_eq!(
            marked("yes")
                .replace("tools/a/src/lib.rs", "prop::check", "prop::cases")
                .lines(),
            [missing("property")]
        );
        // The mark is on the package name, which the manifest gives.
        let named = |name: &str| {
            marked("yes").set(
                "tools/a/Cargo.toml",
                &format!("[package]\nname = \"{name}\"\n"),
            )
        };
        assert_eq!(named("a").lines(), [] as [&str; 0]);
        assert_eq!(named("other").lines(), [missing("simulation")]);
        let renamed =
            named("other").set(layers, "crate\tlayer\tpure\tparses\nother\tcore\tyes\t-\n");
        assert_eq!(renamed.lines(), [] as [&str; 0]);
        // A line that excuses what the mark answers is stale.
        let line = marked("yes").set(
            kinds,
            "crate\tkind\treason\ntools/a\tsimulation\tnothing here can be simulated\n",
        );
        assert_eq!(
            line.lines(),
            [
                "TK001 tools/xtask/test-kinds.tsv:2: the crate tools/a is marked pure in \
              tools/xtask/layers.tsv, which answers its simulation kind (pure (plan 3.14)); \
              the line is stale"
            ]
        );
        // A layers file that cannot be read stops the check.
        let error = check(&marked("maybe").0).unwrap_err();
        assert_eq!(error.exit_code(), 2);
        assert_eq!(
            error.to_string(),
            "environment: tools/xtask/layers.tsv: line 2: the mark \"maybe\" in the \
             column pure is not yes or -"
        );
    }

    // spec: rules:tdd:24
    // CLAUDE.md, "Test-driven development": "Never regenerate an expectation
    // to make a failing test pass without explaining in" the commit what
    // changed. EX001: a file under `tests/expected/` whose SHA-256 is not
    // the newest line for its path in `tests/expected/CHANGES.tsv`.
    #[test]
    fn ex001_an_expectation_without_its_line() {
        let changes = "tests/expected/CHANGES.tsv";
        let header = "path\tsha256\treason\n";
        let reason = "first output, read by eye";
        let tree = Tree::good().set("tests/expected/a/out.txt", "abc");
        assert_eq!(
            tree.lines(),
            ["EX001 tests/expected/a/out.txt: tests/expected/CHANGES.tsv is missing"]
        );
        assert_eq!(
            tree.clone().set(changes, header).lines(),
            ["EX001 tests/expected/a/out.txt: no line in tests/expected/CHANGES.tsv"]
        );
        let good = format!(
            "{header}tests/expected/a/out.txt\t{ABD}\t{reason}\ntests/expected/a/out.txt\t{ABC}\t{reason}\n"
        );
        assert_eq!(tree.clone().set(changes, &good).lines(), [] as [&str; 0]);
        // The newest line is the last one for the path.
        let old = format!(
            "{header}tests/expected/a/out.txt\t{ABC}\t{reason}\ntests/expected/a/out.txt\t{ABD}\t{reason}\n"
        );
        assert_eq!(
            tree.clone().set(changes, &old).lines(),
            [format!(
                "EX001 tests/expected/a/out.txt: its SHA-256 is {ABC}; the newest line for it \
                 in tests/expected/CHANGES.tsv (line 3) says {ABD}"
            )]
        );
        // 19 characters are not a reason.
        let short = format!("{header}tests/expected/a/out.txt\t{ABC}\tthe output changed.\n");
        assert_eq!(
            tree.set(changes, &short).lines(),
            ["EX001 tests/expected/CHANGES.tsv:2: the reason has fewer than 20 characters"]
        );
        // No expectation, no file.
        assert_eq!(Tree::good().lines(), [] as [&str; 0]);
    }

    // spec: rules:agent:1
    // CLAUDE.md, "Working as an agent on this project": "more than from the
    // tree. Derive each algorithm from the specification or a" cited paper
    // and note the source in a comment. PV004: a source file of an engine
    // crate with `// spec:` tags other than `none` and no `// source:` line
    // naming a registered document's section or a cited paper.
    #[test]
    fn pv004_an_engine_file_with_tags_and_no_source_line() {
        let phases = format!("{PHASES}P1\tP1\tcrates/c\t2026-01-02\t-\n");
        let engine = Tree::good()
            .with_crate("crates/c")
            .set("docs/phases/phases.tsv", &phases);
        let file = "crates/c/src/lex.rs";
        let tagged = "pub fn f() {}\n\n// spec: ISO32000-1:7.3.4.2:3\n// ISO 32000-1, 7.3.4.2.\n#[test]\nfn t() {}\n";
        assert_eq!(
            engine.clone().set(file, tagged).lines(),
            [
                "PV004 crates/c/src/lex.rs:3: the file has `// spec:` tags and no `// source:` \
              line that names a registered document with a section, or `paper:` with a citation"
            ]
        );
        for source in [
            "// source: ISO32000-1 7.3.4.2 \"Literal Strings\"\n",
            "    // source: paper: Aiken and Schleimer, Winnowing, SIGMOD 2003\n",
        ] {
            let text = format!("{source}{tagged}");
            assert_eq!(
                engine.clone().set(file, &text).lines(),
                [] as [&str; 0],
                "{source}"
            );
        }
        for source in [
            "// source: ISO99999 7.3\n",
            "// source: ISO32000-1\n",
            "// source: paper:\n",
            "// source:\n",
            "// the source: ISO32000-1 7.3\n",
        ] {
            let text = format!("{source}{tagged}");
            assert_eq!(engine.clone().set(file, &text).lines().len(), 1, "{source}");
        }
        // Tags that are all `none` ask for no source, and a tool is no
        // engine crate.
        let none = "// spec: none - repair of broken files\n#[test]\nfn t() {}\n";
        assert_eq!(engine.clone().set(file, none).lines(), [] as [&str; 0]);
        assert_eq!(
            engine.set("tools/a/src/lex.rs", tagged).lines(),
            [] as [&str; 0]
        );
    }

    // spec: none - phase plan E0, 2.1: the data file `docs/phases/phases.tsv`
    // as built in A7a. A file that is no table of its five columns stops
    // the check with exit code 2; it is never read as "no phase".
    #[test]
    fn a_phases_file_that_is_no_table_stops_the_check() {
        let phases = "docs/phases/phases.tsv";
        for wrong in [
            "",
            "phase\tcrate\n",
            "phase\tplan\tcrate\tapproved\tclosed\nP1\ttools/a\n",
            "phase\tplan\tcrate\tapproved\tclosed\nP1\tP1\ttools/a\t2026-01-02\t-",
        ] {
            let error = check(&Tree::good().set(phases, wrong).0).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{wrong:?}");
            assert!(error.to_string().contains(phases), "{error}");
        }
        assert_eq!(
            check(&Tree::good().without(phases).0)
                .unwrap_err()
                .exit_code(),
            2
        );
    }

    // spec: none - phase plan E0, 2.1: the columns `approved` and `closed`
    // of `phases.tsv` hold a date YYYY-MM-DD with a year of 0000 to 9999, a
    // month of 1 to 12 and a day of 1 to 31; both ends are dates.
    #[test]
    fn the_ends_of_each_part_of_a_date_are_dates() {
        for date in ["0000-01-01", "9999-01-01", "2026-12-01", "2026-01-31"] {
            assert!(is_date(date), "{date}");
        }
    }

    // spec: none - CommonMark 0.31.2, 4.2 "ATX headings": an opening run of
    // 1 to 6 `#` followed by a space; the level is the length of the run.
    #[test]
    fn a_heading_is_one_to_six_hashes_and_a_space() {
        let level = |text: &str| heading(1, text).map(|heading| heading.level);
        assert_eq!(level(" x"), None);
        assert_eq!(level("# a"), Some(1));
        assert_eq!(level("###### a"), Some(6));
        assert_eq!(level("####### a"), None);
        assert_eq!(level("#a"), None);
    }

    // spec: none - phase plan E0, 2.1: a section ends before the next heading
    // of the same or a higher level; a lower one stays inside it, and no
    // heading opens no section.
    #[test]
    fn a_section_ends_at_the_next_heading_of_its_level_or_higher() {
        let text = "## a\n### b\n# c\n## d\n";
        assert_eq!(section(&headings(text), 0), (1, 3));
        assert_eq!(section(&[], 0), (0, 0));
    }

    // spec: none - phase plan E0, 2.1, PH004: the criteria of a phase are
    // those of the subsection of the exit-criteria section whose heading
    // names the phase; neither the section's own heading nor a heading after
    // the section is such a subsection.
    #[test]
    fn the_criteria_section_is_a_subsection_that_names_the_phase() {
        let find = |text: &str| criteria_section(&headings(text), "P1");
        assert_eq!(
            find("## Exit criteria of P1\n### P1\n"),
            Some((2, usize::MAX))
        );
        assert_eq!(find("## Exit criteria\n## Notes on P1\n"), Some((1, 2)));
        assert_eq!(
            find("## Exit criteria\n### P0\n### P1\n"),
            Some((3, usize::MAX))
        );
    }

    // spec: none - phase plan E0, 2.1, PH004: the IDs are the first cells of
    // the table lines after the two lines that head each table, in every
    // table of the section.
    #[test]
    fn each_table_of_the_criteria_has_its_own_two_heading_lines() {
        let plan = "## Exit criteria\n\n| # | A |\n|---|---|\n| 1 | x |\n\ntext\n\n\
                    | # | B |\n|---|---|\n| 2 | y |\n";
        assert_eq!(criteria(plan, (1, usize::MAX)), ["1", "2"]);
    }

    // spec: rules:phase-gate:6
    // CLAUDE.md, "Phase gate", step 1: "the test list, written before any
    // design detail: unit, integration,". PH001: one heading that names both
    // parts does not put the test list after the data structures.
    #[test]
    fn ph001_one_heading_for_the_test_list_and_the_data_structures() {
        let plan = "docs/phases/P1-plan.md";
        let tree = Tree::good().replace(plan, "## 4. Test list\n", "").replace(
            plan,
            "## 6. Data structures and algorithms",
            "## 6. Test list, data structures and algorithms",
        );
        assert_eq!(tree.lines(), [] as [&str; 0]);
    }

    // spec: rules:phase-gate:11
    // CLAUDE.md, "Phase gate", step 2: "It writes
    // `docs/phases/<phase>-review.md` with findings ranked by severity."
    // PH002: an ID is an optional prefix of a capital and digits before a
    // hyphen, one of `S`, `M`, `m`, and digits followed by a full stop.
    #[test]
    fn ph002_a_finding_id_has_digits_after_its_letter_and_its_prefix() {
        assert_eq!(finding_id("R2-S1. x"), Some("R2-S1"));
        assert_eq!(finding_id("S1. x"), Some("S1"));
        for wrong in ["R-S1.", "S.", "S1x"] {
            assert_eq!(finding_id(wrong), None, "{wrong}");
        }
        // A finding under no severity heading is still a finding to name.
        assert_eq!(
            read_review("p", "### S1. x\n").noted,
            [Noted {
                line: 1,
                id: "S1".to_string(),
                severe: false
            }]
        );
    }

    // spec: rules:phase-gate:11 rules:phase-gate:20
    // CLAUDE.md, "Phase gate", step 2: "It writes
    // `docs/phases/<phase>-review.md` with findings ranked by severity."
    // PH002: `<stem>-review.md` is review 1, `-review-<n>` and `-check-<n>`
    // take a number of digits only.
    #[test]
    fn ph002_the_number_of_a_review_or_check_file() {
        let file = |name: &str| review_file("P1", &format!("docs/phases/{name}"));
        assert_eq!(file("P1-review.md"), Some((1, false)));
        assert_eq!(file("P1-review-3.md"), Some((3, false)));
        assert_eq!(file("P1-check-2.md"), Some((2, true)));
        for wrong in ["P1-review-.md", "P1-check-+2.md", "P1-check-2x.md"] {
            assert_eq!(file(wrong), None, "{wrong}");
        }
    }

    // spec: rules:phase-gate:12 rules:phase-gate:20
    // CLAUDE.md, "Phase gate", step 3: "**Resolve.** Change the plan for
    // every finding, or write next to the finding" why it does not apply;
    // "fix of every finding; the full review is repeated only when that
    // check" asks for it. PH002: the findings follow the numbers of their
    // files; the resolution block is the text below its heading and above
    // the next; a later review answers a check that asks for one.
    #[test]
    fn ph002_the_files_in_order_and_the_block_between_its_headings() {
        let plan = "docs/phases/P1-plan.md";
        let check = "docs/phases/P1-check-2.md";
        let tree = Tree::good()
            .replace(plan, "- **M1**, **m1**:", "- **m1**:")
            .set(check, &format!("{CHECK}\n## Minor\n\n- **C2-m1.** x\n"));
        assert_eq!(
            tree.lines(),
            [
                "PH002 docs/phases/P1-review.md:11: the resolution block of docs/phases/P1-plan.md \
                 does not name the finding M1",
                "PH002 docs/phases/P1-check-2.md:9: the resolution block of \
                 docs/phases/P1-plan.md does not name the finding C2-m1"
            ]
        );
        let unnamed = Tree::good().replace(plan, "- **S1**: accepted.\n", "");
        let missing = [
            "PH002 docs/phases/P1-review.md:5: the resolution block of docs/phases/P1-plan.md \
             does not name the finding S1",
        ];
        let tree = unnamed.clone().replace(
            plan,
            "## 9. Review resolution\n",
            "## 9. Review resolution of S1\n",
        );
        assert_eq!(tree.lines(), missing);
        let tree = unnamed.replace(
            plan,
            "- **M1**, **m1**: accepted.\n",
            "- **M1**, **m1**: accepted.\n## 10. S1\n",
        );
        assert_eq!(tree.lines(), missing);
        let third = "# Third review\n\n## Minor\n\n- **m1.** Still small.\n";
        let tree = Tree::good()
            .replace(check, "not requested", "requested")
            .set("docs/phases/P1-review-3.md", third);
        assert_eq!(tree.lines(), [] as [&str; 0]);
    }

    // spec: plan:4:28
    // docs/plan.md, section 4: "Named file sets (`render`, `damaged`,
    // `text`, …) are the sets of the corpus" manifest. PH005: a set is named
    // for a criterion below the exit-criteria heading and above the next,
    // and `--set` before no name names no set.
    #[test]
    fn ph005_only_the_body_of_the_exit_criteria_names_sets() {
        let plan = "docs/phases/P1-plan.md";
        for (from, to) in [
            ("## 8. Exit criteria\n", "## 8. Exit criteria (--set x)\n"),
            (
                "## 9. Review resolution\n",
                "## 9. Review resolution --set x\n",
            ),
            ("| `cargo test` |", "| --set `a` |"),
        ] {
            let tree = Tree::good().replace(plan, from, to);
            assert_eq!(tree.lines(), [] as [&str; 0], "{to}");
        }
    }

    // spec: rules:agent:12
    // CLAUDE.md, "Working as an agent on this project": "**Reports.** State
    // what was run and what it printed. Distinguish measured". PH004: a
    // gate report is a `.json` file, and a tree-hash line holds a SHA-256.
    #[test]
    fn ph004_a_gate_report_that_is_no_json_or_a_tree_hash_that_is_no_hash() {
        let report = "docs/phases/P1-report.md";
        let tree = Tree::closed().replace(
            report,
            "aarch64-apple-darwin-nightly.json",
            "aarch64-apple-darwin-nightly.txt",
        );
        assert_eq!(
            tree.lines().first().map(String::as_str),
            Some(
                "PH004 docs/phases/P1-report.md:5: a gate-report line reads \"gate report: \
                 <file>.json <sha256>\""
            )
        );
        let tree =
            Tree::closed().replace(report, &format!("tree hash: {TREE_HASH}"), "tree hash: xyz");
        assert_eq!(
            tree.lines().first().map(String::as_str),
            Some(
                "PH004 docs/phases/P1-report.md:6: a tree-hash line reads \"tree hash: <sha256>\""
            )
        );
    }

    // spec: rules:tdd:24
    // CLAUDE.md, "Test-driven development": "Never regenerate an expectation
    // to make a failing test pass without explaining in" the commit what
    // changed. EX001: 20 characters are a reason.
    #[test]
    fn ex001_twenty_characters_are_a_reason() {
        let changes = format!(
            "path\tsha256\treason\ntests/expected/a/out.txt\t{ABC}\tthe outputs changed.\n"
        );
        let tree = Tree::good()
            .set("tests/expected/a/out.txt", "abc")
            .set("tests/expected/CHANGES.tsv", &changes);
        assert_eq!(tree.lines(), [] as [&str; 0]);
    }

    // spec: rules:agent:1
    // CLAUDE.md, "Working as an agent on this project": "more than from the
    // tree. Derive each algorithm from the specification or a" cited paper
    // and note the source in a comment. PV004: the header of the registry
    // names no document.
    #[test]
    fn pv004_the_header_of_the_registry_is_no_document() {
        let phases = format!("{PHASES}P1\tP1\tcrates/c\t2026-01-02\t-\n");
        let tree = Tree::good()
            .with_crate("crates/c")
            .set("docs/phases/phases.tsv", &phases)
            .set(
                "crates/c/src/lex.rs",
                "// source: name 7.3\n// spec: ISO32000-1:7.3.4.2:3\n#[test]\nfn t() {}\n",
            );
        assert_eq!(tree.lines().len(), 1, "{:?}", tree.lines());
        assert!(tree.lines()[0].starts_with("PV004 crates/c/src/lex.rs:2: "));
    }

    // spec: plan:4:19
    // docs/plan.md, section 4: "and approved; every exit criterion in it is
    // reported as met, with evidence". PH004: a closing date that is no
    // date, and one report per phase however many crates it closes.
    #[test]
    fn ph004_a_closing_date_that_is_no_date_and_one_report_per_phase() {
        let phases = "docs/phases/phases.tsv";
        let tree = Tree::closed().replace(phases, "2026-02-03", "2026-2-3");
        assert_eq!(
            tree.lines(),
            [
                "PH004 docs/phases/phases.tsv:2: the closing date \"2026-2-3\" is neither a date \
                 YYYY-MM-DD nor \"-\""
            ]
        );
        let two = "phase\tplan\tcrate\tapproved\tclosed\n\
                   P1\tP1\ttools/a\t2026-01-02\t2026-02-03\n\
                   P1\tP1\ttools/b\t2026-01-02\t2026-02-03\n";
        let tree = Tree::closed()
            .without("docs/phases/P1-report.md")
            .set(phases, two);
        assert_eq!(
            tree.lines(),
            [
                "PH004 docs/phases/phases.tsv:2: the phase P1 is closed and \
                 docs/phases/P1-report.md is missing"
            ]
        );
    }

    // spec: none - phase plan E0, 2.1: the facts are read from the tree in
    // the order of their names; a path that cannot be read as what it should
    // be stops the check, only a missing one is no file.
    #[test]
    fn the_tree_is_read_in_order_and_an_unreadable_path_stops_it() {
        let root = std::env::temp_dir().join(format!("process-facts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("d");
        std::fs::create_dir_all(dir.join("three")).unwrap();
        std::fs::create_dir_all(dir.join("one")).unwrap();
        std::fs::write(dir.join("zeta.rs"), "").unwrap();
        std::fs::write(dir.join("b.rs"), "").unwrap();
        let names: Vec<String> = names_in(&dir)
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names, ["b.rs", "one", "three", "zeta.rs"]);
        assert!(names_in(&dir.join("b.rs")).is_err());
        assert_eq!(names_in(&dir.join("none")).unwrap().len(), 0);
        std::fs::create_dir_all(root.join(KINDS_FILE)).unwrap();
        assert!(facts(&root).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
