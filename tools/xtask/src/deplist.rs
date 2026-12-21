//! The reader of `docs/dependencies.md`: the table of approved crates and
//! the table of tools (phase plan E0, 2.1 and step A8). The format is
//! described in that file, under "Format"; this module is what holds it to
//! the description.

use std::fmt;

/// The list, relative to the root.
pub const LIST_FILE: &str = "docs/dependencies.md";
/// The heading of the section that holds the table of crates.
pub const CRATES_HEADING: &str = "## Crates in `Cargo.lock`";
/// The heading of the section that holds the table of tools.
pub const TOOLS_HEADING: &str = "## Tools";
/// The header line of the table of crates.
pub const CRATES_HEADER: &str = "| Crate | Version | Features | Class | Needed for | Why not written here | Estimate | Licence | Tree | Size and build time | Unsafe or non-Rust code | Maintainer | Removal | Plan | Approved | Decision | Wrapped in |";
/// The header line of the table of tools.
pub const TOOLS_HEADER: &str = "| Tool | Pinned version | Used for | Licence, content | Decision | Installed today | Removal path |";

/// One row of the table of crates. A cell that is empty or `-` is the empty
/// string.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CrateRow {
    /// The 1-based line of the row.
    pub line: usize,
    /// `Crate`: the package name, as in the lock file.
    pub name: String,
    /// `Version`: the exact version, as in the lock file.
    pub version: String,
    /// `Features`: the features that are enabled.
    pub features: String,
    /// `Class`: the reason class, 1, 2 or 3.
    pub class: String,
    /// `Needed for`.
    pub needed_for: String,
    /// `Why not written here`.
    pub why_not: String,
    /// `Estimate`: the effort to write it here.
    pub estimate: String,
    /// `Licence`.
    pub licence: String,
    /// `Tree`: its transitive tree.
    pub tree: String,
    /// `Size and build time`, measured.
    pub size: String,
    /// `Unsafe or non-Rust code`.
    pub unsafe_code: String,
    /// `Maintainer`.
    pub maintainer: String,
    /// `Removal`: how it would be removed.
    pub removal: String,
    /// `Plan`: the phase and the section of its plan that argue for it.
    pub plan: String,
    /// `Approved`: the date of the user's approval.
    pub approved: String,
    /// `Decision`: the number of the user's decision.
    pub decision: String,
    /// `Wrapped in`: the one source file that may name the crate.
    pub wrapped_in: String,
}

/// One row of the table of tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRow {
    /// The 1-based line of the row.
    pub line: usize,
    /// `Tool`, as written.
    pub tool: String,
    /// `Pinned version`, as written.
    pub version: String,
}

/// The two tables.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DepList {
    /// The approved crates.
    pub crates: Vec<CrateRow>,
    /// The tools.
    pub tools: Vec<ToolRow>,
}

impl DepList {
    /// The pinned version of the tool whose cell is `name`, with or without
    /// backticks around it.
    pub fn tool_version(&self, name: &str) -> Option<&str> {
        self.tools
            .iter()
            .find(|row| row.tool.trim_matches('`') == name)
            .map(|row| row.version.as_str())
    }
}

/// Why a text is not in the format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListError {
    /// The 1-based line; 0 when something is missing from the whole file.
    pub line: usize,
    /// What is wrong.
    pub text: String,
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.text)
    }
}

impl std::error::Error for ListError {}

/// Reads the two tables.
///
/// # Errors
///
/// The first place where the text leaves the format.
pub fn parse(text: &str) -> Result<DepList, ListError> {
    let lines: Vec<&str> = text.lines().collect();
    let crates = section(&lines, CRATES_HEADING, CRATES_HEADER)?;
    let tools = section(&lines, TOOLS_HEADING, TOOLS_HEADER)?;
    let mut list = DepList::default();
    for (line, cells) in crates {
        let mut cells = cells.into_iter();
        let mut next = || cells.next().unwrap_or_default();
        let row = CrateRow {
            line,
            name: next(),
            version: next(),
            features: next(),
            class: next(),
            needed_for: next(),
            why_not: next(),
            estimate: next(),
            licence: next(),
            tree: next(),
            size: next(),
            unsafe_code: next(),
            maintainer: next(),
            removal: next(),
            plan: next(),
            approved: next(),
            decision: next(),
            wrapped_in: next(),
        };
        if row.name.is_empty() {
            return Err(fault(line, "the row names no crate"));
        }
        if row.version.is_empty() {
            return Err(fault(
                line,
                format!("the row of `{}` names no version", row.name),
            ));
        }
        if list
            .crates
            .iter()
            .any(|other| other.name == row.name && other.version == row.version)
        {
            return Err(fault(
                line,
                format!("`{} {}` has a second row", row.name, row.version),
            ));
        }
        list.crates.push(row);
    }
    for (line, cells) in tools {
        let mut cells = cells.into_iter();
        let tool = cells.next().unwrap_or_default();
        let version = cells.next().unwrap_or_default();
        if tool.is_empty() {
            return Err(fault(line, "the row names no tool"));
        }
        if list.tools.iter().any(|other| other.tool == tool) {
            return Err(fault(line, format!("the tool `{tool}` has a second row")));
        }
        list.tools.push(ToolRow {
            line,
            tool,
            version,
        });
    }
    Ok(list)
}

fn fault(line: usize, text: impl Into<String>) -> ListError {
    ListError {
        line,
        text: text.into(),
    }
}

/// The level of a heading line: the number of `#` before the space.
fn heading(line: &str) -> Option<usize> {
    let level = line.bytes().take_while(|byte| *byte == b'#').count();
    (level > 0 && line.as_bytes().get(level) == Some(&b' ')).then_some(level)
}

/// The cells of a table line, trimmed; a cell that is `-` is empty.
fn cells(line: &str) -> Option<Vec<String>> {
    let inner = line.strip_prefix('|')?.strip_suffix('|')?;
    Some(
        inner
            .split('|')
            .map(|cell| match cell.trim() {
                "-" => String::new(),
                other => other.to_string(),
            })
            .collect(),
    )
}

/// The rows of the one table of the section under `title`, each with its
/// line. A line of the section that begins with `|` belongs to the table;
/// every other line is prose.
pub(crate) fn section(
    lines: &[&str],
    title: &str,
    header: &str,
) -> Result<Vec<(usize, Vec<String>)>, ListError> {
    let columns = header.matches('|').count().saturating_sub(1);
    let mut starts = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.trim_end() == title);
    let Some((start, _)) = starts.next() else {
        return Err(fault(0, format!("no heading {title:?}")));
    };
    if let Some((second, _)) = starts.next() {
        return Err(fault(
            second + 1,
            format!("the heading {title:?} stands twice"),
        ));
    }
    // mutant-equivalent: (1 -> 0, 1 -> 2) both titles that `parse` passes
    // are headings.
    let level = heading(title).unwrap_or(1);
    let mut rows = Vec::new();
    // 0: before the table, 1: the separator is due, 2: in the rows, 3: after.
    let mut state = 0;
    for (index, line) in lines.iter().enumerate().skip(start + 1) {
        let number = index + 1;
        let line = line.trim_end();
        if heading(line).is_some_and(|other| other <= level) {
            break;
        }
        let bar = line.starts_with('|');
        match state {
            0 if bar => {
                if line != header {
                    return Err(fault(
                        number,
                        "the header of the table is not the fixed one",
                    ));
                }
                state = 1;
            }
            1 => {
                let separator = line == format!("|{}", "---|".repeat(columns));
                if !separator {
                    return Err(fault(
                        number,
                        format!(
                            "the line below the header is not the separator of {columns} columns"
                        ),
                    ));
                }
                state = 2;
            }
            2 if bar => {
                let Some(cells) = cells(line) else {
                    return Err(fault(number, "the row does not end with `|`"));
                };
                if cells.len() != columns {
                    return Err(fault(
                        number,
                        format!("the row has {} cells, not {columns}", cells.len()),
                    ));
                }
                rows.push((number, cells));
            }
            // mutant-equivalent: (3 -> 4) states past 2 are all treated alike.
            2 => state = 3,
            _ if bar => return Err(fault(number, "a second table in the section")),
            _ => {}
        }
    }
    match state {
        0 => Err(fault(start + 1, "the section holds no table")),
        1 => Err(fault(
            lines.len(),
            format!("the line below the header is not the separator of {columns} columns"),
        )),
        _ => Ok(rows),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    pub(crate) const SEPARATOR_17: &str =
        "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|";
    const SEPARATOR_7: &str = "|---|---|---|---|---|---|---|";
    pub(crate) const ROW: &str = "| gpu | 1.2.3 | std | 2 | the GPU API | bindings to a platform interface | - | MIT OR Apache-2.0 | 4 crates | 300 KiB, 9 s | unsafe, no C | someone | drop the GPU backend | E9 7.1 | 2027-01-05 | U40 | crates/pdf-gpu/src/backend.rs |";

    /// A list with the given rows of crates and of tools.
    pub(crate) fn list(crates: &[&str], tools: &[&str]) -> String {
        let mut text = format!(
            "# Dependencies\n\nProse.\n\n{CRATES_HEADING}\n\nProse | with a bar.\n\n{CRATES_HEADER}\n{SEPARATOR_17}\n"
        );
        for row in crates {
            text.push_str(row);
            text.push('\n');
        }
        text.push_str(&format!(
            "\nMore prose.\n\n{TOOLS_HEADING}\n\n{TOOLS_HEADER}\n{SEPARATOR_7}\n"
        ));
        for row in tools {
            text.push_str(row);
            text.push('\n');
        }
        text.push_str("\nConsidered and not proposed: nothing.\n");
        text
    }

    fn error(text: &str) -> (usize, String) {
        let error = parse(text).expect_err(text);
        (error.line, error.text)
    }

    // spec: rules:dependencies:2
    // CLAUDE.md, "Dependencies": "- Approved dependencies are listed in
    // `docs/dependencies.md` with the reason" and the date. A row of the
    // table of crates is read with its reason class, its date and every
    // other field.
    #[test]
    fn a_row_of_crates_is_read_with_every_field() {
        let parsed = parse(&list(&[ROW], &[])).unwrap();
        assert_eq!(
            parsed.crates,
            [CrateRow {
                line: 11,
                name: "gpu".to_string(),
                version: "1.2.3".to_string(),
                features: "std".to_string(),
                class: "2".to_string(),
                needed_for: "the GPU API".to_string(),
                why_not: "bindings to a platform interface".to_string(),
                estimate: String::new(),
                licence: "MIT OR Apache-2.0".to_string(),
                tree: "4 crates".to_string(),
                size: "300 KiB, 9 s".to_string(),
                unsafe_code: "unsafe, no C".to_string(),
                maintainer: "someone".to_string(),
                removal: "drop the GPU backend".to_string(),
                plan: "E9 7.1".to_string(),
                approved: "2027-01-05".to_string(),
                decision: "U40".to_string(),
                wrapped_in: "crates/pdf-gpu/src/backend.rs".to_string(),
            }]
        );
        assert_eq!(parsed.tools, []);
        let empty = parse(&list(&[], &[])).unwrap();
        assert_eq!(empty, DepList::default());
        // An empty cell and `-` are the same.
        let blank = ROW.replace("| - |", "|  |");
        assert_eq!(parse(&list(&[&blank], &[])).unwrap().crates, parsed.crates);
    }

    // spec: rules:dependencies:5
    // CLAUDE.md, "Dependencies": a tool that adds nothing to "`Cargo.lock`,
    // is listed in `docs/dependencies.md` under "tools" with its" pinned
    // version.
    #[test]
    fn the_rows_of_tools_are_read_with_their_pinned_versions() {
        let parsed = parse(&list(
            &[],
            &[
                "| `cargo-deny` | 0.22.3 | checks | MIT | U4, U18 | no | `xtask deps` |",
                "| Rust (stable) | 1.100.1 | everything | MIT OR Apache-2.0 | U23 | yes | none |",
                "| `git`, `curl` | system versions | system tools | | U23 | yes | |",
            ],
        ))
        .unwrap();
        let seen: Vec<(usize, &str, &str)> = parsed
            .tools
            .iter()
            .map(|row| (row.line, row.tool.as_str(), row.version.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (18, "`cargo-deny`", "0.22.3"),
                (19, "Rust (stable)", "1.100.1"),
                (20, "`git`, `curl`", "system versions"),
            ]
        );
        assert_eq!(parsed.tool_version("cargo-deny"), Some("0.22.3"));
        assert_eq!(parsed.tool_version("Rust (stable)"), Some("1.100.1"));
        assert_eq!(parsed.tool_version("cargo"), None);
        assert_eq!(parsed.tool_version("git"), None);
    }

    // spec: none - the format this project fixed for the file in step A8
    // (docs/dependencies.md, "Format"): each departure from it is an error
    // with its line, so no row is skipped silently.
    #[test]
    fn a_text_outside_the_format_is_an_error() {
        let good = list(&[ROW], &["| t | 1 | u | l | d | i | r |"]);
        assert!(parse(&good).is_ok());
        let cases: Vec<(String, usize, &str)> = vec![
            (
                good.replace(CRATES_HEADING, "## Crates"),
                0,
                "no heading \"## Crates in `Cargo.lock`\"",
            ),
            (
                good.replace(TOOLS_HEADING, "## Tool list"),
                0,
                "no heading \"## Tools\"",
            ),
            (
                format!("{good}\n{TOOLS_HEADING}\n"),
                23,
                "the heading \"## Tools\" stands twice",
            ),
            (
                good.replace(CRATES_HEADER, "| Crate | Version |"),
                9,
                "the header of the table is not the fixed one",
            ),
            (
                good.replace(TOOLS_HEADER, "| Tool | Version |"),
                17,
                "the header of the table is not the fixed one",
            ),
            (
                good.replace(SEPARATOR_17, "|---|"),
                10,
                "the line below the header is not the separator of 17 columns",
            ),
            (
                good.replace(
                    "|---|---|---|---|---|---|---|\n| t",
                    "| --- |---|---|---|---|---|---|\n| t",
                ),
                18,
                "the line below the header is not the separator of 7 columns",
            ),
            (
                good.replace(ROW, &ROW.replace("| U40 ", "")),
                11,
                "the row has 16 cells, not 17",
            ),
            (
                good.replace(ROW, &format!("{ROW} x |")),
                11,
                "the row has 18 cells, not 17",
            ),
            (
                good.replace(ROW, ROW.trim_end_matches('|')),
                11,
                "the row does not end with `|`",
            ),
            (
                good.replace("| t | 1 | u | l | d | i | r |", "| t | 1 | u | l | d | i |"),
                19,
                "the row has 6 cells, not 7",
            ),
            (
                good.replace(ROW, &ROW.replace("| gpu |", "| - |")),
                11,
                "the row names no crate",
            ),
            (
                good.replace(ROW, &ROW.replace("| 1.2.3 |", "| |")),
                11,
                "the row of `gpu` names no version",
            ),
            (
                good.replace(ROW, &format!("{ROW}\n{ROW}")),
                12,
                "`gpu 1.2.3` has a second row",
            ),
            (
                good.replace("| t | 1 |", "|  | 1 |"),
                19,
                "the row names no tool",
            ),
            (
                good.replace(
                    "| t | 1 | u | l | d | i | r |",
                    "| t | 1 | u | l | d | i | r |\n| t | 2 | u | l | d | i | r |",
                ),
                20,
                "the tool `t` has a second row",
            ),
            (
                good.replace("More prose.", &format!("{CRATES_HEADER}\n{SEPARATOR_17}")),
                13,
                "a second table in the section",
            ),
            (
                good.replace(&format!("{CRATES_HEADER}\n{SEPARATOR_17}\n{ROW}\n"), ""),
                5,
                "the section holds no table",
            ),
            (
                good.replace(&format!("{SEPARATOR_17}\n{ROW}\n"), ""),
                10,
                "the line below the header is not the separator of 17 columns",
            ),
        ];
        for (text, line, message) in cases {
            assert_eq!(error(&text), (line, message.to_string()), "{message}");
        }
        assert_eq!(
            parse("").unwrap_err().to_string(),
            "line 0: no heading \"## Crates in `Cargo.lock`\""
        );
    }

    // spec: none - docs/dependencies.md, "Format": a section ends at the
    // next heading of the same or a higher level, and a table may be the
    // last thing of the file.
    #[test]
    fn a_section_ends_at_the_next_heading_or_the_end() {
        let text = format!(
            "{TOOLS_HEADING}\n{TOOLS_HEADER}\n{SEPARATOR_7}\n| t | 1 | u | l | d | i | r |\n# Other\n| not | a | row |\n{CRATES_HEADING}\n### Sub\n{CRATES_HEADER}\n{SEPARATOR_17}\n{ROW}"
        );
        let parsed = parse(&text).unwrap();
        assert_eq!(parsed.tools.len(), 1);
        assert_eq!(parsed.crates.len(), 1);
        assert_eq!(parsed.crates[0].line, 11);
    }

    // spec: none - docs/dependencies.md, "Format": a heading is `#`s and a
    // space; a line that begins with `#` without the space, or with a space,
    // is prose and does not end the section; a section whose last line is
    // the header lacks its separator.
    #[test]
    fn only_a_heading_ends_a_section() {
        let text = format!(
            "{CRATES_HEADING}\n#tag\n indented\n{CRATES_HEADER}\n{SEPARATOR_17}\n{ROW}\n{TOOLS_HEADING}\n{TOOLS_HEADER}\n{SEPARATOR_7}\n"
        );
        assert_eq!(parse(&text).unwrap().crates.len(), 1);
        let text = format!(
            "{CRATES_HEADING}\n{CRATES_HEADER}\n{SEPARATOR_17}\n{ROW}\n{TOOLS_HEADING}\n{TOOLS_HEADER}"
        );
        assert_eq!(
            error(&text),
            (
                6,
                "the line below the header is not the separator of 7 columns".to_string()
            )
        );
    }
}
