//! Requirement rows, `spec-coverage/<document>.tsv`. Phase plan E0, 3.3:
//! "Row columns, tab-separated with a header: `id`, `loc`, `quote`,
//! `versions`, `status`, `phase`, `note`." Phase plan E1, 6.13: "Every row
//! file gets an eighth column `rw`, after `note`."

use std::collections::{BTreeMap, BTreeSet};

use testkit::tsv;

use crate::Finding;
use crate::registry::{line_number, number};

/// The header line of a row file.
pub const HEADER: &str = "id\tloc\tquote\tversions\tstatus\tphase\tnote\trw";

/// The status of a row (rules, "Statuses"), in the order `report` lists
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// A test that carries the row's ID exists.
    Tested,
    /// The test is due in the row's phase.
    Planned,
    /// No program could have or lack the behaviour.
    NotApplicable,
    /// We follow real files, Acrobat or a decision of the user instead.
    Deviation,
}

impl Status {
    /// The status as the row files write it.
    pub fn name(self) -> &'static str {
        match self {
            Status::Tested => "tested",
            Status::Planned => "planned",
            Status::NotApplicable => "not-applicable",
            Status::Deviation => "deviation",
        }
    }
}

/// Which halves of a program a row is about (phase plan E1, 6.13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rw {
    /// `r`: what a reader does.
    Reader,
    /// `w`: what a writer emits.
    Writer,
    /// `rw`: file content, tested on both sides.
    Both,
    /// `-`: neither; exactly the `not-applicable` rows.
    Neither,
}

impl Rw {
    /// Reads the column.
    pub fn parse(value: &str) -> Option<Rw> {
        match value {
            "r" => Some(Rw::Reader),
            "w" => Some(Rw::Writer),
            "rw" => Some(Rw::Both),
            "-" => Some(Rw::Neither),
            _ => None,
        }
    }
}

/// Where a row says its quote stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loc {
    /// `p<N>`: the physical page N.
    Page(u64),
    /// `L<u>/L<q>`: the unit that line `u` opens, the quote beginning on
    /// line `q`.
    Lines(usize, usize),
}

/// One row of a row file, borrowed from the file's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row<'a> {
    /// The line of the row file it stands on.
    pub line: usize,
    /// The ID, `<doc>:<section>:<n>`, or for a model `<doc>:<object>:<key>`.
    pub id: &'a str,
    /// The section part of the ID; for a model the object.
    pub section: &'a str,
    /// The number part of the ID; 0 for a model.
    pub number: usize,
    /// The `loc` column as written.
    pub loc: &'a str,
    /// The quote.
    pub quote: &'a str,
    /// The status.
    pub status: Status,
    /// The phase, or `None` for `-`.
    pub phase: Option<&'a str>,
    /// The note.
    pub note: &'a str,
    /// The `rw` column.
    pub rw: Rw,
}

impl<'a> Row<'a> {
    /// The item the row is of its quote (3.3 rule 6): the X of a note that
    /// begins `item: X`, X ending at the first `;` or with the note; where
    /// the document declares kinds, the kind stands before it.
    pub fn item(&self) -> Option<&'a str> {
        let note = if self.kind().is_some() {
            self.note
                .split_once(';')
                .map_or("", |(_, rest)| rest.trim_start())
        } else {
            self.note
        };
        let rest = note.strip_prefix("item: ")?;
        Some(rest.split_once(';').map_or(rest, |(item, _)| item).trim())
    }

    /// The kind the note begins with: the K of `kind: K`, K ending at the
    /// first `;` or with the note.
    pub fn kind(&self) -> Option<&'a str> {
        let rest = self.note.strip_prefix("kind: ")?;
        Some(rest.split_once(';').map_or(rest, |(kind, _)| kind))
    }

    /// The test a deviation names: the word after `test: ` in the note.
    pub fn test(&self) -> Option<&'a str> {
        let rest = self.note.split_once("test: ")?.1;
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        rest.get(..end).filter(|name| !name.is_empty())
    }

    /// The phase that owes the writer half: the word after `writer:` in the
    /// clause of the note that begins with it, clauses being divided by `;`,
    /// when that word (without a trailing comma) is a phase ([`is_phase`]:
    /// `E3`, `E0a`, `A1`). Prose such as `writer: never emits it` names no
    /// phase.
    pub fn writer_phase(&self) -> Option<&'a str> {
        self.note
            .split(';')
            .find_map(|clause| clause.trim().strip_prefix("writer:"))
            .and_then(|rest| rest.split_whitespace().next())
            .map(|word| word.strip_suffix(',').unwrap_or(word))
            .filter(|word| is_phase(word))
    }
}

/// The ID a note names as the row its row replaces: what follows
/// `replaces:` in the clause that begins with it, clauses being divided by
/// `;`. `Some("")` when the clause names nothing.
pub fn replaces(note: &str) -> Option<&str> {
    note.split(';')
        .find_map(|clause| clause.trim().strip_prefix("replaces:"))
        .map(str::trim)
}

/// Reads `loc`: `p<N>` or `L<u>/L<q>`, numbers without leading zeros.
pub fn parse_loc(loc: &str) -> Option<Loc> {
    if let Some(page) = loc.strip_prefix('p') {
        return number(page)
            .and_then(|n| u64::try_from(n).ok())
            .map(Loc::Page);
    }
    let (unit, quoted) = loc.split_once('/')?;
    Some(Loc::Lines(line_number(unit)?, line_number(quoted)?))
}

/// Whether `phase` has the form of a phase name: `E` or `A`, a number, and
/// for a part of a phase one lower-case letter (`E0a`, `E12`, `A1`).
pub fn is_phase(phase: &str) -> bool {
    let Some(rest) = phase.strip_prefix(['E', 'A']) else {
        return false;
    };
    let digits = rest.trim_end_matches(|c: char| c.is_ascii_lowercase());
    rest.len() - digits.len() <= 1 && (digits == "0" || number(digits).is_some())
}

/// Reads the row file of the document `document` at `path`. Every line that
/// is not a well-formed row is reported as SC001 and left out: a wrong field
/// count, an ID of another form than `<document>:<section>:<n>` (when
/// `numbered`; otherwise `<document>:<object>:<key>`, a model's form, whose
/// rows carry the number 0 and no sequence), a second
/// row with an ID, a number whose predecessor in the section is missing, an
/// unknown status, a phase that is neither a phase name nor `-`.
pub fn parse<'a>(
    document: &str,
    path: &str,
    text: &'a str,
    numbered: bool,
    findings: &mut Vec<Finding>,
) -> Vec<Row<'a>> {
    let mut reject = |line: usize, message: String| {
        findings.push(Finding::new("SC001", path, line, message));
    };
    if text.lines().next() != Some(HEADER) {
        reject(
            1,
            "the header is not `id loc quote versions status phase note rw`".to_string(),
        );
    }
    if !text.is_empty() && !text.ends_with('\n') {
        reject(
            text.lines().count(),
            "the last line has no line feed".to_string(),
        );
    }
    let mut rows: Vec<Row<'a>> = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for line in tsv::rows(text).into_iter().filter(|row| row.line > 1) {
        let &[id, loc, quote, _versions, status, phase, note, rw] = line.fields.as_slice() else {
            reject(line.line, format!("{} fields, not 8", line.fields.len()));
            continue;
        };
        let Some(rw) = Rw::parse(rw) else {
            reject(line.line, format!("`{rw}` is none of `r`, `w`, `rw`, `-`"));
            continue;
        };
        let rest = id
            .strip_prefix(document)
            .and_then(|rest| rest.strip_prefix(':'));
        let plain = |part: &&str| !part.is_empty() && !part.contains(char::is_whitespace);
        let parts = if numbered {
            rest.and_then(|rest| rest.rsplit_once(':'))
                .filter(|(section, _)| plain(section))
                .and_then(|(section, n)| Some((section, number(n)?)))
        } else {
            rest.and_then(|rest| rest.split_once(':'))
                .filter(|(object, key)| plain(object) && plain(key))
                .filter(|(_, key)| key.split('@').next().is_some_and(|key| !key.is_empty()))
                .map(|(object, _)| (object, 0))
        };
        let Some((section, number)) = parts else {
            let form = if numbered {
                "<section>:<n>"
            } else {
                "<object>:<key>"
            };
            reject(line.line, format!("ID `{id}` is not `{document}:{form}`"));
            continue;
        };
        let status = match status {
            "tested" => Status::Tested,
            "planned" => Status::Planned,
            "not-applicable" => Status::NotApplicable,
            "deviation" => Status::Deviation,
            _ => {
                reject(line.line, format!("`{status}` is not a status"));
                continue;
            }
        };
        if phase != "-" && !is_phase(phase) {
            reject(line.line, format!("`{phase}` is neither a phase nor `-`"));
            continue;
        }
        if !seen.insert(id) {
            reject(
                line.line,
                format!("ID `{id}` stands on an earlier line too"),
            );
            continue;
        }
        rows.push(Row {
            line: line.line,
            id,
            section,
            number,
            loc,
            quote,
            status,
            phase: (phase != "-").then_some(phase),
            note,
            rw,
        });
    }
    // "n running 1, 2, … per section without gaps".
    let mut numbers: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    for row in &rows {
        numbers.entry(row.section).or_default().insert(row.number);
    }
    for row in rows.iter().filter(|_| numbered) {
        let present = |n: usize| numbers.get(row.section).is_some_and(|set| set.contains(&n));
        if row.number > 1 && !present(row.number - 1) {
            findings.push(Finding::new(
                "SC001",
                path,
                row.line,
                format!(
                    "ID `{}` is out of sequence: `{}:{}:{}` does not exist",
                    row.id,
                    document,
                    row.section,
                    row.number - 1
                ),
            ));
        }
    }
    rows
}
