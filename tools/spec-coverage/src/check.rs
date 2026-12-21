//! The check itself: every finding code of phase plan E0, 2.6, and the
//! facts the other commands print.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use testkit::{sha256, tsv};

use crate::registry::{self, Document, Kind};
use crate::rows::{self, Loc, Row, Rw, Status};
use crate::sentences::{first_cells, sentences};
use crate::tags::{self, Half, Scan, Word, is_target};
use crate::text::{FixedMap, FixedSet, Headings, Structure, Text, pages};
use crate::{Error, Finding, Tree};

/// The list of closed phases: a header `phase`, then one phase per line in
/// the order of closing.
pub const PHASES: &str = "spec-coverage/phases.tsv";
/// The residue of appendix A: `document`, `first`, `last`, `class`,
/// `reason`.
pub const UNROWED: &str = "spec-coverage/unrowed.tsv";

/// The Arlington objects each phase claims (phase plan E1, 6.10): a file of
/// the tool's directory, not a row file.
pub const ARLINGTON_CLAIMS: &str = "spec-coverage/arlington-claims.tsv";
/// The header line of [`UNROWED`].
pub const UNROWED_HEADER: &str = "document\tfirst\tlast\tclass\treason";
/// The list of sources a registered document needs a row in.
pub const SOURCES: &str = "specs/SOURCES.tsv";
/// The list of documents a registered document needs a line in.
pub const README: &str = "specs/README.md";
/// Where deviations are recorded.
pub const DEVIATIONS: &str = "docs/deviations.md";

/// The classes of text without a row (appendix A; a closed list).
/// `other-section` and `running-head` are phase plan E1, 3.5.
pub const CLASSES: [&str; 12] = [
    "description",
    "lead-in",
    "rationale",
    "fenced",
    "listing",
    "continuation",
    "template",
    "example-body",
    "link",
    "proposal",
    "other-section",
    "running-head",
];

/// How the reason of a rule that no tool can check begins (rules,
/// "Statuses"). The prefix is compared exactly.
pub const UNCHECKABLE: &str = "not checkable by a tool, because";

/// What a run of [`check`] is asked to do beyond the default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// For SC011: pairs of a document's name and the path of the rows that
    /// `arlington-gen rows` wrote for it.
    pub generated: Vec<(String, String)>,
}

/// A row as the commands other than `check` need it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowFact {
    /// The ID.
    pub id: String,
    /// The document's name.
    pub document: String,
    /// The section part of the ID.
    pub section: String,
    /// The number part of the ID.
    pub number: usize,
    /// The row file.
    pub file: String,
    /// The line in the row file.
    pub line: usize,
    /// The status.
    pub status: Status,
    /// The phase.
    pub phase: Option<String>,
    /// Where the quote stands, if it was found exactly once where the row
    /// says.
    pub source: Option<Source>,
    /// For a deviation: whether the test its note names exists.
    pub named_test: bool,
    /// The physical page of a row of a paged document.
    pub page: Option<u64>,
    /// How many tests that run in the `commit` tier, or whose tag names
    /// their tier, carry the ID.
    pub tests: usize,
    /// Whether the row is `not-applicable` with a reason that begins "not
    /// checkable by a tool, because" (rules, "Statuses").
    pub uncheckable: bool,
    /// The ID the note names as the row this row replaces (`replaces: <id>`).
    pub replaces: Option<String>,
    /// Whether another row replaces this one, so that it needs no test
    /// (rules, "Requirement list": "Errata rows replace the text they
    /// correct").
    pub replaced: bool,
    /// The `rw` column.
    pub rw: Rw,
    /// The phase the note names after `writer:`.
    pub writer_phase: Option<String>,
    /// Whether a test that counts carries the reader half.
    pub reader: bool,
    /// Whether a test that counts carries the writer half.
    pub writer: bool,
}

/// The lines of a registered text that a quote spans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The path of the text.
    pub path: String,
    /// The line of the quote's first token.
    pub first: usize,
    /// The line of its last token.
    pub last: usize,
    /// The SHA-256 of those lines, joined by line feeds.
    pub hash: String,
    /// Whether the document is one of the project's own.
    pub own: bool,
}

/// A sentence that no row quotes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unrowed {
    /// The document's name.
    pub document: String,
    /// The path of its text.
    pub path: String,
    /// The line the sentence begins on.
    pub line: usize,
    /// The class `unrowed.tsv` gives it; `None` when no range holds it,
    /// which is SC015 unless the sentence is information.
    pub class: Option<String>,
    /// Whether the sentence is information rather than a finding: it stands
    /// on a page of a paged document that its rows cite but that the
    /// registry does not claim.
    pub information: bool,
    /// The sentence.
    pub text: String,
}

/// The result of a check.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    /// The findings, sorted by file, line, code and text.
    pub findings: Vec<Finding>,
    /// Every well-formed row, in the order of the registry and the row
    /// files.
    pub rows: Vec<RowFact>,
    /// Every sentence in a claimed range that no row quotes.
    pub unrowed: Vec<Unrowed>,
    /// Per crate directory, the number of tests tagged `// spec: none`.
    pub none: BTreeMap<String, usize>,
    /// The closed phases, in the order of closing.
    pub closed: Vec<String>,
    /// The rows of the project's own documents whose source lines differ
    /// from the hash recorded when the last phase was closed, one line of
    /// text each. Information, not findings (SC008).
    pub changed: Vec<String>,
    /// The names of the registered documents, in the order of the registry.
    pub documents: Vec<String>,
}

/// One document with everything read for it.
struct Loaded {
    document: Document,
    text: String,
    rows: Option<String>,
}

/// Checks the tree.
pub fn check(tree: &dyn Tree, options: &Options) -> Result<Checked, Error> {
    let mut findings = Vec::new();
    let documents = registry::parse(&tree.need(registry::PATH)?, &mut findings);
    let closed = closed_phases(tree, &mut findings)?;
    let scan = tags::scan(tree)?;
    let deviations = tree.text(DEVIATIONS)?.unwrap_or_default();
    listed_in_specs(tree, &documents, &mut findings)?;
    unregistered_row_files(tree, &documents, &mut findings)?;

    let mut loaded = Vec::new();
    for document in documents {
        if document.kind == Kind::Model {
            // The text of a model is a directory; its files are read per row.
            let rows = tree.text(&document.rows_path())?;
            loaded.push(Loaded {
                document,
                text: String::new(),
                rows,
            });
            continue;
        }
        let bytes = tree
            .read(&document.text)?
            .ok_or_else(|| Error::Missing(document.text.clone()))?;
        if let Some(expected) = &document.sha256 {
            let digest =
                sha256::digest(&bytes).map_err(|_| Error::TooLong(document.text.clone()))?;
            let found = sha256::hex(&digest);
            if &found != expected {
                findings.push(Finding::new(
                    "SC008",
                    registry::PATH,
                    document.line,
                    format!(
                        "`{}` has the SHA-256 {found}, not the registered one",
                        document.text
                    ),
                ));
            }
        }
        let text = String::from_utf8(bytes).map_err(|_| Error::NotUtf8(document.text.clone()))?;
        let rows = tree.text(&document.rows_path())?;
        loaded.push(Loaded {
            document,
            text,
            rows,
        });
    }

    let mut checked = Checked {
        closed,
        documents: loaded.iter().map(|l| l.document.name.clone()).collect(),
        ..Checked::default()
    };
    let mut unrowed = unrowed_ranges(tree, &loaded, &mut findings)?;
    // The rows that another row replaces. The notes are read ahead of the
    // rows, because a replaced row may stand before the row that names it.
    let replaced: FixedSet<&str> = loaded
        .iter()
        .filter_map(|entry| entry.rows.as_deref())
        .flat_map(tsv::rows)
        .filter_map(|row| rows::replaces(row.fields.get(6)?))
        .collect();
    let test_names: FixedSet<&str> = scan
        .tests
        .iter()
        .filter(|test| test.line != 1 || !is_target(&test.file))
        .map(|test| test.name.as_str())
        .collect();

    for entry in &loaded {
        let document = &entry.document;
        let path = document.rows_path();
        let text = Text::new(&entry.text);
        let model = document.kind == Kind::Model;
        let parsed = match &entry.rows {
            Some(rows) => rows::parse(&document.name, &path, rows, !model, &mut findings),
            None => Vec::new(),
        };
        let headings = match document.kind {
            Kind::Lines(headings) => headings,
            Kind::Paged | Kind::Model => Headings::Markdown,
        };
        let layout = (!model).then(|| Layout {
            pages: pages(&text),
            structure: Structure::new(&text, headings),
            headings,
        });
        let mut items: Vec<(Range<usize>, &str)> = Vec::new();
        let located = match &layout {
            Some(layout) => {
                range_rules(document, &layout.pages, &unrowed, &mut findings);
                locate_rows(
                    document,
                    &text,
                    layout,
                    &path,
                    &parsed,
                    &mut items,
                    &mut findings,
                )
            }
            None => {
                model_rows(tree, document, &path, &parsed, &mut findings)?;
                vec![None; parsed.len()]
            }
        };
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for (row, place) in parsed.iter().zip(&located) {
            let is_replaced = replaced.contains(row.id);
            let closed: &[String] = if is_replaced { &[] } else { &checked.closed };
            status_rules(document, &path, row, closed, &mut findings);
            let mut named_test = false;
            if row.status == Status::Deviation {
                named_test = row.test().is_some_and(|name| test_names.contains(name));
                deviation_rules(&path, row, named_test, &deviations, &mut findings);
            }
            let source = match place {
                Some((first, last)) => {
                    spans.push((*first, *last));
                    source_of(document, &text, *first, *last)?
                }
                None => None,
            };
            checked.rows.push(RowFact {
                id: row.id.to_string(),
                document: document.name.clone(),
                section: row.section.to_string(),
                number: row.number,
                file: path.clone(),
                line: row.line,
                status: row.status,
                phase: row.phase.map(str::to_string),
                source,
                named_test,
                page: match rows::parse_loc(row.loc) {
                    Some(Loc::Page(page)) => Some(page),
                    _ => None,
                },
                tests: 0,
                // mutant-equivalent: not equivalent, but out of reach of the cap:
                // `check_tests::a_row_states_its_page_and_whether_it_is_uncheckable`
                // fails on `!=` (checked by hand, 2026-12-15), and the cheaper
                // covering tests fill the 0.2 s of CPU a mutant may spend (user's
                // decision of 2026-12-11).
                uncheckable: row.status == Status::NotApplicable
                    // mutant-equivalent: not equivalent, but out of reach of the cap:
                    // the same test fails on `||` (checked by hand, 2026-12-15).
                    && row.note.starts_with(UNCHECKABLE),
                replaces: rows::replaces(row.note).map(str::to_string),
                replaced: is_replaced,
                rw: row.rw,
                writer_phase: row.writer_phase().map(str::to_string),
                reader: false,
                writer: false,
            });
        }
        if let Some(layout) = &layout {
            uncovered(
                document,
                &text,
                layout,
                &Quoted {
                    spans: &spans,
                    items: &items,
                },
                &mut unrowed,
                &mut checked,
                &mut findings,
            );
            unnamed_pages(
                document,
                &path,
                &layout.pages,
                &parsed,
                &checked.unrowed,
                &mut findings,
            );
        }
        for (name, generated) in &options.generated {
            if name == &document.name {
                let generated = tree.need(generated)?;
                generated_rows(
                    document,
                    &path,
                    entry.rows.as_deref(),
                    &generated,
                    &mut findings,
                );
            }
        }
    }
    for range in unrowed.iter().filter(|range| !range.used) {
        findings.push(Finding::new(
            "SC015",
            UNROWED,
            range.line,
            format!(
                "stale: no sentence without a row begins in L{} to L{} of `{}`",
                range.first, range.last, range.document
            ),
        ));
    }
    tag_rules(&scan, &mut checked, &mut findings);
    replacement_rules(&checked, &mut findings);
    vanished_ids(tree, &checked, &mut findings)?;
    changed_rows(tree, &mut checked)?;
    findings.sort();
    findings.dedup();
    checked.findings = findings;
    Ok(checked)
}

fn closed_phases(tree: &dyn Tree, findings: &mut Vec<Finding>) -> Result<Vec<String>, Error> {
    let Some(text) = tree.text(PHASES)? else {
        return Ok(Vec::new());
    };
    let mut closed = Vec::new();
    for row in tsv::rows(&text) {
        match row.fields.as_slice() {
            ["phase"] if row.line == 1 => {}
            [phase] if row.line > 1 && rows::is_phase(phase) => closed.push(phase.to_string()),
            _ => findings.push(Finding::new("SC001", PHASES, row.line, "not a phase")),
        }
    }
    Ok(closed)
}

/// SC012: "a registered document without a row in `specs/SOURCES.tsv` and a
/// line in `specs/README.md` (the project's own two documents excepted)".
fn listed_in_specs(
    tree: &dyn Tree,
    documents: &[Document],
    findings: &mut Vec<Finding>,
) -> Result<(), Error> {
    if documents.iter().all(Document::own) {
        return Ok(());
    }
    let sources = tree.text(SOURCES)?.unwrap_or_default();
    let readme = tree.text(README)?.unwrap_or_default();
    let listed: FixedSet<&str> = tsv::rows(&sources)
        .iter()
        .filter_map(|row| row.fields.first().copied())
        .collect();
    for document in documents.iter().filter(|document| !document.own()) {
        let mut reject = |text: String| {
            findings.push(Finding::new("SC012", registry::PATH, document.line, text));
        };
        match &document.source {
            Some(source) if listed.contains(source.as_str()) => {}
            Some(source) => reject(format!("`{source}` has no row in `{SOURCES}`")),
            // A vendored model is listed in `specs/README.md` by commit.
            None if document.kind == Kind::Model => {}
            None => reject(format!("`{}` names no row of `{SOURCES}`", document.name)),
        }
        match &document.readme {
            Some(word) if readme.lines().any(|line| line.contains(word.as_str())) => {}
            Some(word) => reject(format!("no line of `{README}` names `{word}`")),
            None => reject(format!("`{}` names no line of `{README}`", document.name)),
        }
    }
    Ok(())
}

/// SC001 for a `.tsv` file in `spec-coverage/` that is neither one of the
/// tool's own files nor the row file of a registered document.
fn unregistered_row_files(
    tree: &dyn Tree,
    documents: &[Document],
    findings: &mut Vec<Finding>,
) -> Result<(), Error> {
    for path in tree.files("spec-coverage", &["closed"])? {
        let known = [registry::PATH, PHASES, UNROWED, ARLINGTON_CLAIMS].contains(&path.as_str())
            || documents
                .iter()
                .any(|document| document.rows_path() == path);
        if path.ends_with(".tsv") && !known {
            findings.push(Finding::new(
                "SC001",
                &path,
                1,
                "row file of no registered document",
            ));
        }
    }
    Ok(())
}

/// The token range of the unit a row cites, and for a line document its
/// lines.
struct Unit {
    tokens: Range<usize>,
    lines: (usize, usize),
}

/// What is worked out once per document: its pages, and its lines
/// classified with its form of headings (a paged text has Markdown's).
struct Layout {
    pages: BTreeMap<u64, (usize, usize)>,
    structure: Structure,
    headings: Headings,
}

/// SC002, SC009, SC010, SC013: per row, the indices of the first and last
/// token of its quote, when it stands exactly once where the row says.
fn locate_rows<'a>(
    document: &Document,
    text: &Text<'_>,
    layout: &Layout,
    path: &str,
    parsed: &[Row<'a>],
    items: &mut Vec<(Range<usize>, &'a str)>,
    findings: &mut Vec<Finding>,
) -> Vec<Option<(usize, usize)>> {
    let page_table = &layout.pages;
    let structure = match document.kind {
        Kind::Lines(_) => Some(&layout.structure),
        Kind::Paged | Kind::Model => None,
    };
    let mut unit_of_section: FixedMap<&str, usize> = FixedMap::default();
    let mut section_of_unit: FixedMap<usize, &str> = FixedMap::default();
    let mut triples: FixedSet<(&str, &str, Option<&str>)> = FixedSet::default();
    let mut located = Vec::with_capacity(parsed.len());
    for row in parsed {
        let mut reject = |code: &'static str, message: String| {
            findings.push(Finding::new(code, path, row.line, message));
        };
        let words: Vec<&str> = row.quote.split_whitespace().collect();
        if words.join(" ") != row.quote {
            reject(
                "SC009",
                "the quote is not whitespace-normalised".to_string(),
            );
        }
        let long = |word: &&str| word.chars().count() >= 12;
        if words.len() < 3 && !(words.len() == 1 && words.first().is_some_and(long)) {
            reject(
                "SC009",
                format!(
                    "a quote of {} tokens: three, or one of 12 characters",
                    words.len()
                ),
            );
        }
        if !triples.insert((row.loc, row.quote, row.item())) {
            reject(
                "SC010",
                "an earlier row has the same loc, quote and item".to_string(),
            );
        }
        let loc = rows::parse_loc(row.loc);
        let unit = match (loc, structure) {
            (Some(Loc::Page(page)), None) => match page_table.get(&page) {
                Some(&(first, last)) => Some(Unit {
                    tokens: text.tokens_of_lines(first, last),
                    lines: (first, last),
                }),
                None => {
                    reject("SC002", format!("the text has no page {page}"));
                    None
                }
            },
            (Some(Loc::Lines(opens, _)), Some(structure)) => {
                if *unit_of_section.entry(row.section).or_insert(opens) != opens {
                    reject(
                        "SC010",
                        format!("section `{}` is cited at two units", row.section),
                    );
                }
                if *section_of_unit.entry(opens).or_insert(row.section) != row.section {
                    reject(
                        "SC010",
                        format!("the unit at L{opens} is cited under two sections"),
                    );
                }
                match structure.unit_end(text, opens) {
                    Some(end) => Some(Unit {
                        tokens: text.tokens_of_lines(opens, end),
                        lines: (opens, end),
                    }),
                    None => {
                        reject("SC002", format!("line {opens} opens no unit"));
                        None
                    }
                }
            }
            (_, None) => {
                reject("SC002", format!("loc `{}` is not `p<N>`", row.loc));
                None
            }
            (_, Some(_)) => {
                reject("SC002", format!("loc `{}` is not `L<u>/L<q>`", row.loc));
                None
            }
        };
        let Some(unit) = unit else {
            located.push(None);
            continue;
        };
        let places = text.find(&words, unit.tokens.clone());
        let &[first] = places.as_slice() else {
            reject(
                "SC002",
                format!("the quote occurs {} times in its unit", places.len()),
            );
            located.push(None);
            continue;
        };
        // mutant-equivalent: (replace 0 with 1) `first` is a found token.
        let line = text.token(first).map_or(0, |token| token.line);
        let block = match (loc, structure) {
            (Some(Loc::Lines(_, quoted)), Some(structure)) => {
                if quoted != line {
                    reject(
                        "SC002",
                        format!("the quote begins on line {line}, not {quoted}"),
                    );
                    located.push(None);
                    continue;
                }
                let (from, to) = structure.block(text, unit.lines, line);
                text.tokens_of_lines(from, to)
            }
            _ => unit.tokens.clone(),
        };
        if let Some(item) = row.item() {
            items.push((block.clone(), item));
            let found = text
                .tokens()
                .get(block)
                .is_some_and(|tokens| tokens.iter().any(|token| same_item(token.text, item)));
            if !found {
                reject(
                    "SC013",
                    format!("item `{item}` is not a token of the quote's block"),
                );
            }
        }
        located.push(Some((first, first + words.len().saturating_sub(1))));
    }
    located
}

/// Whether the token is the item, "surrounding punctuation and backticks
/// ignored".
pub(crate) fn same_item(token: &str, item: &str) -> bool {
    fn bare(word: &str) -> &str {
        word.trim_matches(|c: char| c.is_ascii_punctuation())
    }
    token == item || (!bare(item).is_empty() && bare(token) == bare(item))
}

/// SC006, SC007 (the part that needs no test scan) and SC014.
fn status_rules(
    document: &Document,
    path: &str,
    row: &Row<'_>,
    closed: &[String],
    findings: &mut Vec<Finding>,
) {
    let mut reject = |code: &'static str, message: String| {
        findings.push(Finding::new(code, path, row.line, message));
    };
    match (row.status, row.phase) {
        (Status::Planned | Status::Deviation, None) => {
            reject("SC006", format!("`{}` without a phase", row.status.name()));
        }
        (Status::Planned, Some(phase)) if closed.iter().any(|c| c == phase) => {
            reject("SC006", format!("`planned` for the closed phase {phase}"));
        }
        (Status::NotApplicable, Some(phase)) => {
            reject(
                "SC007",
                format!("`not-applicable` with the phase {phase}, not `-`"),
            );
        }
        _ => {}
    }
    if (row.rw == Rw::Neither) != (row.status == Status::NotApplicable) {
        reject(
            "SC007",
            "`rw` is `-` exactly when the status is `not-applicable`".to_string(),
        );
    }
    // mutant-equivalent: not equivalent, but out of reach of the cap:
    // `check_tests::not_applicable_needs_a_reason_of_ten_characters` fails on `<=`, `==`, 0, 9 and
    // 11 (checked by hand, 2026-12-16), and the cheaper covering tests fill the 0.2 s of CPU a
    // mutant may spend (user's decision of 2026-12-11).
    if row.status == Status::NotApplicable && row.note.trim().chars().count() < 10 {
        reject(
            "SC007",
            "`not-applicable` without a reason of 10 characters".to_string(),
        );
    }
    if !document.kinds.is_empty() && row.status != Status::NotApplicable {
        match row.kind() {
            Some(kind) if document.kinds.iter().any(|k| k == kind) => {}
            Some(kind) => reject(
                "SC014",
                format!("`{kind}` is not a kind of `{}`", document.name),
            ),
            None => reject(
                "SC014",
                "the note does not begin `kind: <kind>;`".to_string(),
            ),
        }
    }
}

/// SC007 for a deviation: "without `test: <name>` naming an existing test
/// and an entry in `docs/deviations.md`".
fn deviation_rules(
    path: &str,
    row: &Row<'_>,
    named_test: bool,
    deviations: &str,
    findings: &mut Vec<Finding>,
) {
    let mut reject = |message: String| {
        findings.push(Finding::new("SC007", path, row.line, message));
    };
    match row.test() {
        None => reject("`deviation` without `test: <name>`".to_string()),
        Some(name) if !named_test => reject(format!(
            "`deviation` names the test `{name}`, which does not exist"
        )),
        Some(_) => {}
    }
    if !deviations.contains(&format!("`{}`", row.id)) {
        reject(format!("`deviation` without an entry in `{DEVIATIONS}`"));
    }
}

/// The lines a located quote spans, and their hash.
fn source_of(
    document: &Document,
    text: &Text<'_>,
    first: usize,
    last: usize,
) -> Result<Option<Source>, Error> {
    let (Some(from), Some(to)) = (text.token(first), text.token(last)) else {
        return Ok(None);
    };
    let lines: Vec<&str> = (from.line..=to.line).filter_map(|l| text.line(l)).collect();
    let digest = sha256::digest(lines.join("\n").as_bytes())
        .map_err(|_| Error::TooLong(document.text.clone()))?;
    Ok(Some(Source {
        path: document.text.clone(),
        first: from.line,
        last: to.line,
        hash: sha256::hex(&digest),
        own: document.own(),
    }))
}

/// One line of `unrowed.tsv`.
struct UnrowedRange {
    line: usize,
    document: String,
    first: usize,
    last: usize,
    class: String,
    reason: String,
    used: bool,
}

fn unrowed_ranges(
    tree: &dyn Tree,
    loaded: &[Loaded],
    findings: &mut Vec<Finding>,
) -> Result<Vec<UnrowedRange>, Error> {
    let Some(text) = tree.text(UNROWED)? else {
        return Ok(Vec::new());
    };
    if text.lines().next() != Some(UNROWED_HEADER) {
        findings.push(Finding::new(
            "SC001",
            UNROWED,
            1,
            "the header is not the file's",
        ));
    }
    let mut ranges = Vec::new();
    for row in tsv::rows(&text).into_iter().filter(|row| row.line > 1) {
        let mut reject = |code: &'static str, message: String| {
            findings.push(Finding::new(code, UNROWED, row.line, message));
        };
        let &[document, first, last, class, reason] = row.fields.as_slice() else {
            reject("SC001", format!("{} fields, not 5", row.fields.len()));
            continue;
        };
        let lines = registry::line_number(first)
            .zip(registry::line_number(last))
            // mutant-equivalent: not equivalent, but out of reach of the cap:
            // `check_tests::an_unrowed_line_is_well_formed` fails on `==` and on `>=` (checked by
            // hand, 2026-12-16), and the cheaper covering tests fill the 0.2 s of CPU a mutant may
            // spend (user's decision of 2026-12-11).
            .filter(|(first, last)| first <= last);
        let Some((first, last)) = lines else {
            reject(
                "SC001",
                format!("`{first}` to `{last}` is not a line range"),
            );
            continue;
        };
        match loaded.iter().find(|entry| entry.document.name == document) {
            None => {
                reject("SC001", format!("`{document}` is no registered document"));
                continue;
            }
            Some(entry) if entry.document.kind == Kind::Model => {
                reject(
                    "SC001",
                    format!("`{document}` is a model, which has no sentences"),
                );
                continue;
            }
            Some(_) => {}
        }
        if reason.trim().is_empty() {
            reject("SC001", "no reason".to_string());
        }
        if !CLASSES.contains(&class) {
            reject(
                "SC015",
                format!("`{class}` is not a class of text without a row"),
            );
        }
        ranges.push(UnrowedRange {
            line: row.line,
            document: document.to_string(),
            first,
            last,
            class: class.to_string(),
            reason: reason.to_string(),
            used: false,
        });
    }
    Ok(ranges)
}

/// What the accepted rows of one document quote.
struct Quoted<'a> {
    /// The first and last token of each found quote.
    spans: &'a [(usize, usize)],
    /// For each item row the tokens of its block, and the item.
    items: &'a [(Range<usize>, &'a str)],
}

/// SC015 and the list `uncovered` prints: the sentences in the claimed
/// ranges (for a paged document: on the pages its rows cite) that no row
/// quotes.
///
/// A sentence counts as quoted when a token of a row's quote stands in it,
/// or when it stands in the block of an item row and holds the item (3.3
/// rule 6: such a row is the row of that item), or when it stands in the
/// first cell of a table line and a row's quote stands in another cell of
/// that line (decided in step A6 of phase E0a: the first cell names what
/// the line is about). The plan's 2.6 says "when a
/// row's quote begins in it"; the rows are not written that way: the quote
/// of `RFC8259:9:6` begins with the last two words of the sentence before
/// the one it is the row of. Reported as a difference from the plan.
fn uncovered(
    document: &Document,
    text: &Text<'_>,
    layout: &Layout,
    quoted: &Quoted<'_>,
    ranges: &mut [UnrowedRange],
    checked: &mut Checked,
    findings: &mut Vec<Finding>,
) {
    let Quoted { spans, items } = *quoted;
    let Layout {
        pages: page_table,
        structure,
        headings,
    } = layout;
    let paged = document.kind == Kind::Paged;
    let cited: BTreeSet<usize> = spans
        .iter()
        .filter_map(|&(start, _)| text.token(start))
        .map(|token| token.line)
        .collect();
    // A paged document claims the pages the registry names (phase plan E1,
    // 3.3), and lists as information the other pages its rows cite.
    let on_claimed_page =
        |line: usize| page_of(page_table, line).is_some_and(|page| document.claims_page(page));
    let claimed = |line: usize| {
        if paged {
            on_claimed_page(line)
                || page_table.values().any(|&(first, last)| {
                    (first..=last).contains(&line) && cited.range(first..=last).next().is_some()
                })
        } else {
            document.claims_line(line)
        }
    };
    let cells = first_cells(text, structure, *headings);
    for sentence in sentences(text, structure, *headings) {
        let quotes = |from: usize, to: usize| {
            spans
                .iter()
                .any(|&(first, last)| first <= to && last >= from)
        };
        let at = cells.partition_point(|cell| cell.first.end <= sentence.first);
        let beside = cells.get(at).is_some_and(|cell| {
            cell.first.start <= sentence.first
                // mutant-equivalent: (replace < with <=) a sentence ends before a
                // `|` or after a `</td>`, and begins after a `<td`, so none ends
                // at the token that ends a first cell.
                && sentence.last < cell.first.end
                && cell.rest.start < cell.rest.end
                // mutant-equivalent: not equivalent, but out of reach of the cap:
                // `check_tests::the_other_cells_end_with_their_line` fails on `+`, `/` and 0
                // (checked by hand, 2026-12-16), and the cheaper covering tests fill the 0.2 s of
                // CPU a mutant may spend (user's decision of 2026-12-11).
                && quotes(cell.rest.start, cell.rest.end - 1)
        });
        let quoted = beside || quotes(sentence.first, sentence.last);
        let itemised = items.iter().any(|(block, item)| {
            block.start <= sentence.first
                && sentence.last < block.end
                && (sentence.first..=sentence.last).any(|at| {
                    text.token(at)
                        .is_some_and(|token| same_item(token.text, item))
                })
        });
        if quoted || itemised || !claimed(sentence.line) {
            continue;
        }
        let range = ranges.iter_mut().find(|range| {
            range.document == document.name && (range.first..=range.last).contains(&sentence.line)
        });
        let words: Vec<&str> = text
            .tokens()
            .get(sentence.first..=sentence.last)
            .unwrap_or(&[])
            .iter()
            .map(|token| token.text)
            .collect();
        let mut shown: String = words.join(" ");
        if shown.chars().count() > 80 {
            shown = shown.chars().take(77).collect::<String>() + "...";
        }
        let information = paged && !on_claimed_page(sentence.line);
        let class = range.map(|range| {
            range.used = true;
            // Phase plan E1, 3.5: a running head states no behaviour.
            if range.class == "running-head" && words.iter().any(|word| modal(word)) {
                findings.push(Finding::new(
                    "SC015",
                    UNROWED,
                    range.line,
                    format!("a `running-head` range holds a sentence with a modal verb: {shown}"),
                ));
            }
            range.class.clone()
        });
        if class.is_none() && !information {
            findings.push(Finding::new(
                "SC015",
                &document.text,
                sentence.line,
                format!(
                    "no row quotes this sentence and no range of `{UNROWED}` holds it: {shown}"
                ),
            ));
        }
        checked.unrowed.push(Unrowed {
            document: document.name.clone(),
            path: document.text.clone(),
            line: sentence.line,
            class,
            information,
            text: shown,
        });
    }
}

/// SC018: the pages that rows of a paged document cite and the registry
/// names neither under `claims` nor under `partly:`. Nobody would be told of
/// the sentences there that have no row, because `uncovered` only lists
/// them. And the pages under `partly:` that no row cites.
fn unnamed_pages(
    document: &Document,
    path: &str,
    pages: &BTreeMap<u64, (usize, usize)>,
    parsed: &[Row<'_>],
    unrowed: &[Unrowed],
    findings: &mut Vec<Finding>,
) {
    // Of each cited page the line of its first row and the number of them.
    let mut cited: BTreeMap<u64, (usize, usize)> = BTreeMap::new();
    for row in parsed {
        if let Some(Loc::Page(page)) = rows::parse_loc(row.loc) {
            cited.entry(page).or_insert((row.line, 0)).1 += 1;
        }
    }
    // A page that the text does not have is SC002.
    for (page, (line, count)) in &cited {
        let Some((first, last)) = pages.get(page) else {
            continue;
        };
        if document.names_page(*page) {
            continue;
        }
        let left = unrowed
            .iter()
            .filter(|unrowed| unrowed.document == document.name && unrowed.class.is_none())
            .filter(|unrowed| (first..=last).contains(&&unrowed.line))
            .count();
        findings.push(Finding::new(
            "SC018",
            path,
            *line,
            format!(
                "`{}` does not name p{page}, which {count} of its rows cite, under `claims` or \
                 `partly`; {left} sentences there have no row",
                document.name
            ),
        ));
    }
    for &(first, last) in &document.partly {
        // At most one page more than there are cited ones is looked at.
        if let Some(page) = (first..=last).find(|page| !cited.contains_key(page)) {
            findings.push(Finding::new(
                "SC018",
                registry::PATH,
                document.line,
                format!(
                    "`partly` names p{page}, which no row of `{}` cites",
                    document.name
                ),
            ));
        }
    }
}

/// The page a line stands on; `None` for a marker line or a line before
/// the first marker.
pub(crate) fn page_of(pages: &BTreeMap<u64, (usize, usize)>, line: usize) -> Option<u64> {
    pages
        .iter()
        .find(|(_, (first, last))| (*first..=*last).contains(&line))
        .map(|(&page, _)| page)
}

/// Whether a token is a modal verb of a requirement: `must`, `shall`,
/// `should` or `may`, in any case, without the punctuation around it.
fn modal(token: &str) -> bool {
    let word = token.trim_matches(|c: char| !c.is_alphanumeric());
    ["must", "shall", "should", "may"]
        .iter()
        .any(|modal| word.eq_ignore_ascii_case(modal))
}

/// The pages and the section that the reason of a paged `unrowed.tsv` line
/// begins with (phase plan E1, 3.5, "Reason format"): `p<N>` or
/// `p<N>-p<M>` with N < M, then optionally a space and a section without
/// a space, then `:`.
fn reason_pages(reason: &str) -> Option<(u64, u64, Option<&str>)> {
    let (head, _) = reason.split_once(':')?;
    let (pages, section) = match head.split_once(' ') {
        Some((pages, section)) if !section.is_empty() && !section.contains(' ') => {
            (pages, Some(section))
        }
        Some(_) => return None,
        None => (head, None),
    };
    let page =
        |word: &str| registry::number(word.strip_prefix('p')?).and_then(|n| u64::try_from(n).ok());
    match pages.split_once('-') {
        Some((first, last)) => {
            let (first, last) = (page(first)?, page(last)?);
            (first < last).then_some((first, last, section))
        }
        None => Some((page(pages)?, page(pages)?, section)),
    }
}

/// Whether two sections are equal or one lies inside the other, compared by
/// whole dot-separated components (`7.6.1.2` lies inside `7.6.1`, `7.6.10`
/// does not).
fn nested(one: &str, other: &str) -> bool {
    let inside = |inner: &str, outer: &str| {
        let mut parts = inner.split('.');
        outer.split('.').all(|part| parts.next() == Some(part))
    };
    inside(one, other) || inside(other, one)
}

/// SC001 and SC015 on the reasons and classes of the `unrowed.tsv` lines of
/// one document (phase plan E1, 3.5).
fn range_rules(
    document: &Document,
    pages: &BTreeMap<u64, (usize, usize)>,
    ranges: &[UnrowedRange],
    findings: &mut Vec<Finding>,
) {
    let paged = document.kind == Kind::Paged;
    for range in ranges
        .iter()
        .filter(|range| range.document == document.name)
    {
        let mut reject = |code: &'static str, message: String| {
            findings.push(Finding::new(code, UNROWED, range.line, message));
        };
        let mut section = None;
        if paged && !range.reason.trim().is_empty() {
            match reason_pages(&range.reason) {
                None => reject(
                    "SC001",
                    "the reason does not begin `p<N>` or `p<N>-p<M>`, an optional section, and `:`"
                        .to_string(),
                ),
                Some((first, last, named)) => {
                    section = named;
                    let (on_first, on_last) =
                        (page_of(pages, range.first), page_of(pages, range.last));
                    if on_first != Some(first) || on_last != Some(last) {
                        reject(
                            "SC015",
                            format!(
                                "the reason names p{first} to p{last}, but L{} to L{} stand on {} to {}",
                                range.first,
                                range.last,
                                on_first.map_or("no page".to_string(), |p| format!("p{p}")),
                                on_last.map_or("no page".to_string(), |p| format!("p{p}")),
                            ),
                        );
                    }
                }
            }
        }
        if range.class != "other-section" {
            continue;
        }
        let problem = if !paged {
            Some("a line document claims lines, not sections".to_string())
        } else if document.sections.is_empty() {
            Some(format!("`{}` has no option `sections:`", document.name))
        } else if let Some(section) = section {
            document
                .sections
                .iter()
                .find(|claimed| nested(claimed, section))
                .map(|claimed| format!("`{section}` meets the claimed section `{claimed}`"))
        } else {
            Some("the reason names no section".to_string())
        };
        if let Some(problem) = problem {
            reject("SC015", format!("claimed section: {problem}"));
        }
    }
}

/// SC002 for a row of a model that does not quote the line it cites: its
/// loc is `<set>/<object>.tsv:<line>`, a file of the model's directory, the
/// object is the ID's, the line's first field is the ID's key, and the quote
/// is the line with each tab written `\t` (phase plan E1, section 8, "Order
/// of S1 and S2").
fn model_rows(
    tree: &dyn Tree,
    document: &Document,
    path: &str,
    parsed: &[Row<'_>],
    findings: &mut Vec<Finding>,
) -> Result<(), Error> {
    let mut files: BTreeMap<&str, Option<String>> = BTreeMap::new();
    for row in parsed {
        let cited = row.loc.rsplit_once(':').and_then(|(file, line)| {
            let (set, name) = file.split_once('/')?;
            let plain = |part: &str| !part.is_empty() && part != "." && part != "..";
            let object = name.strip_suffix(".tsv")?;
            (plain(set) && plain(object) && !object.contains('/')).then_some((
                file,
                object,
                registry::number(line)?,
            ))
        });
        let Some((file, object, number)) = cited else {
            findings.push(Finding::new(
                "SC002",
                path,
                row.line,
                format!("loc `{}` is not `<set>/<object>.tsv:<line>`", row.loc),
            ));
            continue;
        };
        if !files.contains_key(file) {
            files.insert(file, tree.text(&format!("{}/{file}", document.text))?);
        }
        // Neither the document's name nor the object holds a colon; the key
        // may (`AAPL:Keywords`).
        let key = row
            .id
            .splitn(3, ':')
            .nth(2)
            .and_then(|key| key.split('@').next())
            .unwrap_or_default();
        let line = files
            .get(file)
            .and_then(Option::as_deref)
            .and_then(|text| text.lines().nth(number - 1));
        let problem = match line {
            _ if object != row.section => Some(format!(
                "the ID names `{}`, the loc `{object}`",
                row.section
            )),
            None => Some(format!("`{file}` has no line {number}")),
            Some(line) if line.split('\t').next() != Some(key) => {
                Some(format!("line {number} of `{file}` is not the key `{key}`"))
            }
            Some(line) if line.replace('\t', "\\t") != row.quote => {
                Some(format!("the quote is not line {number} of `{file}`"))
            }
            Some(_) => None,
        };
        if let Some(problem) = problem {
            findings.push(Finding::new("SC002", path, row.line, problem));
        }
    }
    Ok(())
}

/// SC011: the rows of a generated document "missing, stale or hand-edited
/// (differ from `arlington-gen rows` except in status, phase, note)".
fn generated_rows(
    document: &Document,
    path: &str,
    committed: Option<&str>,
    generated: &str,
    findings: &mut Vec<Finding>,
) {
    let key = |fields: &[&str]| -> Option<(String, String)> {
        let id = fields.first()?;
        // mutant-equivalent: (replace 1 with 0) field 0 is the ID, the key.
        Some((id.to_string(), fields.get(1..4)?.join("\t")))
    };
    let table = |text: &str| -> BTreeMap<String, (usize, String)> {
        tsv::rows(text)
            .iter()
            .filter(|row| row.line > 1)
            .filter_map(|row| key(&row.fields).map(|(id, rest)| (id, (row.line, rest))))
            .collect()
    };
    let have = table(committed.unwrap_or(""));
    let want = table(generated);
    for (id, (_, fields)) in &want {
        match have.get(id) {
            None => findings.push(Finding::new(
                "SC011",
                path,
                1,
                format!("generated row `{id}` of `{}` is missing", document.name),
            )),
            Some((line, other)) if other != fields => findings.push(Finding::new(
                "SC011",
                path,
                *line,
                format!("row `{id}` differs from the generated one in loc, quote or versions"),
            )),
            Some(_) => {}
        }
    }
    for (id, (line, _)) in &have {
        if !want.contains_key(id) {
            findings.push(Finding::new(
                "SC011",
                path,
                *line,
                format!("row `{id}` is stale: the generator does not write it"),
            ));
        }
    }
}

/// SC003, SC004, SC005, SC016, SC017, and which rows a test carries.
fn tag_rules(scan: &Scan, checked: &mut Checked, findings: &mut Vec<Finding>) {
    let index: FixedMap<String, usize> = checked
        .rows
        .iter()
        .enumerate()
        .map(|(at, row)| (row.id.clone(), at))
        .collect();
    // SC004, and SC003 for range tags, once per tag line.
    for tag in &scan.tags {
        let mut reject = |code: &'static str, message: String| {
            findings.push(Finding::new(code, &tag.file, tag.line, message));
        };
        let data = scan
            .data
            .iter()
            .find(|(file, _)| file == &tag.file)
            .map(|(_, ids)| ids);
        for word in &tag.words {
            match word {
                Word::Id(id) if index.contains_key(id) => {}
                Word::Id(id) => reject("SC004", format!("the tag names the unknown ID `{id}`")),
                Word::Bad(word) if matches!(word.as_str(), "reader" | "writer") => {
                    reject("SC004", format!("`{word}` follows no ID, or a half"));
                }
                Word::Bad(word) => reject("SC004", format!("`{word}` is not a range tag")),
                Word::Range {
                    prefix,
                    first,
                    last,
                } => {
                    if too_long(*first, *last) {
                        reject(
                            "SC004",
                            format!("the range tag names more than {MAX_RANGE} IDs"),
                        );
                        continue;
                    }
                    let missing = ids_of(word)
                        .find(|id| !index.contains_key(id))
                        .or_else(|| (first > last).then(|| format!("{prefix}:{first}")));
                    if let Some(id) = missing {
                        reject(
                            "SC004",
                            format!("the range tag names `{id}`, which does not exist"),
                        );
                        continue;
                    }
                    for id in ids_of(word) {
                        if !data.is_some_and(|ids| ids.contains(&id)) {
                            reject(
                                "SC003",
                                format!(
                                    "`{id}` of the range tag has no line in the test's data file"
                                ),
                            );
                        }
                    }
                }
            }
        }
    }
    // SC017: IDs continued onto a comment line that is no tag are lost.
    for tag in &scan.tags {
        for &line in &tag.continued {
            findings.push(Finding::new(
                "SC017",
                &tag.file,
                line,
                "the line holds only row IDs and is no tag: begin it with `// spec:`",
            ));
        }
    }
    // 3.3 rule 8: a physical page cited under the tag is the page of one of
    // the tag's rows.
    for tag in scan.tags.iter().filter(|tag| !tag.cited.is_empty()) {
        let mut pages: BTreeSet<u64> = BTreeSet::new();
        let mut known = true;
        for word in &tag.words {
            for id in ids_of(word) {
                let row = index.get(&id).and_then(|&at| checked.rows.get(at));
                known &= row.is_some();
                pages.extend(row.and_then(|row| row.page));
            }
        }
        // An unknown ID is a finding already, and its page is not known.
        if pages.is_empty() || !known {
            continue;
        }
        for &(first, last) in &tag.cited {
            if pages.range(first..=last.max(first)).next().is_none() {
                findings.push(Finding::new(
                    "SC004",
                    &tag.file,
                    tag.line,
                    format!("the citation gives PDF page {first}, where no row of the tag stands"),
                ));
            }
        }
    }
    for test in &scan.tests {
        let tags: Vec<&tags::Tag> = test
            .tags
            .iter()
            .filter_map(|&at| scan.tags.get(at))
            .collect();
        if !tags.iter().any(|tag| tag.valid) {
            findings.push(Finding::new(
                "SC005",
                &test.file,
                test.line,
                format!(
                    "`{}` has neither IDs nor `// spec: none - <source>`",
                    test.name
                ),
            ));
            continue;
        }
        if tags.iter().all(|tag| tag.none) {
            *checked.none.entry(crate_of(&test.file)).or_default() += 1;
        }
        // The rows this test carries, each once.
        let mut carried: BTreeSet<usize> = BTreeSet::new();
        for tag in tags.iter().filter(|tag| test.runs || tag.tier) {
            for (at, word) in tag.words.iter().enumerate() {
                let half = tag.halves.get(at).copied().flatten();
                for &row_at in ids_of(word).filter_map(|id| index.get(&id)) {
                    carried.insert(row_at);
                    let Some(row) = checked.rows.get_mut(row_at) else {
                        continue;
                    };
                    // A plain tag is the reader half, except of a `w` row.
                    match half {
                        Some(Half::Writer) => row.writer = true,
                        Some(Half::Reader) => row.reader = true,
                        None if row.rw == Rw::Writer => row.writer = true,
                        None => row.reader = true,
                    }
                }
            }
        }
        for at in carried {
            if let Some(row) = checked.rows.get_mut(at) {
                row.tests += 1;
            }
        }
    }
    for row in &checked.rows {
        if row.status == Status::Tested && row.tests == 0 && !row.replaced {
            findings.push(Finding::new(
                "SC003",
                &row.file,
                row.line,
                format!(
                    "`{}` is `tested` and no tagged test that runs in the commit tier carries it",
                    row.id
                ),
            ));
        }
        // SC016 (phase plan E1, 6.13); a row without any test is SC003.
        let deferred = row
            .writer_phase
            .as_ref()
            .is_some_and(|phase| !checked.closed.contains(phase));
        let missing = match (row.reader, row.writer || deferred) {
            (true, true) => continue,
            (false, _) => "reader half",
            (true, false) => "writer half",
        };
        if row.rw == Rw::Both && row.status == Status::Tested && row.tests > 0 {
            findings.push(Finding::new(
                "SC016",
                &row.file,
                row.line,
                format!(
                    "`{}` is `rw` and `tested`, and no test carries its {missing}",
                    row.id
                ),
            ));
        }
    }
}

/// The most numbers a range tag may name: a tag cannot make the tool
/// count without end.
// mutant-equivalent: not equivalent, but out of reach of the cap:
// `check_tests::a_range_of_100000_ids_is_checked_id_by_id`,
// `check_tests::a_tag_names_known_ids_and_bounded_ranges` and
// `check_tests::an_overlong_range_names_no_row` fail on 99999 (checked by
// hand, 2026-12-15); each runs the whole check, and the cheaper covering
// tests fill the 0.2 s of CPU a mutant may spend (user's decision of
// 2026-12-11).
const MAX_RANGE: usize = 100_000;

/// Whether the range `first..=last` holds more than [`MAX_RANGE`]
/// numbers. `nth` of a range of integers is computed, not counted.
fn too_long(first: usize, last: usize) -> bool {
    (first..=last).nth(MAX_RANGE).is_some()
}

/// The IDs a word of a tag names, one at a time: none of a range tag that
/// is [`too_long`].
fn ids_of(word: &Word) -> impl Iterator<Item = String> + '_ {
    let (id, range) = match word {
        Word::Id(id) => (Some(id.clone()), None),
        Word::Range {
            prefix,
            first,
            last,
            // mutant-equivalent: not equivalent, but out of reach of the cap:
            // `check_tests::a_range_of_100000_ids_is_checked_id_by_id` fails on
            // `false`, `check_tests::an_overlong_range_names_no_row` on `true`
            // and on deleting `!` (checked by hand, 2026-12-15); the cheaper
            // covering tests fill the 0.2 s of CPU a mutant may spend.
        } if !too_long(*first, *last) => (None, Some((prefix, *first..=*last))),
        Word::Range { .. } | Word::Bad(_) => (None, None),
    };
    let numbered = range
        .into_iter()
        .flat_map(|(prefix, numbers)| numbers.map(move |n| format!("{prefix}:{n}")));
    id.into_iter().chain(numbered)
}

/// The crate directory of a source file: the path before `src`, `tests`,
/// `benches`, `fuzz` or `examples`.
pub(crate) fn crate_of(file: &str) -> String {
    let parts: Vec<&str> = file.split('/').collect();
    let end = parts
        .iter()
        .position(|part| ["src", "tests", "benches", "fuzz", "examples"].contains(part))
        .unwrap_or(parts.len().saturating_sub(1));
    parts.get(..end).unwrap_or(&[]).join("/")
}

/// A row replaces a row (rules, "Requirement list": "Errata rows replace
/// the text they correct"): the ID after `replaces:` is that of another
/// row. Reported as SC001, a malformed row; the plan has no code of its own
/// for it.
fn replacement_rules(checked: &Checked, findings: &mut Vec<Finding>) {
    let ids: FixedSet<&str> = checked.rows.iter().map(|row| row.id.as_str()).collect();
    for row in &checked.rows {
        let message = match row.replaces.as_deref() {
            None => continue,
            Some("") => "`replaces:` without an ID".to_string(),
            Some(id) if id == row.id => {
                "the note names the row itself as the row it replaces".to_string()
            }
            Some(id) if !ids.contains(id) => {
                format!("the note names `{id}` as the row it replaces, which does not exist")
            }
            Some(_) => continue,
        };
        findings.push(Finding::new("SC001", &row.file, row.line, message));
    }
}

/// Rules, "IDs": "IDs never change once tests refer to them." An ID that
/// the record of a closed phase holds and no row has now is a finding, at
/// the line of the record. Reported as SC001; the plan has no code of its
/// own for it.
fn vanished_ids(
    tree: &dyn Tree,
    checked: &Checked,
    findings: &mut Vec<Finding>,
) -> Result<(), Error> {
    let ids: FixedSet<&str> = checked.rows.iter().map(|row| row.id.as_str()).collect();
    for phase in &checked.closed {
        let path = closed_path(phase);
        let Some(recorded) = tree.text(&path)? else {
            continue;
        };
        for row in tsv::rows(&recorded).iter().filter(|row| row.line > 1) {
            let Some(id) = row.fields.first().filter(|id| !ids.contains(*id)) else {
                continue;
            };
            findings.push(Finding::new(
                "SC001",
                &path,
                row.line,
                format!(
                    "`{id}` was a row when {phase} was closed and is none now: IDs never change"
                ),
            ));
        }
    }
    Ok(())
}

/// The hashes recorded when a phase was closed: `id`, `sha256`.
pub fn closed_path(phase: &str) -> String {
    format!("spec-coverage/closed/{phase}.tsv")
}

/// SC008, second half: "every row of those two documents whose source line
/// differs from the hash recorded when the last phase was closed".
fn changed_rows(tree: &dyn Tree, checked: &mut Checked) -> Result<(), Error> {
    let Some(phase) = checked.closed.last() else {
        return Ok(());
    };
    let Some(recorded) = tree.text(&closed_path(phase))? else {
        return Ok(());
    };
    let hashes: FixedMap<&str, &str> = tsv::rows(&recorded)
        .iter()
        .filter_map(|row| Some((*row.fields.first()?, *row.fields.get(1)?)))
        .collect();
    for row in &checked.rows {
        let Some(source) = row.source.as_ref().filter(|source| source.own) else {
            continue;
        };
        if hashes
            .get(row.id.as_str())
            .is_some_and(|&hash| hash != source.hash)
        {
            checked.changed.push(format!(
                "{} {}:{} ({}:{})",
                row.id, row.file, row.line, source.path, source.first
            ));
        }
    }
    Ok(())
}
