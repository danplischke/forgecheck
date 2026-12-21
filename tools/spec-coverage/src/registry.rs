//! The registry of documents, `spec-coverage/documents.tsv`. Phase plan E0,
//! 3.1.
//!
//! Columns, tab-separated with a header:
//!
//! | Column | Content |
//! |---|---|
//! | `name` | the document's name; rows are in `spec-coverage/<name>.tsv` and their IDs begin `<name>:` |
//! | `kind` | `paged`, `lines`, or `model` (a directory of TSV files, E1 section 8) |
//! | `text` | the path of the text the quotes are checked against; for a model the directory |
//! | `sha256` | the SHA-256 of that text, or `-` for a document of the project itself and for a model, which `specs/README.md` pins by commit |
//! | `source` | the value of the `path` column of its row in `specs/SOURCES.tsv`, or `-` (allowed for a model) |
//! | `readme` | a word that a line of `specs/README.md` must contain, or `-` |
//! | `claims` | for a line document the claimed line ranges, `L<a>-L<b>`; for a paged one the claimed pages, `p<a>` or `p<a>-p<b>` (phase plan E1, 3.3); separated by commas, or `-` (always for a model) |
//! | `options` | `-`, or `key: value` pairs separated by `; `: `kinds`, `headings`, `printed`, `sections` (the sections a paged document claims, separated by commas; E1, 3.5), and `partly` (the pages of a paged document, in the form of its claims, from which only single rules are taken: `uncovered` lists what they leave, and it is no finding; E0, 2.6, SC018) |

use testkit::tsv;

use crate::Finding;
use crate::text::Headings;

/// The path of the registry.
pub const PATH: &str = "spec-coverage/documents.tsv";

/// The header line of the registry.
pub const HEADER: &str = "name\tkind\ttext\tsha256\tsource\treadme\tclaims\toptions";

/// How a document is located.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// By the physical page of a PDF (3.3 rule 2).
    Paged,
    /// By lines (3.3 rule 3), with headings in the given form.
    Lines(Headings),
    /// A directory of TSV files, such as the Arlington model: a row quotes
    /// one line of one file (phase plan E1, section 8, "Order of S1 and
    /// S2").
    Model,
}

/// One registered document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    /// The line of the registry it stands on.
    pub line: usize,
    /// Its name.
    pub name: String,
    /// How it is located.
    pub kind: Kind,
    /// The path of its text.
    pub text: String,
    /// The SHA-256 the text must have, in lower-case hexadecimal.
    pub sha256: Option<String>,
    /// The path that `specs/SOURCES.tsv` lists it under.
    pub source: Option<String>,
    /// The word a line of `specs/README.md` names it by.
    pub readme: Option<String>,
    /// The claimed line ranges, each first and last line.
    pub claims: Vec<(usize, usize)>,
    /// The claimed page ranges of a paged document, each first and last
    /// page; empty when it claims only the pages its rows cite.
    pub pages: Vec<(u64, u64)>,
    /// The page ranges of a paged document from which only single rules are
    /// taken (`partly:`).
    pub partly: Vec<(u64, u64)>,
    /// The sections a paged document claims (`sections:`).
    pub sections: Vec<String>,
    /// The kinds a row's note must name; empty when the document declares
    /// none.
    pub kinds: Vec<String>,
    /// Printed page = physical page + this, as recorded for citations (3.3
    /// rule 8).
    pub printed: Option<i64>,
}

impl Document {
    /// The path of the document's row file.
    pub fn rows_path(&self) -> String {
        format!("spec-coverage/{}.tsv", self.name)
    }

    /// Whether the document is one of the project's own, which carries no
    /// hash and needs no entry in `specs/` (SC008, SC012).
    pub fn own(&self) -> bool {
        self.sha256.is_none() && self.kind != Kind::Model
    }

    /// Whether `line` lies in a claimed range.
    pub fn claims_line(&self, line: usize) -> bool {
        self.claims
            .iter()
            .any(|&(first, last)| (first..=last).contains(&line))
    }

    /// Whether `page` lies in a claimed page range.
    pub fn claims_page(&self, page: u64) -> bool {
        in_ranges(&self.pages, page)
    }

    /// Whether the registry names `page`: claimed, or under `partly:`.
    pub fn names_page(&self, page: u64) -> bool {
        self.claims_page(page) || in_ranges(&self.partly, page)
    }
}

fn in_ranges(ranges: &[(u64, u64)], page: u64) -> bool {
    ranges
        .iter()
        .any(|&(first, last)| (first..=last).contains(&page))
}

/// The pages of a list `p<a>` or `p<a>-p<b>`, separated by commas.
fn page_ranges(list: &str) -> Result<Vec<(u64, u64)>, String> {
    list.split(',')
        .map(|range| {
            let (first, last) = range.split_once('-').unwrap_or((range, range));
            let page =
                |word: &str| number(word.strip_prefix('p')?).and_then(|n| u64::try_from(n).ok());
            page(first)
                .zip(page(last))
                .filter(|(first, last)| first <= last)
                .ok_or_else(|| format!("`{range}` is not a page `p<a>` or pages `p<a>-p<b>`"))
        })
        .collect()
}

/// Reads the registry. A line that is not a valid entry is reported as
/// SC001 and left out.
pub fn parse(text: &str, findings: &mut Vec<Finding>) -> Vec<Document> {
    let mut documents: Vec<Document> = Vec::new();
    if text.lines().next() != Some(HEADER) {
        findings.push(Finding::new(
            "SC001",
            PATH,
            1,
            "the header is not the registry's",
        ));
    }
    for row in tsv::rows(text).into_iter().filter(|row| row.line > 1) {
        match entry(row.line, &row.fields) {
            Ok(document) if documents.iter().any(|other| other.name == document.name) => {
                findings.push(Finding::new(
                    "SC001",
                    PATH,
                    row.line,
                    format!("document `{}` is registered twice", document.name),
                ));
            }
            Ok(document) => documents.push(document),
            Err(message) => findings.push(Finding::new("SC001", PATH, row.line, message)),
        }
    }
    documents
}

fn entry(line: usize, fields: &[&str]) -> Result<Document, String> {
    let &[name, kind, text, sha256, source, readme, claims, options] = fields else {
        return Err(format!("{} fields, not 8", fields.len()));
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if name.is_empty() || !name.chars().all(plain) {
        return Err(format!("`{name}` is not a document name"));
    }
    let optional = |field: &str| (field != "-").then(|| field.to_string());
    let hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
    if sha256 != "-" && !(sha256.len() == 64 && sha256.chars().all(hex)) {
        return Err("the hash is neither `-` nor 64 lower-case hexadecimal digits".to_string());
    }
    let mut document = Document {
        line,
        name: name.to_string(),
        kind: Kind::Paged,
        text: text.to_string(),
        sha256: optional(sha256),
        source: optional(source),
        readme: optional(readme),
        claims: Vec::new(),
        pages: Vec::new(),
        partly: Vec::new(),
        sections: Vec::new(),
        kinds: Vec::new(),
        printed: None,
    };
    let mut headings = Headings::Markdown;
    if options != "-" {
        for option in options.split("; ") {
            match option.split_once(": ") {
                Some(("kinds", list)) => {
                    document.kinds = list.split(',').map(str::to_string).collect();
                }
                Some(("sections", list)) => {
                    document.sections = list.split(',').map(str::to_string).collect();
                }
                Some(("partly", _)) if kind != "paged" => {
                    return Err("only a paged document has `partly`".to_string());
                }
                Some(("partly", list)) => document.partly = page_ranges(list)?,
                Some(("headings", "rfc")) => headings = Headings::Rfc,
                Some(("headings", "markdown")) => headings = Headings::Markdown,
                Some(("headings", "rfc-old")) => headings = Headings::RfcOld,
                Some(("headings", "html")) => headings = Headings::Html,
                Some(("printed", offset)) => {
                    document.printed = Some(
                        offset
                            .parse()
                            .map_err(|_| format!("`{offset}` is not a page offset"))?,
                    );
                }
                _ => return Err(format!("unknown option `{option}`")),
            }
        }
    }
    document.kind = match kind {
        "paged" => Kind::Paged,
        "lines" => Kind::Lines(headings),
        "model" if sha256 != "-" || claims != "-" => {
            return Err("a model has neither a hash nor claims".to_string());
        }
        "model" => Kind::Model,
        _ => {
            return Err(format!(
                "kind `{kind}` is none of `paged`, `lines`, `model`"
            ));
        }
    };
    if claims != "-" && document.kind == Kind::Paged {
        document.pages = page_ranges(claims)?;
    } else if claims != "-" {
        for claim in claims.split(',') {
            let range = claim
                .split_once('-')
                .and_then(|(first, last)| Some((line_number(first)?, line_number(last)?)))
                .filter(|(first, last)| first <= last)
                .ok_or_else(|| format!("`{claim}` is not a line range `L<a>-L<b>`"))?;
            document.claims.push(range);
        }
    }
    Ok(document)
}

/// The number in `L<n>`: digits without a leading zero.
pub fn line_number(word: &str) -> Option<usize> {
    number(word.strip_prefix('L')?)
}

/// A decimal number of at least 1 written without sign or leading zero.
pub fn number(digits: &str) -> Option<usize> {
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}
