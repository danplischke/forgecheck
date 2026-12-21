//! Tab-separated text, as the project's data files use it. Phase plan E0,
//! 2.2: "`rows(&str)` with strict mode (exact field count, no quotes, final
//! newline) and line numbers".
//!
//! A row is one line; its fields are what stands between the tabs. There is
//! no quoting and no escaping in either mode: a quotation mark is a character
//! like any other, and a field can therefore hold neither a tab nor a line
//! break. Lines are numbered from 1.

use std::fmt;

/// One line of a table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row<'a> {
    /// The 1-based number of the line in the text.
    pub line: usize,
    /// The fields, borrowed from the text.
    pub fields: Vec<&'a str>,
}

/// What strict mode found wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TsvErrorKind {
    /// The line does not have the number of fields the table has.
    FieldCount {
        /// The number of fields every line must have.
        expected: usize,
        /// The number of fields this line has.
        found: usize,
    },
    /// The last line does not end with a line feed.
    NoFinalNewline,
    /// The line contains a carriage return.
    CarriageReturn,
}

/// A violation of strict mode and the line it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TsvError {
    /// The 1-based number of the offending line.
    pub line: usize,
    /// What is wrong with it.
    pub kind: TsvErrorKind,
}

impl fmt::Display for TsvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: ", self.line)?;
        match self.kind {
            TsvErrorKind::FieldCount { expected, found } => {
                write!(f, "{found} fields, expected {expected}")
            }
            TsvErrorKind::NoFinalNewline => {
                write!(f, "the last line does not end with a line feed")
            }
            TsvErrorKind::CarriageReturn => write!(f, "carriage return"),
        }
    }
}

impl std::error::Error for TsvError {}

/// The rows of `text`, read leniently, for files a person edits: the last
/// line may lack its line feed, a carriage return before a line feed is
/// dropped, empty lines are skipped (and still counted), and rows may differ
/// in their number of fields.
pub fn rows(text: &str) -> Vec<Row<'_>> {
    text.split('\n')
        .enumerate()
        .map(|(index, line)| (index + 1, line.strip_suffix('\r').unwrap_or(line)))
        .filter(|(_, line)| !line.is_empty())
        .map(|(line, content)| Row {
            line,
            fields: content.split('\t').collect(),
        })
        .collect()
}

/// The rows of `text`, read strictly, for files a tool writes and a gate
/// reads: every line ends with a line feed, has exactly `fields` fields, and
/// contains no carriage return. The first violation is returned.
pub fn rows_strict(text: &str, fields: usize) -> Result<Vec<Row<'_>>, TsvError> {
    text.split_inclusive('\n')
        .enumerate()
        .map(|(index, raw)| {
            let line = index + 1;
            let error = |kind| TsvError { line, kind };
            let content = raw
                .strip_suffix('\n')
                .ok_or(error(TsvErrorKind::NoFinalNewline))?;
            if content.contains('\r') {
                return Err(error(TsvErrorKind::CarriageReturn));
            }
            let row: Vec<&str> = content.split('\t').collect();
            if row.len() != fields {
                return Err(error(TsvErrorKind::FieldCount {
                    expected: fields,
                    found: row.len(),
                }));
            }
            Ok(Row { line, fields: row })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row<'a>(line: usize, fields: &[&'a str]) -> Row<'a> {
        Row {
            line,
            fields: fields.to_vec(),
        }
    }

    fn error(line: usize, kind: TsvErrorKind) -> TsvError {
        TsvError { line, kind }
    }

    // spec: none - phase plan E0, 2.2: `rows(&str)` "and line numbers".
    // Fields are split at tabs, lines are numbered from 1, and empty fields
    // are kept, also at either end of a line.
    #[test]
    fn rows_split_at_tabs_and_carry_line_numbers() {
        assert_eq!(
            rows("a\tb\n\tc\t\n"),
            [row(1, &["a", "b"]), row(2, &["", "c", ""])]
        );
        assert_eq!(rows(""), []);
    }

    // spec: none - phase plan E0, 2.2: strict mode is the exception, so the
    // plain reader takes what strict mode refuses: no final line feed, a
    // carriage return before the line feed, an empty line (skipped, but
    // counted), and rows of different lengths.
    #[test]
    fn rows_is_lenient() {
        assert_eq!(rows("a\tb\r\n\nc"), [row(1, &["a", "b"]), row(3, &["c"])]);
        // Only one carriage return, and only at the end, is dropped.
        assert_eq!(rows("a\r\r\n"), [row(1, &["a\r"])]);
        assert_eq!(rows("\r\n"), []);
    }

    // spec: none - phase plan E0, 2.2: strict mode on a well-formed table.
    #[test]
    fn strict_accepts_a_well_formed_table() {
        assert_eq!(
            rows_strict("id\tloc\nx:1\tp1\n", 2),
            Ok(vec![row(1, &["id", "loc"]), row(2, &["x:1", "p1"])])
        );
        assert_eq!(rows_strict("", 3), Ok(vec![]));
        // A line that is empty is one empty field.
        assert_eq!(rows_strict("\n", 1), Ok(vec![row(1, &[""])]));
        assert_eq!(rows_strict("a\t\n", 2), Ok(vec![row(1, &["a", ""])]));
    }

    // spec: none - phase plan E0, 2.2 and 4.1: strict mode, "exact field
    // count", one field too few.
    #[test]
    fn strict_rejects_a_line_with_too_few_fields() {
        assert_eq!(
            rows_strict("a\tb\nc\n", 2),
            Err(error(
                2,
                TsvErrorKind::FieldCount {
                    expected: 2,
                    found: 1
                }
            ))
        );
        // An empty line is a line with one field.
        assert_eq!(
            rows_strict("a\tb\n\nc\td\n", 2),
            Err(error(
                2,
                TsvErrorKind::FieldCount {
                    expected: 2,
                    found: 1
                }
            ))
        );
    }

    // spec: none - phase plan E0, 2.2 and 4.1: strict mode, "exact field
    // count", one field too many.
    #[test]
    fn strict_rejects_a_line_with_too_many_fields() {
        assert_eq!(
            rows_strict("a\tb\nc\td\te\n", 2),
            Err(error(
                2,
                TsvErrorKind::FieldCount {
                    expected: 2,
                    found: 3
                }
            ))
        );
    }

    // spec: none - phase plan E0, 2.2 and 4.1: strict mode, "final newline".
    // The error is on the last line, and it comes before that line's field
    // count is looked at.
    #[test]
    fn strict_rejects_a_missing_final_newline() {
        assert_eq!(
            rows_strict("a\tb\nc\td", 2),
            Err(error(2, TsvErrorKind::NoFinalNewline))
        );
        assert_eq!(
            rows_strict("a", 2),
            Err(error(1, TsvErrorKind::NoFinalNewline))
        );
    }

    // spec: none - phase plan E0, 2.2 and 4.1: strict mode, "no quotes".
    // The requirement rows themselves contain quotation marks at the start
    // of a field (`spec-coverage/plan.tsv`, row `plan:3.12:20`), so the rule
    // cannot forbid the character; it says that quoting does not exist. A
    // tab between quotation marks separates fields like any other tab.
    #[test]
    fn strict_knows_no_quoting() {
        assert_eq!(
            rows_strict("\"a\tb\"\n", 2),
            Ok(vec![row(1, &["\"a", "b\""])])
        );
        assert_eq!(
            rows_strict("\"a\tb\"\n", 1),
            Err(error(
                1,
                TsvErrorKind::FieldCount {
                    expected: 1,
                    found: 2
                }
            ))
        );
        // A doubled quotation mark is two characters, not an escape.
        assert_eq!(rows_strict("\"\"\n", 1), Ok(vec![row(1, &["\"\""])]));
        assert_eq!(rows("\"a\tb\""), [row(1, &["\"a", "b\""])]);
    }

    // spec: none - phase plan E0, 2.2: strict mode. A file with CRLF line
    // ends would otherwise pass with a carriage return hidden in every last
    // field; strict mode names the line instead.
    #[test]
    fn strict_rejects_a_carriage_return() {
        assert_eq!(
            rows_strict("a\tb\nc\td\r\n", 2),
            Err(error(2, TsvErrorKind::CarriageReturn))
        );
        assert_eq!(
            rows_strict("a\rb\n", 1),
            Err(error(1, TsvErrorKind::CarriageReturn))
        );
    }

    // spec: none - phase plan E0, section 2, conventions for every tool: an
    // error is one line of text that names the line of the file.
    #[test]
    fn errors_name_the_line() {
        assert_eq!(
            error(
                3,
                TsvErrorKind::FieldCount {
                    expected: 7,
                    found: 2
                }
            )
            .to_string(),
            "line 3: 2 fields, expected 7"
        );
        assert_eq!(
            error(4, TsvErrorKind::NoFinalNewline).to_string(),
            "line 4: the last line does not end with a line feed"
        );
        assert_eq!(
            error(5, TsvErrorKind::CarriageReturn).to_string(),
            "line 5: carriage return"
        );
    }

    // spec: none - phase plan E0, 4.6: "TSV and PPM round trips". The
    // module has no writer; a table is written here as the module
    // documentation defines the format (fields joined by tabs, each line
    // ended by a line feed) from generated fields that hold neither a tab
    // nor a line break. Strict mode gives every row back with its line
    // number; lenient mode gives the same rows except the empty lines (a
    // row whose only field is empty), also when the last line feed is
    // missing and when every line ends with a carriage return and a line
    // feed.
    #[test]
    fn a_written_table_reads_back() {
        const PIECES: [&str; 8] = ["a", " ", "\"", "é", "#", "\\t", "0", "\u{2028}"];
        crate::prop::check(
            "tsv_round_trip",
            crate::prop::cases(),
            |source| {
                let width = 1 + source.size(3);
                let table = source.list(6, |s| {
                    let field = |s: &mut crate::prop::Source| {
                        s.list(4, |s| s.pick(&PIECES).copied().unwrap_or("a"))
                            .concat()
                    };
                    (0..width).map(|_| field(s)).collect::<Vec<String>>()
                });
                (width, table)
            },
            |(width, table)| {
                let text: String = table.iter().map(|row| row.join("\t") + "\n").collect();
                let expected: Vec<Row<'_>> = table
                    .iter()
                    .enumerate()
                    .map(|(index, row)| Row {
                        line: index + 1,
                        fields: row.iter().map(String::as_str).collect(),
                    })
                    .collect();
                let strict = rows_strict(&text, *width);
                if strict.as_ref() != Ok(&expected) {
                    return Err(format!("strict: {strict:?}"));
                }
                let kept: Vec<Row<'_>> = expected
                    .into_iter()
                    .filter(|row| row.fields != [""])
                    .collect();
                let unfinished = text.strip_suffix('\n').unwrap_or(&text);
                let with_returns = text.replace('\n', "\r\n");
                for (what, text) in [
                    ("lenient", text.as_str()),
                    ("no final line feed", unfinished),
                    ("carriage returns", with_returns.as_str()),
                ] {
                    let lenient = rows(text);
                    if lenient != kept {
                        return Err(format!("{what}: {lenient:?}"));
                    }
                }
                Ok(())
            },
        );
    }
}
