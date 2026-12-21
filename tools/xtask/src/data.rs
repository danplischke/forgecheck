//! `DP008` of `cargo xtask deps`: the data that `pdf-font` carries against
//! the table "Data" of `docs/dependencies.md` (phase plan E2b, 7): every
//! file has a row, every hash is right, the licence is on the permissive
//! list and its text lies beside the data.

use std::path::Path;

use crate::deplist::{self, LIST_FILE, ListError};
use crate::error::{Finding, XtaskError};
use crate::tree::file_hash;

/// Where the data lies, relative to the root.
pub const DATA_DIR: &str = "crates/pdf-font/data";
/// The heading of the section that holds the table. The section may be
/// absent when there is no data.
pub const HEADING: &str = "## Data";
/// The header line of the table.
pub const HEADER: &str = "| File | Source | SHA-256 | Licence | Notice file | Decision | Date |";

/// One row of the table, the cells without their backquotes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    /// The 1-based line of the row.
    pub line: usize,
    /// `File`, relative to the root.
    pub file: String,
    /// `Source`: what it was made from.
    pub source: String,
    /// `SHA-256` of the file, in hexadecimal.
    pub hash: String,
    /// `Licence`, an SPDX expression.
    pub licence: String,
    /// `Notice file`: the text of the licence, relative to the root.
    pub notice: String,
    /// `Decision`: the number of the decision to carry it.
    pub decision: String,
    /// `Date` of the decision.
    pub date: String,
}

/// Reads the table; no rows without the section.
///
/// # Errors
///
/// The first place where the text leaves the format.
pub fn parse(text: &str) -> Result<Vec<Row>, ListError> {
    let lines: Vec<&str> = text.lines().collect();
    if !lines.iter().any(|line| line.trim_end() == HEADING) {
        return Ok(Vec::new());
    }
    let rows = deplist::section(&lines, HEADING, HEADER)?.into_iter();
    Ok(rows
        .map(|(line, cells)| {
            let mut cells = cells
                .into_iter()
                .map(|cell| cell.trim_matches('`').to_string());
            let mut next = || cells.next().unwrap_or_default();
            Row {
                line,
                file: next(),
                source: next(),
                hash: next(),
                licence: next(),
                notice: next(),
                decision: next(),
                date: next(),
            }
        })
        .collect())
}

/// Judges the rows against the files below [`DATA_DIR`], each with its hash.
pub fn check(rows: &[Row], files: &[(String, String)]) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let mut say = |text: String| {
            findings.push(Finding {
                code: "DP008",
                location: format!("{LIST_FILE}:{}", row.line),
                text: format!("`{}`: {text}", row.file),
            });
        };
        let hash = |path: &String| {
            files
                .iter()
                .find(|file| file.0 == *path)
                .map(|file| &file.1)
        };
        match hash(&row.file) {
            None => say(format!("no such file below {DATA_DIR}")),
            Some(hash) if *hash != row.hash => say(format!("its SHA-256 is {hash}")),
            Some(_) => {}
        }
        if rows.iter().take(index).any(|other| other.file == row.file) {
            say("a second row".to_string());
        }
        if let Err(why) = crate::spdx::permissive(&row.licence) {
            say(why);
        }
        if hash(&row.notice).is_none() {
            say(format!("no notice file {:?} below {DATA_DIR}", row.notice));
        }
        for (name, cell) in [("Source", &row.source), ("Decision", &row.decision)] {
            if cell.is_empty() {
                say(format!("the field {name:?} is empty"));
            }
        }
        if !crate::process::is_date(&row.date) {
            say(format!("the date {:?} is not a date YYYY-MM-DD", row.date));
        }
    }
    for (path, _) in files {
        if !rows
            .iter()
            .any(|row| [&row.file, &row.notice].contains(&path))
        {
            findings.push(Finding {
                code: "DP008",
                location: path.clone(),
                text: format!("no row of the table \"Data\" in {LIST_FILE} names the file"),
            });
        }
    }
    findings
}

/// The findings of the tree at `root`.
///
/// # Errors
///
/// A file or the list that cannot be read, or a table that leaves the format.
pub fn findings(root: &Path) -> Result<Vec<Finding>, XtaskError> {
    let error =
        |path: &str, e: &dyn std::fmt::Display| XtaskError::Environment(format!("{path}: {e}"));
    let text = std::fs::read_to_string(root.join(LIST_FILE)).map_err(|e| error(LIST_FILE, &e))?;
    let rows = parse(&text).map_err(|e| error(LIST_FILE, &e))?;
    let mut files = Vec::new();
    let mut directories = vec![DATA_DIR.to_string()];
    while let Some(directory) = directories.pop() {
        let entries = match std::fs::read_dir(root.join(&directory)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(error(&directory, &e)),
        };
        for entry in entries {
            let entry = entry.map_err(|e| error(&directory, &e))?;
            let path = format!("{directory}/{}", entry.file_name().to_string_lossy());
            let kind = entry.file_type().map_err(|e| error(&path, &e))?;
            if kind.is_dir() {
                directories.push(path);
            } else {
                let (_, hash) = file_hash(&root.join(&path))?;
                files.push((path, hash));
            }
        }
    }
    files.sort();
    Ok(check(&rows, &files))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    const ROW: &str = "| `crates/pdf-font/data/a` | `specs/a` | 12ab | BSD-3-Clause | `crates/pdf-font/data/licences/l` | U1 | 2026-12-20 |";

    fn rows(rows: &[&str]) -> Vec<Row> {
        let table = rows.join("\n");
        parse(&format!(
            "# List\n\n{HEADING}\n\nProse.\n\n{HEADER}\n|{}\n{table}\n",
            "---|".repeat(7)
        ))
        .unwrap()
    }

    fn files(files: &[(&str, &str)]) -> Vec<(String, String)> {
        let path = |name| format!("{DATA_DIR}/{name}");
        files
            .iter()
            .map(|(name, hash)| (path(name), (*hash).to_string()))
            .collect()
    }

    /// What is said of the list with these rows and files, without `DP008`.
    fn said(list: &[&str], on_disk: &[(&str, &str)]) -> Vec<String> {
        let findings = check(&rows(list), &files(on_disk));
        let text = |finding: &Finding| {
            finding
                .to_string()
                .strip_prefix("DP008 ")
                .unwrap()
                .to_string()
        };
        findings.iter().map(text).collect()
    }

    const BOTH: [(&str, &str); 2] = [("a", "12ab"), ("licences/l", "00")];

    // spec: none - phase plan E2b, 7, "Notices", 3 and 4: the columns of the
    // table, and what `cargo xtask deps` compares: "every file listed, every
    // hash right, licence on the permitted list, notice present".
    #[test]
    fn data_with_its_row_is_accepted() {
        assert_eq!(said(&[ROW], &BOTH), [""; 0]);
        assert_eq!(said(&[], &[]), [""; 0]);
        assert_eq!(parse("# List\n\n## Tools\n"), Ok(Vec::new()));
        let row = &rows(&[ROW])[0];
        assert_eq!(
            (row.line, row.source.as_str(), row.decision.as_str()),
            (9, "specs/a", "U1")
        );
        assert_eq!(parse(&format!("{HEADING}\n")).unwrap_err().line, 1);
    }

    // spec: none - phase plan E2b, 7, "Notices", 4: "A finding fails the
    // gate."
    #[test]
    fn data_that_differs_from_its_row_is_a_finding() {
        let list = "docs/dependencies.md:9: `crates/pdf-font/data/a`: ";
        let one = |from: &str, to: &str, finding: &str| {
            let row = ROW.replace(from, to);
            assert_eq!(said(&[&row], &BOTH), [format!("{list}{finding}")]);
        };
        one("12ab", "12ac", "its SHA-256 is 12ab");
        one(
            "BSD-3-Clause",
            "GPL-3.0-only",
            "`GPL-3.0-only` is not on the permissive list",
        );
        one("`specs/a`", "-", "the field \"Source\" is empty");
        one("U1", "-", "the field \"Decision\" is empty");
        one(
            "2026-12-20",
            "2026-12",
            "the date \"2026-12\" is not a date YYYY-MM-DD",
        );
        assert_eq!(
            said(&[ROW, ROW], &BOTH),
            ["docs/dependencies.md:10: `crates/pdf-font/data/a`: a second row"]
        );
        assert_eq!(
            said(&[ROW], &[("b", "00")]),
            [
                format!("{list}no such file below crates/pdf-font/data"),
                format!("{list}no notice file \"crates/pdf-font/data/licences/l\" below crates/pdf-font/data"),
                "crates/pdf-font/data/b: no row of the table \"Data\" in docs/dependencies.md names the file".to_string(),
            ]
        );
    }
}
