//! `cargo xtask lint-unsafe`: where `unsafe` may stand and what must stand
//! with it (CLAUDE.md, rule 7; phase plan E0, 2.1, 4.9 and 4.10).
//!
//! - `US001`: the keyword `unsafe` in a crate other than `pdf-simd`,
//!   `pdf-env`, `ffi` and `tools/testrt`; such a crate whose
//!   library or program root lacks `#![forbid(unsafe_code)]`; such a crate
//!   whose manifest does not take the workspace's lints (`[lints]`
//!   `workspace = true`); or a workspace whose `[workspace.lints.rust]`
//!   lacks `unsafe_code = "forbid"`.
//! - `US002`: in one of the four crates, an `unsafe` without a
//!   `// SAFETY:` comment directly before the statement, item or expression
//!   it stands in, or whose comment names no test (`test: <name>`), or
//!   names a test the crate does not have. The named test is the one that
//!   runs under Miri or a sanitizer.
//! - `US004`: one of the four crates whose own lints are not the
//!   workspace's without `rust.unsafe_code`.
//! - `US005`: a `#[path]` or an `include!` that names anything but a Rust
//!   file of the same crate. What it names is not read by this check.
//!
//! - `US003`: a dependency on `testrt` that is not a dev-dependency, in any
//!   crate; and a crate outside `tools/` that reaches `testrt` through
//!   dependencies none of which is a dev-dependency. A dev-dependency ships
//!   with nothing, so a benchmark or a test of an engine crate may have
//!   one (phase plan E0, 2.10). One crate is excepted: `tools/fuzz`, the
//!   package of the fuzz targets, each of which calls `testrt::fuzz_main`,
//!   may name `testrt` in its `[dependencies]` (and in no other table).
//!   Its programs are test tools; a crate outside `tools/` that reaches
//!   `testrt` through it is rejected like any other.
//!   Dependencies are read from the manifests, not from `Cargo.lock`: a
//!   dependency is followed when it has a `path`, or names a crate of the
//!   tree by its package name; `testrt` is the directory `tools/testrt`
//!   and every package of that name. A `path` is read as Cargo reads it:
//!   from the directory of the manifest it is written in (from the root
//!   for one taken from `[workspace.dependencies]`), or, when it is
//!   absolute, from the root of the file system. No symbolic link in a
//!   `path` is resolved, and the tree is known by its own path with the
//!   links resolved: an absolute `path` that spells the tree through a
//!   link is reported as leaving it.
//!   A `path` that leaves the tree, or at whose end no manifest of a
//!   package was read, is a finding in every dependency table: what lies
//!   behind it could reach `testrt` unseen.
//!
//! A crate is the package of the workspace's own manifest, if it has one
//! (its directory is the root, and it ships); every member the workspace
//! names; every directory a `path` dependency of a crate leads to, however
//! many steps away (Cargo makes each a member); and every directory with a
//! `Cargo.toml` below `crates/`, `tools/` or one of the former, at any
//! depth. A file belongs to the deepest crate above it, so a package
//! inside one of the four crates is not one of the four. Of a package in
//! the root, the Rust files directly in the root and those below `src/`,
//! `tests/`, `benches/` and `examples/` are read, not the whole tree.
//!
//! The check reads tokens, not text: the word in a string, in a comment or
//! inside a longer name is not the keyword. It does not expand macros. A
//! macro that builds the keyword from pieces is stopped by the compiler:
//! in a library or program by `#![forbid(unsafe_code)]`, and in every
//! target of the crate (tests, benches, examples, further programs, the
//! build script, a root moved by `path`) by the workspace's
//! `unsafe_code = "forbid"`, which is why both are required.

use crate::error::{Finding, XtaskError};
use crate::manifest::{self, Declaration, Kind};
use crate::process::{Facts, finding, gather};
use crate::toml::{self, Table, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use testkit::rustlex::{self, Literal, Token, TokenKind};

/// The crates in which `unsafe` may stand, by directory.
pub const ALLOWED: [&str; 4] = [
    "crates/pdf-simd",
    "crates/pdf-env",
    "crates/ffi",
    "tools/testrt",
];

/// The files that are the root of a crate's library or program, relative
/// to the crate's directory.
const ROOTS: [&str; 2] = ["src/lib.rs", "src/main.rs"];

/// The workspace's manifest, relative to the root.
const WORKSPACE_MANIFEST: &str = "Cargo.toml";

const CODE_PLACE: &str = "US001";
const CODE_COMMENT: &str = "US002";
const CODE_REACH: &str = "US003";
const CODE_LINTS: &str = "US004";
const CODE_OUTSIDE: &str = "US005";

/// The offsets at which the lines of a text end, to find the line of an
/// offset without reading the text again.
pub(crate) struct Lines(Vec<usize>);

impl Lines {
    pub(crate) fn of(text: &str) -> Lines {
        Lines(
            text.bytes()
                .enumerate()
                .filter(|(_, byte)| *byte == b'\n')
                .map(|(at, _)| at)
                .collect(),
        )
    }

    /// The number of the line on which the byte `offset` stands. It is
    /// asked for the first byte of a word only.
    pub(crate) fn line(&self, offset: usize) -> usize {
        // mutant-equivalent: (replace < with <=) no word begins at the end of a line.
        self.0.partition_point(|end| *end < offset) + 1
    }
}

pub(crate) fn is_punct(text: &str, token: &Token, wanted: &str) -> bool {
    token.kind == TokenKind::Punct && token.span.text(text) == Some(wanted)
}

pub(crate) fn is_word(text: &str, token: &Token, wanted: &str) -> bool {
    token.kind == TokenKind::Ident && token.span.text(text) == Some(wanted)
}

pub(crate) fn is_doc(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::OuterLineDoc
            | TokenKind::InnerLineDoc
            | TokenKind::OuterBlockDoc
            | TokenKind::InnerBlockDoc
    )
}

pub(crate) fn opens(text: &str, token: &Token) -> bool {
    ["(", "[", "{"].iter().any(|p| is_punct(text, token, p))
}

pub(crate) fn closes(text: &str, token: &Token) -> bool {
    [")", "]", "}"].iter().any(|p| is_punct(text, token, p))
}

/// The tokens that are code: neither white space nor a comment of any kind.
pub(crate) fn code_of(tokens: &[Token]) -> Vec<&Token> {
    tokens
        .iter()
        .filter(|token| !token.kind.is_trivia() && !is_doc(token))
        .collect()
}

/// Whether `code` holds the inner attribute `#![forbid(...)]` with the lint
/// `unsafe_code` as one whole entry of its list, outside every bracket of
/// any kind.
fn forbids_unsafe(text: &str, code: &[&Token]) -> bool {
    let mut depth = 0usize;
    for (index, token) in code.iter().enumerate() {
        if depth == 0 && is_punct(text, token, "#") && forbid_at(text, code.get(index + 1..)) {
            return true;
        }
        if opens(text, token) {
            depth += 1;
        } else if closes(text, token) {
            depth = depth.saturating_sub(1);
        }
    }
    false
}

/// Whether `rest`, the tokens after a `#`, begin with
/// `![forbid(..., unsafe_code, ...)]`.
fn forbid_at(text: &str, rest: Option<&[&Token]>) -> bool {
    let mut rest = rest.unwrap_or_default().iter();
    let begins = ["!", "["]
        .iter()
        .all(|wanted| rest.next().is_some_and(|t| is_punct(text, t, wanted)))
        && rest.next().is_some_and(|t| is_word(text, t, "forbid"))
        && rest.next().is_some_and(|t| is_punct(text, t, "("));
    if !begins {
        return false;
    }
    let mut found = false;
    let mut depth = 0usize;
    // Whether the token before was the `(` of the list or a `,` in it.
    let mut entry_begins = true;
    let mut pending = false;
    for token in rest.by_ref() {
        let ends_entry = depth == 0 && (is_punct(text, token, ",") || is_punct(text, token, ")"));
        if pending && ends_entry {
            found = true;
        }
        // An entry begins only at depth 0, so the depth is not asked again.
        pending = entry_begins && is_word(text, token, "unsafe_code");
        entry_begins = depth == 0 && is_punct(text, token, ",");
        if depth == 0 && is_punct(text, token, ")") {
            return found && rest.next().is_some_and(|t| is_punct(text, t, "]"));
        }
        if opens(text, token) {
            depth += 1;
        } else if closes(text, token) {
            depth = depth.saturating_sub(1);
        }
    }
    false
}

/// Whether the white space `token` holds the end of a line.
fn breaks_line(text: &str, token: &Token) -> bool {
    token.kind == TokenKind::Whitespace && token.span.text(text).is_some_and(|s| s.contains('\n'))
}

/// Whether the line comment at `index` stands on a line of its own.
fn own_line(text: &str, tokens: &[Token], index: usize) -> bool {
    match index.checked_sub(1).and_then(|i| tokens.get(i)) {
        None => true,
        Some(before) => breaks_line(text, before),
    }
}

/// The index of the token that opens the bracket closed at `close`, going
/// back over the brackets inside it.
fn opener(text: &str, tokens: &[Token], close: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut index = close;
    loop {
        let token = tokens.get(index)?;
        if closes(text, token) {
            depth += 1;
        } else if opens(text, token) {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(index);
            }
        }
        index = index.checked_sub(1)?;
    }
}

/// Whether a statement, an item, a match arm's body, an argument or the
/// value of an assignment begins after the tokens before `end`: going back
/// over white space, comments and attributes, the first other token is one
/// of `;`, `{`, `}`, `,`, `=>`, `(`, `[`, `=`, or there is none.
fn begins_after(text: &str, tokens: &[Token], end: usize) -> bool {
    let mut index = end;
    loop {
        let Some(at) = index.checked_sub(1) else {
            return true;
        };
        let Some(token) = tokens.get(at) else {
            return false;
        };
        if token.kind.is_trivia() || is_doc(token) {
            index = at;
        } else if is_punct(text, token, "]") {
            // An attribute: `#[...]` or `#![...]`.
            let Some(open) = opener(text, tokens, at) else {
                return false;
            };
            let mut before = tokens
                .get(..open)
                .unwrap_or_default()
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, t)| !t.kind.is_trivia() && !is_doc(t));
            let hash = match before.next() {
                Some((_, t)) if is_punct(text, t, "!") => before.next(),
                other => other,
            };
            match hash {
                Some((hash, t)) if is_punct(text, t, "#") => index = hash,
                _ => return false,
            }
        } else {
            return [";", "{", "}", ",", "=>", "(", "[", "="]
                .iter()
                .any(|begin| is_punct(text, token, begin));
        }
    }
}

/// The text of the line comments that stand directly before the statement,
/// item or expression in which the token `at` stands. Going back from the
/// token, a bracket that was closed is passed whole, and the search ends
/// without a comment at `;`, `{`, `}`, `,` and `=>`: what lies beyond
/// belongs to another statement, arm or argument. The comment found must
/// stand on lines of its own (the comment that ends a line of code belongs
/// to that code), and something must begin after it ([`begins_after`]), so
/// a comment in the middle of an expression is none. The lines of one
/// comment follow each other without an empty line. `None` when no comment
/// stands there.
fn comment_before<'a>(text: &'a str, tokens: &[Token], at: usize) -> Option<Vec<&'a str>> {
    let mut index = at;
    let last = loop {
        index = index.checked_sub(1)?;
        let token = tokens.get(index)?;
        if token.kind == TokenKind::LineComment {
            break index;
        }
        if is_punct(text, token, ")") || is_punct(text, token, "]") {
            index = opener(text, tokens, index)?;
        } else if [";", "{", "}", ",", "=>"]
            .iter()
            .any(|end| is_punct(text, token, end))
        {
            return None;
        }
    };
    if !own_line(text, tokens, last) {
        return None;
    }
    let mut lines = Vec::new();
    let mut index = last;
    loop {
        lines.push(tokens.get(index)?.span.text(text)?);
        let gap = index.checked_sub(1).and_then(|i| tokens.get(i));
        let before = index.checked_sub(2);
        match (before, gap) {
            (Some(before), Some(gap))
                if tokens
                    .get(before)
                    .is_some_and(|t| t.kind == TokenKind::LineComment)
                    && own_line(text, tokens, before)
                    && gap
                        .span
                        .text(text)
                        .is_some_and(|space| space.matches('\n').count() == 1) =>
            {
                index = before;
            }
            _ => break,
        }
    }
    if !begins_after(text, tokens, index) {
        return None;
    }
    lines.reverse();
    Some(lines)
}

/// The tests a comment names: each name that follows `test:`.
fn named_tests(comment: &str) -> Vec<&str> {
    let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut names = Vec::new();
    let mut rest = comment;
    while let Some(found) = rest.find("test:") {
        let previous = rest.get(..found).and_then(|head| head.chars().next_back());
        let after = rest.get(found + "test:".len()..).unwrap_or_default();
        let name_start = after.trim_start_matches(' ');
        let end = name_start
            .find(|c: char| !is_name(c))
            .unwrap_or(name_start.len());
        let name = name_start.get(..end).unwrap_or_default();
        if !previous.is_some_and(is_name) && !name.is_empty() {
            names.push(name);
        }
        rest = after;
    }
    names
}

/// The crates of a tree, by directory, and which files are theirs.
pub(crate) struct Crates(pub(crate) BTreeSet<String>);

impl Crates {
    /// The paths of the files of the crate `dir` with their text: those
    /// below it that are not below a crate inside it.
    pub(crate) fn files<'a>(
        &'a self,
        facts: &'a Facts,
        dir: &'a str,
        prefix: &'a str,
    ) -> impl Iterator<Item = &'a str> + 'a {
        facts
            .below(prefix)
            .map(|(path, _)| path)
            .filter(move |path| self.owner(path) == Some(dir))
    }

    /// The crate the file `path` belongs to: the deepest one above it.
    pub(crate) fn owner(&self, path: &str) -> Option<&str> {
        self.0
            .iter()
            .map(String::as_str)
            .filter(|dir| {
                // The root package, whose directory is empty, is above
                // every file.
                dir.is_empty()
                    || path
                        .strip_prefix(dir)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
            .max_by_key(|dir| dir.len())
    }
}

/// The manifest of the crate `dir`. The package of the workspace's own
/// manifest is the crate whose directory is empty.
pub(crate) fn manifest_path(dir: &str) -> String {
    if dir.is_empty() {
        WORKSPACE_MANIFEST.to_string()
    } else {
        format!("{dir}/Cargo.toml")
    }
}

/// What the paths of the files below the crate `dir` begin with.
pub(crate) fn prefix_of(dir: &str) -> String {
    if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    }
}

/// The crate `dir` as a sentence names it.
pub(crate) fn called(dir: &str) -> &str {
    if dir.is_empty() {
        "the root package"
    } else {
        dir
    }
}

/// The directory `dir` as a path: the root of the tree is `.`.
fn shown(dir: &str) -> &str {
    if dir.is_empty() { "." } else { dir }
}

/// The names of the functions with `#[test]` in the Rust files of the
/// crate `dir`.
fn tests_of<'a>(facts: &'a Facts, crates: &Crates, dir: &str) -> BTreeSet<&'a str> {
    let prefix = prefix_of(dir);
    let mut names = BTreeSet::new();
    let paths: Vec<&str> = crates.files(facts, dir, &prefix).collect();
    for path in paths {
        let Some(text) = facts.text(path).filter(|_| path.ends_with(".rs")) else {
            continue;
        };
        if let Ok(items) = rustlex::items(text) {
            names.extend(
                items
                    .functions
                    .iter()
                    .filter(|function| function.test)
                    .map(|function| function.name),
            );
        }
    }
    names
}

/// The findings on one `unsafe` of a crate in which it may stand.
fn allowed_findings(
    text: &str,
    tokens: &[Token],
    at: usize,
    place: &str,
    tests: Option<&BTreeSet<&str>>,
) -> Vec<Finding> {
    let lines = comment_before(text, tokens, at).unwrap_or_default();
    let is_safety = |line: &&str| {
        line.strip_prefix("//")
            .is_some_and(|rest| rest.trim_start().starts_with("SAFETY:"))
    };
    if !lines.iter().any(is_safety) {
        return vec![finding(
            CODE_COMMENT,
            place,
            "`unsafe` without a `// SAFETY:` comment directly before its statement or item",
        )];
    }
    let Some(tests) = tests else {
        return Vec::new();
    };
    let comment = lines.join("\n");
    let names = named_tests(&comment);
    if names.is_empty() {
        return vec![finding(
            CODE_COMMENT,
            place,
            "the `// SAFETY:` comment names no test (`test: <name>`)",
        )];
    }
    names
        .iter()
        .filter(|name| !tests.contains(*name))
        .map(|name| {
            finding(
                CODE_COMMENT,
                place,
                format!(
                    "the `// SAFETY:` comment names the test `{name}`, which the crate does not \
                     have"
                ),
            )
        })
        .collect()
}

/// The permitted crates as a sentence part: `a, b, c and d`.
fn allowed_list(allowed: &[&str]) -> String {
    match allowed.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => "explicitly permitted crates".into(),
    }
}

/// A path as its parts, with `.` dropped and `..` taken; `None` when it
/// leaves the root.
pub(crate) fn normal(path: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts)
}

/// Whether the name `name`, written in the file `path` of the crate `dir`,
/// is a Rust file of that crate. The name is read from the directory of
/// the file. (A `#[path]` inside an inline module is read by the compiler
/// from a directory further down, so this reading never lets a name pass
/// that leaves the crate.)
pub(crate) fn stays(crates: &Crates, dir: &str, path: &str, name: &str) -> bool {
    if name.starts_with('/') || name.contains('\\') || name.contains(':') || !name.ends_with(".rs")
    {
        return false;
    }
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    normal(&format!("{folder}/{name}"))
        .map(|parts| parts.join("/"))
        .is_some_and(|target| crates.owner(&target) == Some(dir))
}

/// The content of the string literal `token`, when it is a plain or a raw
/// string.
pub(crate) fn string_of<'a>(text: &'a str, token: &Token) -> Option<&'a str> {
    let written = token.span.text(text)?;
    match token.kind {
        TokenKind::Literal(Literal::Str) => written.strip_prefix('"')?.strip_suffix('"'),
        TokenKind::Literal(Literal::RawStr) => written
            .strip_prefix('r')?
            .trim_matches('#')
            .strip_prefix('"')?
            .strip_suffix('"'),
        _ => None,
    }
}

/// The findings on the `#[path]` attributes and `include!` calls in the
/// file `path` of the crate `dir`.
fn outside_findings(
    crates: &Crates,
    dir: &str,
    path: &str,
    text: &str,
    code: &[&Token],
    lines: &Lines,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    // The depth of brackets inside the attribute that is being read; `None`
    // outside an attribute.
    let mut attribute: Option<usize> = None;
    for (index, token) in code.iter().enumerate() {
        let next = |n: usize| code.get(index + n);
        let previous = index.checked_sub(1).and_then(|i| code.get(i));
        let place = || format!("{path}:{}", lines.line(token.span.start));
        let mut judge = |what: &str, named: Option<&&Token>| match named
            .and_then(|token| string_of(text, token))
        {
            Some(name) if stays(crates, dir, path, name) => {}
            Some(name) => findings.push(finding(
                CODE_OUTSIDE,
                place(),
                format!(
                    "{what} names `{name}`, which is not a Rust file of {}; `lint-unsafe` \
                     does not read it",
                    called(dir)
                ),
            )),
            None => findings.push(finding(
                CODE_OUTSIDE,
                place(),
                format!("{what} of what is not one plain string; `lint-unsafe` cannot follow it"),
            )),
        };
        match attribute {
            None => {
                let after_hash = previous.is_some_and(|t| is_punct(text, t, "#"))
                    || (previous.is_some_and(|t| is_punct(text, t, "!"))
                        && index
                            .checked_sub(2)
                            .and_then(|i| code.get(i))
                            .is_some_and(|t| is_punct(text, t, "#")));
                if is_punct(text, token, "[") && after_hash {
                    attribute = Some(0);
                }
            }
            Some(depth) => {
                if opens(text, token) {
                    attribute = Some(depth + 1);
                } else if closes(text, token) {
                    attribute = depth.checked_sub(1);
                } else if is_word(text, token, "path")
                    && next(1).is_some_and(|t| is_punct(text, t, "="))
                    && previous.is_some_and(|t| is_punct(text, t, "[") || is_punct(text, t, ","))
                {
                    judge("`#[path]`", next(2));
                }
            }
        }
        if is_word(text, token, "include") && next(1).is_some_and(|t| is_punct(text, t, "!")) {
            let plain =
                next(2).is_some_and(|t| opens(text, t)) && next(4).is_some_and(|t| closes(text, t));
            judge("`include!`", next(3).filter(|_| plain));
        }
    }
    findings
}

/// A lint table as `tool.lint` and the entry that sets it.
fn lints_of(table: Option<&Table>) -> BTreeMap<String, &toml::Entry> {
    let mut lints = BTreeMap::new();
    for tool in table
        .map(|table| table.entries.as_slice())
        .unwrap_or_default()
    {
        for lint in tool
            .value
            .as_table()
            .map(|table| table.entries.as_slice())
            .unwrap_or_default()
        {
            lints.insert(format!("{}.{}", tool.key, lint.key), lint);
        }
    }
    lints
}

/// Whether two values say the same, whatever the order of a table's keys
/// and the lines they stand on.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Table(a), Value::Table(b)) => {
            a.entries.len() == b.entries.len()
                && a.entries.iter().all(|entry| {
                    b.get(&entry.key)
                        .is_some_and(|other| same(&entry.value, other))
                })
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (a, b) => a == b,
    }
}

/// A value as it is written in a manifest.
fn written(value: &Value) -> String {
    match value {
        Value::String(text) => format!("{text:?}"),
        Value::Integer(number) => number.to_string(),
        Value::Boolean(value) => value.to_string(),
        Value::Other(word) => word.clone(),
        Value::Array(values) => {
            let values: Vec<String> = values.iter().map(written).collect();
            format!("[{}]", values.join(", "))
        }
        Value::Table(table) => {
            let entries: Vec<String> = table
                .entries
                .iter()
                .map(|entry| format!("{} = {}", entry.key, written(&entry.value)))
                .collect();
            format!("{{ {} }}", entries.join(", "))
        }
    }
}

/// The lint of the workspace that the four crates cannot take.
const FORBIDDING: &str = "rust.unsafe_code";

/// Whether the workspace's lints forbid unsafe code; if not, the line to
/// name.
fn workspace_forbids(lints: Option<&Table>) -> Result<(), usize> {
    let rust = lints.and_then(|lints| lints.table("rust")).ok_or(1usize)?;
    let entry = rust.entry("unsafe_code").ok_or(rust.line.max(1))?;
    let level = match &entry.value {
        Value::Table(table) => table.get("level"),
        value => Some(value),
    };
    if level.and_then(Value::as_str) == Some("forbid") {
        Ok(())
    } else {
        Err(entry.line)
    }
}

/// The findings on the manifest of the crate `dir`.
fn manifest_findings(
    facts: &Facts,
    dir: &str,
    workspace: Option<&Table>,
    allowed: bool,
) -> Vec<Finding> {
    let path = manifest_path(dir);
    let at = |line: usize| format!("{path}:{line}");
    let Some(text) = facts.text(&path) else {
        return vec![finding(CODE_PLACE, at(1), "the crate has no manifest")];
    };
    let manifest = match toml::parse(text) {
        Ok(manifest) => manifest,
        Err(error) => {
            return vec![finding(
                CODE_PLACE,
                at(1),
                format!("not a manifest: {error}"),
            )];
        }
    };
    let lints = manifest.table("lints");
    let inherits = lints.and_then(|lints| lints.get("workspace")) == Some(&Value::Boolean(true));
    if !allowed {
        if inherits {
            return Vec::new();
        }
        return vec![finding(
            CODE_PLACE,
            at(1),
            "the crate does not take the workspace's lints: `[lints]` lacks `workspace = true`",
        )];
    }
    // With `workspace = true` one of the four crates takes `unsafe_code =
    // "forbid"` as well; then the compiler rejects its `unsafe`, and the
    // lints cannot differ.
    if inherits {
        return Vec::new();
    }
    let differs = |line: usize, what: String| {
        finding(
            CODE_LINTS,
            at(line),
            format!("the crate's lints are not the workspace's without `{FORBIDDING}`: {what}"),
        )
    };
    let wanted = lints_of(workspace);
    let own = lints_of(lints);
    let mut findings = Vec::new();
    for (name, entry) in &wanted {
        if name == FORBIDDING {
            continue;
        }
        match own.get(name) {
            None => findings.push(differs(
                1,
                format!("`{name} = {}` is missing", written(&entry.value)),
            )),
            Some(mine) if !same(&mine.value, &entry.value) => findings.push(differs(
                mine.line,
                format!(
                    "`{name}` is `{}` here and `{}` in the workspace",
                    written(&mine.value),
                    written(&entry.value)
                ),
            )),
            Some(_) => {}
        }
    }
    for (name, entry) in &own {
        if name == FORBIDDING || !wanted.contains_key(name) {
            findings.push(differs(
                entry.line,
                format!("`{name}` is not a lint of the workspace"),
            ));
        }
    }
    findings
}

/// The directory of the test-support crate that nothing shipping may
/// reach, and the name of its package.
const RUNTIME_DIR: &str = "tools/testrt";
const RUNTIME: &str = "testrt";

/// The package of the fuzz targets (phase plan E0, 2.10), the one crate
/// whose `[dependencies]` may name `testrt`.
const FUZZ_DIR: &str = "tools/fuzz";

/// The directory whose crates do not ship.
const TOOLS: &str = "tools/";

/// A dependency of a crate, as far as `US003` reads it.
struct Edge {
    /// The line of the declaration.
    line: usize,
    /// The kind of the table it stands in.
    kind: Kind,
    /// That table, as its header names it.
    table: String,
    /// The crate it names, by directory; `None` for one outside the tree.
    to: Option<String>,
    /// Why its `path` cannot be followed, if it has one that cannot.
    lost: Option<String>,
}

/// The directory a `path` names, relative to the root of the tree; `None`
/// when it leaves the tree. A relative path is read from `base`, the
/// directory of the manifest it is written in. An absolute one is read
/// from the root of the file system and is inside the tree when it lies
/// below one of `roots`, the absolute paths of the tree. Both are read as
/// written: no symbolic link is resolved.
fn place_of(base: &str, path: &str, roots: &[&str]) -> Option<String> {
    if !path.starts_with('/') {
        return normal(&format!("{base}/{path}")).map(|parts| parts.join("/"));
    }
    let parts = normal(path)?;
    roots.iter().find_map(|root| {
        let root = normal(root)?;
        parts
            .strip_prefix(root.as_slice())
            .map(|rest| rest.join("/"))
    })
}

/// The `path` of a declaration in the manifest of `dir`, as written, and
/// where it leads (see `place_of`); `None` for a declaration without one.
/// What a declaration takes from the workspace is read from there.
fn path_of<'a>(
    dir: &'a str,
    declaration: &'a Declaration,
    shared: &'a [Declaration],
    roots: &[&str],
) -> Option<(&'a str, Option<String>)> {
    let (declared, base) = declared_in(dir, declaration, shared)?;
    let path = declared.path.as_deref()?;
    Some((path, place_of(base, path, roots)))
}

/// The declaration that says what `declaration` in the manifest of `dir`
/// names, and the directory its `path` is read from: itself, or the one of
/// the same key in `[workspace.dependencies]`.
fn declared_in<'a>(
    dir: &'a str,
    declaration: &'a Declaration,
    shared: &'a [Declaration],
) -> Option<(&'a Declaration, &'a str)> {
    if declaration.inherited {
        let shared = shared.iter().find(|shared| shared.key == declaration.key)?;
        Some((shared, ""))
    } else {
        Some((declaration, dir))
    }
}

/// A declaration in the manifest of `dir` as an edge.
fn edge_of(
    dir: &str,
    declaration: &Declaration,
    shared: &[Declaration],
    names: &BTreeMap<String, String>,
    crates: &Crates,
    roots: &[&str],
) -> Edge {
    let cannot = "`lint-unsafe` cannot tell what the crate reaches";
    let key = &declaration.key;
    let place = path_of(dir, declaration, shared, roots);
    let lost = match &place {
        Some((path, None)) => Some(format!(
            "the dependency `{key}` has the path `{path}`, which leaves the tree; {cannot}"
        )),
        Some((path, Some(to))) if !crates.0.contains(to) => Some(format!(
            "the dependency `{key}` has the path `{path}`, but no manifest of a package was \
             read at `{}`; {cannot}",
            shown(to)
        )),
        _ => None,
    };
    let package = declared_in(dir, declaration, shared).map(|(declared, _)| &declared.package);
    let to = if package.is_some_and(|package| package == RUNTIME) {
        Some(RUNTIME_DIR.to_string())
    } else {
        match place {
            Some((_, to)) => to,
            None => package.and_then(|package| names.get(package).cloned()),
        }
    };
    Edge {
        line: declaration.line,
        kind: declaration.kind,
        table: declaration.table.clone(),
        to,
        lost,
    }
}

/// The dependencies of every crate, by directory; for a manifest that
/// cannot be read, the finding that says so.
fn edges_of(
    facts: &Facts,
    crates: &Crates,
    shared: &[Declaration],
    roots: &[&str],
) -> BTreeMap<String, Result<Vec<Edge>, Finding>> {
    let manifests: Vec<(&String, Result<manifest::Manifest, manifest::ManifestError>)> = crates
        .0
        .iter()
        .filter_map(|dir| {
            // A text that is no TOML at all is a finding of its own
            // (`US001`, "not a manifest") and is not named twice.
            let text = facts.text(&manifest_path(dir))?;
            toml::parse(text).ok()?;
            Some((dir, manifest::parse(text)))
        })
        .collect();
    let names: BTreeMap<String, String> = manifests
        .iter()
        .filter_map(|(dir, manifest)| {
            let name = manifest.as_ref().ok()?.name.clone()?;
            Some((name, (*dir).clone()))
        })
        .collect();
    manifests
        .into_iter()
        .map(|(dir, manifest)| {
            let edges = match manifest {
                Ok(manifest) => Ok(manifest
                    .declarations
                    .iter()
                    .map(|declaration| edge_of(dir, declaration, shared, &names, crates, roots))
                    .collect()),
                Err(error) => Err(finding(
                    CODE_REACH,
                    format!("{}:{}", manifest_path(dir), error.line),
                    format!("the dependencies cannot be read: {}", error.text),
                )),
            };
            (dir.clone(), edges)
        })
        .collect()
}

/// The way from the crate `from` to `testrt` over dependencies that are
/// not dev-dependencies: the line of its first step and the crates on it.
fn way_to_runtime(
    edges: &BTreeMap<String, Result<Vec<Edge>, Finding>>,
    from: &str,
) -> Option<(usize, Vec<String>)> {
    let built = |dir: &str| -> Vec<&Edge> {
        match edges.get(dir) {
            Some(Ok(edges)) => edges.iter().filter(|edge| edge.kind != Kind::Dev).collect(),
            _ => Vec::new(),
        }
    };
    let mut seen = BTreeSet::from([from.to_string()]);
    // Each crate reached, with the line of the first step and the way.
    let mut reached: Vec<(usize, Vec<String>)> = Vec::new();
    for edge in built(from) {
        if let Some(to) = &edge.to
            && seen.insert(to.clone())
        {
            reached.push((edge.line, vec![from.to_string(), to.clone()]));
        }
    }
    let mut next = 0;
    while let Some((line, way)) = reached.get(next).cloned() {
        next += 1;
        let Some(here) = way.last() else { continue };
        if here == RUNTIME_DIR {
            return Some((line, way));
        }
        for edge in built(here) {
            if let Some(to) = &edge.to
                && seen.insert(to.clone())
            {
                let mut longer = way.clone();
                longer.push(to.clone());
                reached.push((line, longer));
            }
        }
    }
    None
}

/// The findings on what the crate `dir` depends on.
fn reach_findings(edges: &BTreeMap<String, Result<Vec<Edge>, Finding>>, dir: &str) -> Vec<Finding> {
    let own = match edges.get(dir) {
        Some(Ok(own)) => own,
        Some(Err(unread)) => return vec![unread.clone()],
        None => return Vec::new(),
    };
    let manifest = manifest_path(dir);
    let at = |line: usize| format!("{manifest}:{line}");
    let mut findings = Vec::new();
    for edge in own {
        if let Some(lost) = &edge.lost {
            findings.push(finding(CODE_REACH, at(edge.line), lost));
        }
        // The one exception: the fuzz targets are built on `testrt`.
        let excepted = dir == FUZZ_DIR && edge.table == "dependencies";
        // `testrt` is not judged for naming itself.
        if dir != RUNTIME_DIR
            && !excepted
            && edge.kind != Kind::Dev
            && edge.to.as_deref() == Some(RUNTIME_DIR)
        {
            findings.push(finding(
                CODE_REACH,
                at(edge.line),
                format!(
                    "`{RUNTIME}` is declared in `[{}]`; it is test support and may be a \
                     dev-dependency only",
                    edge.table
                ),
            ));
        }
    }
    if dir != RUNTIME_DIR
        && !dir.starts_with(TOOLS)
        && let Some((line, way)) = way_to_runtime(edges, dir)
    {
        let way: Vec<&str> = way.iter().map(|dir| shown(dir)).collect();
        findings.push(finding(
            CODE_REACH,
            at(line),
            format!(
                "{} is outside `tools/` and reaches `{RUNTIME}` ({}); nothing that ships may \
                 depend on it",
                called(dir),
                way.join(" -> ")
            ),
        ));
    }
    findings
}

/// Whether a member of the workspace is written as a pattern.
fn is_pattern(member: &str) -> bool {
    member.contains(['*', '?', '['])
}

/// The members the workspace manifest names: the line they stand on and
/// each as written.
fn members_of(workspace: Option<&Table>) -> (usize, Vec<&str>) {
    let entry = workspace.and_then(|workspace| workspace.entry("members"));
    let names = entry
        .and_then(|entry| entry.value.as_array())
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    // mutant-equivalent: (replace 1 with 0) the line is named only for a member, and without the entry there is none.
    (entry.map_or(1, |entry| entry.line), names)
}

/// Whether a member names the root of the tree, as `.` does.
fn is_root(member: &str) -> bool {
    !is_pattern(member)
        && !member.starts_with('/')
        && normal(member).is_some_and(|parts| parts.is_empty())
}

/// A member as a directory relative to the root; `None` for a pattern, for
/// a path that leaves the root and for the root itself.
fn member_dir(member: &str) -> Option<String> {
    if is_pattern(member) || member.starts_with('/') {
        return None;
    }
    normal(member)
        .map(|parts| parts.join("/"))
        .filter(|dir| !dir.is_empty())
}

/// The findings on the Rust sources and manifests in `facts`: first those
/// on the workspace, then those on each crate in the order of its
/// directory, the manifest before the sources, these by path and line.
pub fn check(facts: &Facts, roots: &[&str]) -> Vec<Finding> {
    inspect(facts, roots, Policy::Strict(&ALLOWED), true)
}

/// How a workspace controls unsafe Rust. Paths name crate directories.
#[derive(Clone, Copy)]
pub enum Policy<'a> {
    /// Require workspace lint inheritance and cited safety reviews.
    Strict(&'a [&'a str]),
    /// Permit unsafe code in the listed crates with a safety comment.
    Source(&'a [&'a str]),
    /// Require safety comments on unsafe blocks and impls outside the listed crates.
    Operations(&'a [&'a str]),
}

/// Audit unsafe placements and comments. Strict mode adds workspace lint,
/// source containment and test-runtime dependency checks.
pub fn audit(
    root: &Path,
    policy: Policy<'_>,
    cite_tests: bool,
) -> Result<Vec<Finding>, XtaskError> {
    let (facts, roots) = read_tree(root)?;
    let roots: Vec<_> = roots.iter().map(String::as_str).collect();
    Ok(inspect(&facts, &roots, policy, cite_tests))
}

fn inspect(facts: &Facts, roots: &[&str], policy: Policy<'_>, cite_tests: bool) -> Vec<Finding> {
    let strict = matches!(policy, Policy::Strict(_));
    let Some(text) = facts.text(WORKSPACE_MANIFEST) else {
        return vec![finding(
            CODE_PLACE,
            format!("{WORKSPACE_MANIFEST}:1"),
            "the workspace has no manifest",
        )];
    };
    let root = match toml::parse(text) {
        Ok(root) => root,
        Err(error) => {
            return vec![finding(
                CODE_PLACE,
                format!("{WORKSPACE_MANIFEST}:1"),
                format!("not a manifest: {error}"),
            )];
        }
    };
    let workspace = root.table("workspace");
    let lints = workspace.and_then(|workspace| workspace.table("lints"));
    let mut findings = Vec::new();
    if strict && let Err(line) = workspace_forbids(lints) {
        findings.push(finding(
            CODE_PLACE,
            format!("{WORKSPACE_MANIFEST}:{line}"),
            "the workspace does not forbid unsafe code: `[workspace.lints.rust]` lacks \
             `unsafe_code = \"forbid\"`",
        ));
    }
    let mut dirs = manifest_dirs(facts, Some(&root));
    let (line, members) = members_of(workspace);
    for member in members {
        match member_dir(member) {
            Some(dir) => {
                dirs.insert(dir);
            }
            // The root itself, which is a crate when it has a package.
            None if is_root(member) => {}
            None if GATHERED.iter().any(|g| member == format!("{g}/*")) => {}
            None => {
                // A pattern, an absolute path, or one that leaves the root.
                let (what, how) = if is_pattern(member) {
                    ("is a pattern", "by name only")
                } else {
                    ("is no relative path inside the tree", "by such a path only")
                };
                findings.push(finding(
                    CODE_PLACE,
                    format!("{WORKSPACE_MANIFEST}:{line}"),
                    format!(
                        "the member `{member}` {what}; `lint-unsafe` reads members outside \
                         `crates/` and `tools/` {how}"
                    ),
                ));
            }
        }
    }
    let crates = Crates(dirs);
    let shared = shared_of(text);
    let edges = edges_of(facts, &crates, &shared, roots);
    for dir in &crates.0 {
        let name = if dir.is_empty() { "." } else { dir.as_str() };
        let (allowed, permitted) = match policy {
            Policy::Strict(list) | Policy::Source(list) => (list.contains(&name), list),
            Policy::Operations(exempt) if exempt.contains(&name) => continue,
            Policy::Operations(_) => (true, &[][..]),
        };
        if strict {
            findings.extend(manifest_findings(facts, dir, lints, allowed));
            findings.extend(reach_findings(&edges, dir));
        }
        let tests = if allowed && cite_tests {
            tests_of(facts, &crates, dir)
        } else {
            BTreeSet::new()
        };
        let prefix = prefix_of(dir);
        for path in crates.files(facts, dir, &prefix) {
            let Some(text) = facts.text(path).filter(|_| path.ends_with(".rs")) else {
                continue;
            };
            let tokens = rustlex::tokens(text);
            let code = code_of(&tokens);
            let lines = Lines::of(text);
            let is_root = ROOTS
                .iter()
                .any(|root| path.strip_prefix(&prefix) == Some(root));
            if strict && !allowed && is_root && !forbids_unsafe(text, &code) {
                findings.push(finding(
                    CODE_PLACE,
                    format!("{path}:1"),
                    "the crate root lacks `#![forbid(unsafe_code)]`",
                ));
            }
            let mut found = if strict {
                outside_findings(&crates, dir, path, text, &code, &lines)
            } else {
                Vec::new()
            };
            for (at, token) in tokens.iter().enumerate() {
                if !is_word(text, token, "unsafe") {
                    continue;
                }
                if matches!(policy, Policy::Operations(_)) {
                    let next = tokens
                        .iter()
                        .skip(at + 1)
                        .find(|t| !t.kind.is_trivia() && !is_doc(t));
                    if !next.is_some_and(|t| is_punct(text, t, "{") || is_word(text, t, "impl")) {
                        continue;
                    }
                }
                let place = format!("{path}:{}", lines.line(token.span.start));
                if allowed {
                    found.extend(allowed_findings(
                        text,
                        &tokens,
                        at,
                        &place,
                        cite_tests.then_some(&tests),
                    ));
                } else {
                    found.push(finding(
                        CODE_PLACE,
                        place,
                        format!(
                            "`unsafe` in {}; it may stand only in {}",
                            called(dir),
                            allowed_list(permitted)
                        ),
                    ));
                }
            }
            findings.extend(found);
        }
    }
    findings
}

/// The directories of `facts` that hold a manifest, and the root when the
/// workspace's own manifest `root` has a package: that package is a crate,
/// and its directory is the root.
fn manifest_dirs(facts: &Facts, root: Option<&Table>) -> BTreeSet<String> {
    let mut dirs: BTreeSet<String> = facts
        .files
        .keys()
        .filter_map(|path| path.strip_suffix("/Cargo.toml"))
        .map(str::to_string)
        .collect();
    if root.is_some_and(|root| root.table("package").is_some()) {
        dirs.insert(String::new());
    }
    dirs
}

/// The crates of the tree in `facts`, as [`check`] knows them: every
/// directory with a manifest, the package of the workspace's own manifest,
/// and every member the workspace names. A workspace manifest that is
/// missing or cannot be read (`US001` says so) names nothing.
pub(crate) fn crates_of(facts: &Facts) -> Crates {
    let root = facts
        .text(WORKSPACE_MANIFEST)
        .and_then(|text| toml::parse(text).ok());
    let mut dirs = manifest_dirs(facts, root.as_ref());
    let Some(root) = root else {
        return Crates(dirs);
    };
    let (_, members) = members_of(root.table("workspace"));
    dirs.extend(members.into_iter().filter_map(member_dir));
    Crates(dirs)
}

/// The directories whose every file is read, whatever the workspace names.
const GATHERED: [&str; 2] = ["crates", "tools"];

/// The directories of a package in the root of the tree that are read.
/// The root itself is not read at depth: it holds the build directory and
/// trees that are not ours. A target the package keeps elsewhere is still
/// under the workspace's `unsafe_code = "forbid"`, which the package must
/// take (`US001`).
const ROOT_PACKAGE: [&str; 4] = ["src", "tests", "benches", "examples"];

/// The absolute path of the tree with symbolic links resolved, which is
/// how `cargo xtask` hands its root on; when that cannot be had, the path
/// made absolute as it is written. An absolute `path` of a manifest is
/// compared with it as text, so one that spells the tree through a
/// symbolic link is reported as leaving the tree: a finding too many
/// rather than a crate unread. (`run::root` has resolved the links before
/// this is called, so resolving here changes nothing in the program; it
/// keeps the promise for any other caller of `findings`.)
fn roots_of(root: &Path) -> Vec<String> {
    root.canonicalize()
        .or_else(|_| std::path::absolute(root))
        .ok()
        .as_deref()
        .and_then(Path::to_str)
        .map(str::to_string)
        .into_iter()
        .collect()
}

/// The directories the manifests in `facts` name as crates: the members
/// of the workspace and what the `path` dependencies lead to.
fn named_dirs(facts: &Facts, roots: &[&str]) -> BTreeSet<String> {
    let workspace = facts.text(WORKSPACE_MANIFEST);
    let mut dirs: BTreeSet<String> = workspace
        .and_then(|text| toml::parse(text).ok())
        .map(|root| {
            members_of(root.table("workspace"))
                .1
                .into_iter()
                .filter_map(member_dir)
                .collect()
        })
        .unwrap_or_default();
    let shared = workspace.map(shared_of).unwrap_or_default();
    for (path, _) in facts.below("") {
        let dir = match path.strip_suffix("Cargo.toml") {
            Some("") => "",
            Some(dir) if dir.ends_with('/') => dir.trim_end_matches('/'),
            _ => continue,
        };
        let Some(manifest) = facts.text(path).and_then(|text| manifest::parse(text).ok()) else {
            continue;
        };
        for declaration in &manifest.declarations {
            if let Some((_, Some(to))) = path_of(dir, declaration, &shared, roots) {
                dirs.insert(to);
            }
        }
    }
    dirs
}

/// The dependencies `[workspace.dependencies]` declares in the manifest
/// `text`.
fn shared_of(text: &str) -> Vec<Declaration> {
    manifest::parse(text)
        .ok()
        .and_then(|root| root.workspace)
        .map(|workspace| workspace.declarations)
        .unwrap_or_default()
}

/// Whether the directory `dir` is one of `gathered` or lies below one.
fn covered(gathered: &[String], dir: &str) -> bool {
    gathered.iter().any(|known| {
        dir.strip_prefix(known.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// The findings of `cargo xtask lint-unsafe` on the tree below `root`.
pub fn findings(root: &Path) -> Result<Vec<Finding>, XtaskError> {
    let (facts, roots) = read_tree(root)?;
    let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
    Ok(check(&facts, &roots))
}

/// The manifests and Rust files of the crates of the tree below `root`,
/// and the absolute paths by which the tree is known ([`roots_of`]).
pub(crate) fn read_tree(root: &Path) -> Result<(Facts, Vec<String>), XtaskError> {
    let mut facts = Facts::default();
    let read = |path: &str| path.ends_with(".rs") || path.ends_with("Cargo.toml");
    // The root itself: its manifest and, for a package there, its Rust
    // files.
    let mut top = Facts::default();
    gather(&mut top, root, ".", false, &read)?;
    let is_package = top
        .text("./Cargo.toml")
        .and_then(|text| toml::parse(text).ok())
        .is_some_and(|manifest| manifest.table("package").is_some());
    for (path, bytes) in top.files {
        let Some(name) = path.strip_prefix("./") else {
            continue;
        };
        if name == WORKSPACE_MANIFEST || (is_package && name.ends_with(".rs")) {
            facts.files.insert(name.to_string(), bytes);
        }
    }
    // What has been read at depth.
    let mut gathered: Vec<String> = Vec::new();
    let mut wanted: Vec<String> = GATHERED.iter().map(ToString::to_string).collect();
    if is_package {
        wanted.extend(ROOT_PACKAGE.iter().map(ToString::to_string));
    }
    let owned = roots_of(root);
    let roots: Vec<&str> = owned.iter().map(String::as_str).collect();
    // Reading a crate may show further ones, so this goes on until the
    // manifests name no directory that has not been read. It ends: every
    // turn reads at least one directory more, and a manifest names only
    // finitely many.
    while !wanted.is_empty() {
        for directory in std::mem::take(&mut wanted) {
            if covered(&gathered, &directory) {
                continue;
            }
            // A path that names a file, or nothing, has no crate to read;
            // the check then says that no manifest was read there.
            if root.join(&directory).is_dir() {
                gather(&mut facts, root, &directory, true, &read)?;
            }
            gathered.push(directory);
        }
        wanted = named_dirs(&facts, &roots)
            .into_iter()
            // The root is never read at depth; see `ROOT_PACKAGE`.
            .filter(|dir| !dir.is_empty() && !covered(&gathered, dir))
            .collect();
    }
    Ok((facts, owned))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    const FORBID: &str = "#![forbid(unsafe_code)]\n";

    /// The directory of the tree in the fixtures, as absolute paths name it.
    const ROOT: &str = "/work/tree";

    /// A workspace manifest that forbids unsafe code and has two other
    /// lints.
    const WORKSPACE: &str = "\
[workspace]
members = []

[workspace.lints.rust]
missing_docs = \"deny\"
unsafe_code = \"forbid\"

[workspace.lints.clippy]
unwrap_used = \"deny\"
";

    /// The manifest of a crate that takes the workspace's lints.
    const INHERITS: &str = "[lints]\nworkspace = true\n";

    /// The manifest of a crate that repeats the lints of `WORKSPACE`
    /// without `unsafe_code`.
    const OWN: &str =
        "[lints.rust]\nmissing_docs = \"deny\"\n\n[lints.clippy]\nunwrap_used = \"deny\"\n";

    /// The findings on a tree of these files, as the lines a run prints.
    /// Each directory named with a `Cargo.toml` is a crate. A crate's
    /// manifest given as `""` is the one that passes: `OWN` for the four
    /// named crates, `INHERITS` for every other. The workspace's manifest
    /// is `WORKSPACE` unless the files give one.
    fn lines(files: &[(&str, &str)]) -> Vec<String> {
        let mut facts = Facts::default();
        facts
            .files
            .insert("Cargo.toml".to_string(), WORKSPACE.as_bytes().to_vec());
        for (path, text) in files {
            let text = match path.strip_suffix("/Cargo.toml") {
                Some(dir) if text.is_empty() && ALLOWED.contains(&dir) => OWN,
                Some(_) if text.is_empty() => INHERITS,
                _ => text,
            };
            facts
                .files
                .insert((*path).to_string(), text.as_bytes().to_vec());
        }
        check(&facts, &[ROOT])
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    /// A crate `dir` whose library is `lib`.
    fn one<'a>(manifest: &'a str, path: &'a str, lib: &'a str) -> [(&'a str, &'a str); 2] {
        [(manifest, ""), (path, lib)]
    }

    const COMMENTED: &str = "\
pub fn first(bytes: &[u8]) -> u8 {
    // SAFETY: the caller's slice is not empty. test: first_reads_byte_0
    unsafe { *bytes.as_ptr() }
}

#[test]
fn first_reads_byte_0() {
    assert_eq!(first(&[7]), 7);
}
";

    // spec: rules:never-broken:6
    // CLAUDE.md, "Rules that are never broken", rule 7: "`unsafe` only in
    // `pdf-simd`, `pdf-env` (mmap, platform calls), `ffi`, and
    // the test-support crate `tools/testrt`". Rejecting fixture of US001
    // (phase plan E0, 4.9: "`unsafe` in a tool crate"): the finding names
    // the file and the line of the keyword.
    #[test]
    fn unsafe_in_a_tool_crate_is_us001() {
        let lib = "#![forbid(unsafe_code)]\n\npub fn f(p: *const u8) -> u8 {\n    // SAFETY: fine. test: t\n    unsafe { *p }\n}\n\n#[test]\nfn t() {}\n";
        assert_eq!(
            lines(&one("tools/a/Cargo.toml", "tools/a/src/lib.rs", lib)),
            [
                "US001 tools/a/src/lib.rs:5: `unsafe` in tools/a; it may stand only in \
              crates/pdf-simd, crates/pdf-env, crates/ffi and tools/testrt"
            ]
        );
    }

    // spec: rules:never-broken:6
    // CLAUDE.md, rule 7, as above. An engine crate that is not one of the
    // three is rejected like a tool; each of the four named crates is
    // accepted with the same text (accepting fixture of US001).
    #[test]
    fn unsafe_is_accepted_in_the_four_named_crates_only() {
        for dir in ALLOWED {
            let manifest = format!("{dir}/Cargo.toml");
            let path = format!("{dir}/src/lib.rs");
            assert_eq!(lines(&one(&manifest, &path, COMMENTED)), [""; 0], "{dir}");
        }
        for dir in [
            "crates/pdf-io",
            "crates/pdf-env2",
            "tools/testrt-extra",
            "tools/pdf-env",
        ] {
            let manifest = format!("{dir}/Cargo.toml");
            let path = format!("{dir}/src/lib.rs");
            let lib = format!("{FORBID}{COMMENTED}");
            let found = lines(&one(&manifest, &path, &lib));
            assert_eq!(found.len(), 1, "{dir}: {found:?}");
            assert!(
                found[0].starts_with(&format!("US001 {path}:4: `unsafe` in {dir};")),
                "{found:?}"
            );
        }
    }

    // spec: rules:never-broken:6
    // CLAUDE.md, rule 7. Every file of a crate counts, its tests, benches
    // and fuzz targets included, and every keyword is reported, in the
    // order of path and line.
    #[test]
    fn every_unsafe_in_every_file_of_a_crate_is_reported_in_order() {
        let found = lines(&[
            ("tools/a/Cargo.toml", ""),
            ("tools/a/src/lib.rs", FORBID),
            (
                "tools/a/tests/it.rs",
                "#[test]\nfn t() {\n    unsafe { f() };\n    let x = unsafe { g() };\n}\n",
            ),
            ("tools/a/benches/b.rs", "unsafe impl Send for X {}\n"),
            ("tools/a/fuzz/f.rs", "\n\nunsafe extern \"C\" {}\n"),
            ("tools/a/src/deep/er.rs", "unsafe fn f() {}\n"),
        ]);
        let places: Vec<&str> = found
            .iter()
            .map(|line| line.split(": ").next().unwrap())
            .collect();
        assert_eq!(
            places,
            [
                "US001 tools/a/benches/b.rs:1",
                "US001 tools/a/fuzz/f.rs:3",
                "US001 tools/a/src/deep/er.rs:1",
                "US001 tools/a/tests/it.rs:3",
                "US001 tools/a/tests/it.rs:4",
            ]
        );
    }

    // spec: rules:never-broken:6
    // CLAUDE.md, rule 7: the rule is about the keyword. The word in a
    // string, a raw string, a comment, a doc comment, a longer name or a
    // raw identifier is not the keyword (accepting fixture of US001).
    #[test]
    fn the_word_outside_the_keyword_is_no_finding() {
        let lib = "#![forbid(unsafe_code)]\n//! Has no unsafe code.\n// unsafe { }\n/* unsafe */\n/// unsafe\npub fn unsafe_code() -> &'static str {\n    let not_unsafe = r#\"unsafe { }\"#;\n    let r#unsafe = \"unsafe\";\n    let _ = (not_unsafe, r#unsafe);\n    \"unsafe\"\n}\n";
        assert_eq!(
            lines(&one("tools/a/Cargo.toml", "tools/a/src/lib.rs", lib)),
            [""; 0]
        );
    }

    // spec: rules:never-broken:7
    // CLAUDE.md, rule 7: "Every other crate has `#![forbid(unsafe_code)]`."
    // Rejecting fixture: a library root and a program root without the
    // attribute are each a finding at the file's first line; the four
    // named crates need none.
    #[test]
    fn a_crate_root_without_the_forbid_attribute_is_us001() {
        assert_eq!(
            lines(&[
                ("tools/a/Cargo.toml", ""),
                ("tools/a/src/lib.rs", "pub fn f() {}\n"),
                ("tools/a/src/main.rs", "fn main() {}\n"),
                ("tools/a/src/other.rs", "pub fn g() {}\n"),
                ("tools/a/tests/it.rs", "#[test]\nfn t() {}\n"),
                ("crates/pdf-io/Cargo.toml", ""),
                ("crates/pdf-io/src/lib.rs", ""),
                ("crates/pdf-env/Cargo.toml", ""),
                ("crates/pdf-env/src/lib.rs", "pub fn f() {}\n"),
            ]),
            [
                "US001 crates/pdf-io/src/lib.rs:1: the crate root lacks `#![forbid(unsafe_code)]`",
                "US001 tools/a/src/lib.rs:1: the crate root lacks `#![forbid(unsafe_code)]`",
                "US001 tools/a/src/main.rs:1: the crate root lacks `#![forbid(unsafe_code)]`",
            ]
        );
    }

    // spec: rules:never-broken:7
    // CLAUDE.md, rule 7, as above. Accepting fixture: the attribute after
    // comments and other attributes, with other lints beside it, and with
    // white space inside it. Rejecting: what is not that attribute (`deny`
    // can be overridden further down; an outer attribute applies to one
    // item; `cfg_attr` applies only sometimes; text in a comment or a
    // string applies never).
    #[test]
    fn only_the_inner_forbid_attribute_counts() {
        for good in [
            "//! Docs.\n#![deny(missing_docs)]\n#![forbid(unsafe_code)]\n",
            "#![forbid(missing_docs, unsafe_code)]\n",
            "#! [ forbid ( unsafe_code , ) ]\n",
            "#![forbid(unsafe_code, reason = \"rule 7\")]\n",
        ] {
            assert_eq!(
                lines(&one("tools/a/Cargo.toml", "tools/a/src/lib.rs", good)),
                [""; 0],
                "{good}"
            );
        }
        for bad in [
            "#![deny(unsafe_code)]\n",
            "#[forbid(unsafe_code)]\nfn f() {}\n",
            "#![cfg_attr(test, forbid(unsafe_code))]\n",
            "// #![forbid(unsafe_code)]\n",
            "const A: &str = \"#![forbid(unsafe_code)]\";\n",
            "#![forbid(missing_docs)]\n",
            "#![forbid(unsafe_op_in_unsafe_fn)]\n",
            // Review of A10, item 7: a lint of another tool, a path that
            // only begins or ends with the name, and the attribute as the
            // argument of a macro or inside any bracket.
            "#![forbid(clippy::unsafe_code)]\n",
            "#![forbid(missing_docs, clippy::unsafe_code)]\n",
            "#![forbid(unsafe_code::other)]\n",
            "#![forbid(not(unsafe_code))]\n",
            "m!( #![forbid(unsafe_code)] );\n",
            "m![ #![forbid(unsafe_code)] ];\n",
            "m! { #![forbid(unsafe_code)] }\n",
            "#![forbid(unsafe_code) other]\n",
        ] {
            assert_eq!(
                lines(&one("tools/a/Cargo.toml", "tools/a/src/lib.rs", bad)),
                ["US001 tools/a/src/lib.rs:1: the crate root lacks `#![forbid(unsafe_code)]`"],
                "{bad}"
            );
        }
    }

    // spec: rules:never-broken:8
    // CLAUDE.md, rule 7: "Each `unsafe` block has a `// SAFETY:` comment
    // and a test that runs under Miri or a sanitizer." Rejecting fixture
    // of US002 (phase plan E0, 4.9: "`unsafe` in `pdf-env` without
    // `// SAFETY:`").
    #[test]
    fn unsafe_without_a_safety_comment_is_us002() {
        let lib = "pub fn first(bytes: &[u8]) -> u8 {\n    unsafe { *bytes.as_ptr() }\n}\n";
        assert_eq!(
            lines(&one(
                "crates/pdf-env/Cargo.toml",
                "crates/pdf-env/src/lib.rs",
                lib
            )),
            [
                "US002 crates/pdf-env/src/lib.rs:2: `unsafe` without a `// SAFETY:` comment \
              directly before its statement or item"
            ]
        );
    }

    // spec: rules:never-broken:8
    // CLAUDE.md, rule 7, as above. Accepting fixture of US002: a block, a
    // block inside a statement that began on an earlier line, an
    // implementation, a foreign block and a function, each with its
    // comment; attributes and doc comments may stand between the two, and
    // the comment may run over several lines.
    #[test]
    fn a_safety_comment_before_the_statement_or_item_is_accepted() {
        let lib = "\
// SAFETY: declarations only. test: t
unsafe extern \"C\" {
    fn f(p: *const u8) -> u8;
}

pub struct X(*const u8);
// SAFETY: the pointer is never read through. test: t
unsafe impl Send for X {}

// SAFETY: the caller keeps `p` valid.
// test: t
/// Reads.
#[inline]
pub unsafe fn read(p: *const u8) -> u8 {
    // SAFETY: as the function's own contract says.
    // It spans
    // three lines. test: t
    let value =
        unsafe { f(p) };
    value
}

#[test]
fn t() {}
";
        assert_eq!(
            lines(&one(
                "crates/pdf-env/Cargo.toml",
                "crates/pdf-env/src/lib.rs",
                lib
            )),
            [""; 0]
        );
    }

    // spec: rules:never-broken:8
    // CLAUDE.md, rule 7, as above (review of A10, item 8). Accepting
    // fixture: the comment on its own lines directly before the expression
    // that holds the `unsafe`, where that expression is the body of a
    // match arm, an argument, or the value of a `let`; and before an item
    // that has an attribute with a comma in it.
    #[test]
    fn a_safety_comment_directly_before_the_expression_is_accepted() {
        let lib = "\
fn f(a: u8) {
    match a {
        0 =>
            // SAFETY: x. test: t
            unsafe { g() },
        _ => {}
    }
    h(
        1,
        // SAFETY: x. test: t
        unsafe { g() },
    );
    k(
        // SAFETY: x.
        // test: t
        unsafe { g() },
    );
    // SAFETY: x. test: t
    let b = h(1, 2) + i[3] + unsafe { g() };
    let c =
        // SAFETY: x. test: t
        unsafe { g() };
}

pub struct X;
// SAFETY: x. test: t
#[cfg(all(test, unix))]
unsafe impl Send for X {}

#[test]
fn t() {}
";
        assert_eq!(
            lines(&one(
                "crates/pdf-env/Cargo.toml",
                "crates/pdf-env/src/lib.rs",
                lib
            )),
            [""; 0]
        );
    }

    // spec: rules:never-broken:8
    // CLAUDE.md, rule 7, as above. The comment belongs to the statement
    // or item it stands directly before: one that stands before an earlier
    // statement, outside the block, or after the keyword does not count,
    // and neither does a comment of another kind or another wording.
    #[test]
    fn a_comment_elsewhere_or_of_another_kind_is_us002() {
        let none = "US002 crates/pdf-env/src/lib.rs:LINE: `unsafe` without a `// SAFETY:` comment directly before its statement or item";
        for (lib, line) in [
            (
                "fn f() {\n    // SAFETY: x. test: t\n    let a = 1;\n    unsafe { g(a) };\n}\n",
                4,
            ),
            (
                "// SAFETY: x. test: t\nfn f() {\n    unsafe { g() };\n}\n",
                3,
            ),
            (
                "fn f() {\n    unsafe { g() }; // SAFETY: x. test: t\n}\n",
                2,
            ),
            (
                "fn f() {\n    unsafe {\n        // SAFETY: x. test: t\n        g()\n    };\n}\n",
                2,
            ),
            (
                "fn f() {\n    /* SAFETY: x. test: t */\n    unsafe { g() };\n}\n",
                3,
            ),
            (
                "fn f() {\n    /// SAFETY: x. test: t\n    unsafe { g() };\n}\n",
                3,
            ),
            (
                "fn f() {\n    // Safety: x. test: t\n    unsafe { g() };\n}\n",
                3,
            ),
            (
                "fn f() {\n    // SAFETY x. test: t\n    unsafe { g() };\n}\n",
                3,
            ),
            (
                "fn f() {\n    // This is SAFETY: x. test: t\n    unsafe { g() };\n}\n",
                3,
            ),
            (
                "fn f() {\n    // SAFETY: x. test: t\n\n    // Another remark.\n    unsafe { g() };\n}\n",
                5,
            ),
            // Review of A10, item 8. The comment ends the statement before.
            (
                "fn f() {\n    g(); // SAFETY: x. test: t\n    unsafe { g() };\n}\n",
                3,
            ),
            // It ends the match arm before.
            (
                "fn f(a: u8) {\n    match a {\n        0 => g(), // SAFETY: x. test: t\n        _ => unsafe { g() },\n    }\n}\n",
                4,
            ),
            // It stands before the match arm before.
            (
                "fn f(a: u8) {\n    match a {\n        // SAFETY: x. test: t\n        0 => g(),\n        _ => unsafe { g() },\n    }\n}\n",
                5,
            ),
            // It stands before the arm itself, not before the expression.
            (
                "fn f(a: u8) {\n    match a {\n        // SAFETY: x. test: t\n        _ => unsafe { g() },\n    }\n}\n",
                4,
            ),
            // It stands before the argument before.
            (
                "fn f() {\n    h(\n        // SAFETY: x. test: t\n        g(),\n        unsafe { g() },\n    );\n}\n",
                5,
            ),
            // It stands in the middle of the expression.
            (
                "fn f() {\n    let a = g()\n        // SAFETY: x. test: t\n        + unsafe { g() };\n}\n",
                4,
            ),
            // It stands inside an earlier part of the expression.
            (
                "fn f() {\n    let a = h(\n        // SAFETY: x. test: t\n        1,\n    ) + unsafe { g() };\n}\n",
                5,
            ),
            // Its first line ends the statement before; the rest alone is
            // no `SAFETY:` comment.
            (
                "fn f() {\n    g(); // SAFETY: x.\n    // test: t\n    unsafe { g() };\n}\n",
                4,
            ),
            // The comment closes another item's body; only `}` lies between.
            (
                "mod m {\n    // SAFETY: x. test: t\n}\nunsafe impl Send for X {}\n",
                4,
            ),
        ] {
            let text = format!("{lib}#[test]\nfn t() {{}}\n");
            assert_eq!(
                lines(&one(
                    "crates/pdf-env/Cargo.toml",
                    "crates/pdf-env/src/lib.rs",
                    &text
                )),
                [none.replace("LINE", &line.to_string())],
                "{lib}"
            );
        }
    }

    // spec: rules:never-broken:8
    // CLAUDE.md, rule 7: "... and a test that runs under Miri or a
    // sanitizer"; phase plan E0, 4.10: "each `// SAFETY:` comment names
    // its test and `lint-unsafe` checks the test exists". Rejecting
    // fixture: a comment that names no test.
    #[test]
    fn a_safety_comment_that_names_no_test_is_us002() {
        for comment in [
            "// SAFETY: the slice is not empty.",
            "// SAFETY: see the tests of this module.",
            "// SAFETY: contest: t",
            "// SAFETY: test:",
        ] {
            let lib = format!(
                "fn f() {{\n    {comment}\n    unsafe {{ g() }};\n}}\n#[test]\nfn t() {{}}\n"
            );
            assert_eq!(
                lines(&one(
                    "crates/pdf-env/Cargo.toml",
                    "crates/pdf-env/src/lib.rs",
                    &lib
                )),
                [
                    "US002 crates/pdf-env/src/lib.rs:3: the `// SAFETY:` comment names no test \
                  (`test: <name>`)"
                ],
                "{comment}"
            );
        }
    }

    // spec: rules:never-broken:8
    // CLAUDE.md, rule 7, and phase plan E0, 4.10, as above. Rejecting
    // fixture: the named test is not a test of this crate (no such
    // function; a function without `#[test]`; a test of another crate).
    // Accepting: the test stands in another file of the crate, in a test
    // module or under `tests/`; of several named tests each must exist.
    #[test]
    fn the_named_test_must_be_a_test_of_the_crate() {
        let block = |names: &str| {
            format!("fn f() {{\n    // SAFETY: x. {names}\n    unsafe {{ g() }};\n}}\n")
        };
        let missing = |name: &str| {
            format!(
                "US002 crates/pdf-env/src/a.rs:3: the `// SAFETY:` comment names the test \
                 `{name}`, which the crate does not have"
            )
        };
        let tree = |a: &str| {
            lines(&[
                ("crates/pdf-env/Cargo.toml", ""),
                ("crates/pdf-env/src/a.rs", a),
                (
                    "crates/pdf-env/src/b.rs",
                    "fn plain() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn in_module() {}\n}\n",
                ),
                (
                    "crates/pdf-env/tests/it.rs",
                    "#[test]\nfn in_tests_dir() {}\n",
                ),
                ("tools/testrt/Cargo.toml", ""),
                ("tools/testrt/src/lib.rs", "#[test]\nfn elsewhere() {}\n"),
            ])
        };
        assert_eq!(tree(&block("test: in_module")), [""; 0]);
        assert_eq!(tree(&block("test: in_tests_dir")), [""; 0]);
        assert_eq!(
            tree(&block("test: in_module, test: in_tests_dir.")),
            [""; 0]
        );
        assert_eq!(tree(&block("test: nowhere")), [missing("nowhere")]);
        assert_eq!(tree(&block("test: plain")), [missing("plain")]);
        assert_eq!(tree(&block("test: elsewhere")), [missing("elsewhere")]);
        assert_eq!(tree(&block("test: in_module_")), [missing("in_module_")]);
        assert_eq!(
            tree(&block("test: in_module and test: gone, test: lost")),
            [missing("gone"), missing("lost")]
        );
    }

    // spec: rules:never-broken:7
    // CLAUDE.md, rule 7: "Every other crate has `#![forbid(unsafe_code)]`."
    // The attribute reaches the library or program it stands in; tests,
    // benches, examples, further programs and build scripts are reached by
    // `unsafe_code = "forbid"` in `[workspace.lints.rust]` (review of A10,
    // item 5 (a)). Rejecting fixtures: the line is missing, has another
    // level, or the manifest is missing or not readable.
    #[test]
    fn a_workspace_that_does_not_forbid_unsafe_code_is_us001() {
        let with = |workspace: &str| {
            lines(&[
                ("Cargo.toml", workspace),
                ("tools/a/Cargo.toml", ""),
                ("tools/a/src/lib.rs", FORBID),
            ])
        };
        let lacks = |line: usize| {
            format!(
                "US001 Cargo.toml:{line}: the workspace does not forbid unsafe code: \
                 `[workspace.lints.rust]` lacks `unsafe_code = \"forbid\"`"
            )
        };
        assert_eq!(with(WORKSPACE), [""; 0]);
        assert_eq!(
            with(&WORKSPACE.replace("unsafe_code = \"forbid\"\n", "")),
            [lacks(4)]
        );
        assert_eq!(
            with(&WORKSPACE.replace("\"forbid\"", "\"deny\"")),
            [lacks(6)]
        );
        assert_eq!(with(&WORKSPACE.replace("\"forbid\"", "true")), [lacks(6)]);
        assert_eq!(with("[workspace]\nmembers = []\n"), [lacks(1)]);
        assert_eq!(
            with("[workspace.lints.clippy]\nunsafe_code = \"forbid\"\n"),
            [lacks(1)]
        );
        assert_eq!(
            with("[workspace"),
            ["US001 Cargo.toml:1: not a manifest: line 1: the text ends too early"]
        );
        let mut facts = Facts::default();
        facts.files.insert("tools/a/x.rs".to_string(), Vec::new());
        let found: Vec<String> = check(&facts, &[ROOT])
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(found, ["US001 Cargo.toml:1: the workspace has no manifest"]);
    }

    // spec: rules:never-broken:7
    // CLAUDE.md, rule 7, as above (review of A10, item 5 (b)): the
    // workspace's `unsafe_code = "forbid"` reaches a crate only when the
    // crate takes the workspace's lints. Rejecting fixtures: no `[lints]`,
    // `[lints]` of its own, `workspace = false`.
    #[test]
    fn a_crate_that_does_not_take_the_workspace_lints_is_us001() {
        let none = "US001 tools/a/Cargo.toml:1: the crate does not take the workspace's lints: \
                    `[lints]` lacks `workspace = true`";
        for manifest in [
            "[package]\nname = \"a\"\n",
            "[package]\nname = \"a\"\n\n[lints.rust]\nunsafe_code = \"forbid\"\n",
            "[lints]\nworkspace = false\n",
            "[lints]\nworkspace = \"true\"\n",
        ] {
            assert_eq!(
                lines(&[
                    ("tools/a/Cargo.toml", manifest),
                    ("tools/a/src/lib.rs", FORBID),
                ]),
                [none],
                "{manifest}"
            );
        }
        // `workspace = true` in another table is not the lints' (and, since
        // step A11, a dependency that is neither a string nor a table is a
        // finding of `US003`: such a table could hide a dependency).
        assert_eq!(
            lines(&[
                ("tools/a/Cargo.toml", "[dependencies]\nworkspace = true\n"),
                ("tools/a/src/lib.rs", FORBID),
            ]),
            [
                none,
                "US003 tools/a/Cargo.toml:2: the dependencies cannot be read: the dependency \
                 `workspace` is not a string or a table"
            ]
        );
        assert_eq!(
            lines(&[
                ("tools/a/Cargo.toml", "[lints"),
                ("tools/a/src/lib.rs", FORBID),
            ]),
            ["US001 tools/a/Cargo.toml:1: not a manifest: line 1: the text ends too early"]
        );
        assert_eq!(
            lines(&[
                (
                    "tools/a/Cargo.toml",
                    "[package]\nname = \"a\"\n\n[lints]\nworkspace = true\n"
                ),
                ("tools/a/src/lib.rs", FORBID),
            ]),
            [""; 0]
        );
    }

    // spec: rules:never-broken:6
    // CLAUDE.md, rule 7: `unsafe` may stand in the four named crates, so
    // they cannot take `unsafe_code = "forbid"` from the workspace; they
    // repeat the workspace's other lints, and US004 keeps the two equal
    // (review of A10, item 5 (c)). Accepting: the same lints in any order
    // and form, or `workspace = true`. Rejecting: a lint missing, of
    // another level, added, and `unsafe_code` set here.
    #[test]
    fn lints_of_a_named_crate_that_differ_from_the_workspace_are_us004() {
        let with = |manifest: &str| {
            lines(&[
                ("crates/pdf-env/Cargo.toml", manifest),
                ("crates/pdf-env/src/lib.rs", ""),
            ])
        };
        let differs = |line: usize, what: &str| {
            format!(
                "US004 crates/pdf-env/Cargo.toml:{line}: the crate's lints are not the \
                 workspace's without `rust.unsafe_code`: {what}"
            )
        };
        assert_eq!(with(OWN), [""; 0]);
        assert_eq!(with(INHERITS), [""; 0]);
        assert_eq!(
            with("lints.clippy.unwrap_used = \"deny\"\nlints.rust = { missing_docs = \"deny\" }\n"),
            [""; 0]
        );
        assert_eq!(
            with("[lints.rust]\nmissing_docs = \"deny\"\n"),
            [differs(1, "`clippy.unwrap_used = \"deny\"` is missing")]
        );
        assert_eq!(
            with("[package]\nname = \"pdf-env\"\n"),
            [
                differs(1, "`clippy.unwrap_used = \"deny\"` is missing"),
                differs(1, "`rust.missing_docs = \"deny\"` is missing"),
            ]
        );
        assert_eq!(
            with(&OWN.replace("unwrap_used = \"deny\"", "unwrap_used = \"warn\"")),
            [differs(
                5,
                "`clippy.unwrap_used` is `\"warn\"` here and `\"deny\"` in the workspace"
            )]
        );
        assert_eq!(
            with(&format!("{OWN}expect_used = \"deny\"\n")),
            [differs(
                6,
                "`clippy.expect_used` is not a lint of the workspace"
            )]
        );
        assert_eq!(
            with(&OWN.replace("[lints.clippy]", "unsafe_code = \"allow\"\n[lints.clippy]")),
            [differs(
                4,
                "`rust.unsafe_code` is not a lint of the workspace"
            )]
        );
        assert_eq!(
            with("[lints"),
            ["US001 crates/pdf-env/Cargo.toml:1: not a manifest: line 1: the text ends too early"]
        );
        // A level with a priority is compared whole.
        let workspace = WORKSPACE.replace(
            "unwrap_used = \"deny\"",
            "unwrap_used = { level = \"deny\", priority = 1 }",
        );
        let tree = |manifest: &str| {
            lines(&[
                ("Cargo.toml", &workspace),
                ("crates/pdf-env/Cargo.toml", manifest),
                ("crates/pdf-env/src/lib.rs", ""),
            ])
        };
        assert_eq!(
            tree(&OWN.replace(
                "unwrap_used = \"deny\"",
                "unwrap_used = { priority = 1, level = \"deny\" }"
            )),
            [""; 0]
        );
        assert_eq!(
            tree(OWN),
            [differs(
                5,
                "`clippy.unwrap_used` is `\"deny\"` here and `{ level = \"deny\", priority = 1 }` \
                 in the workspace"
            )]
        );
    }

    // spec: rules:never-broken:6
    // CLAUDE.md, rule 7 (review of A10, item 6): a crate is every member
    // of the workspace and every directory below `crates/` and `tools/`
    // that has a `Cargo.toml`, at any depth. A package inside one of the
    // four named crates is a crate of its own and not one of the four; its
    // files and its tests are not those of the crate around it.
    #[test]
    fn a_nested_package_and_a_member_elsewhere_are_crates_of_their_own() {
        let safe = "// SAFETY: x. test: t\nunsafe impl Send for X {}\n";
        assert_eq!(
            lines(&[
                (
                    "Cargo.toml",
                    &WORKSPACE.replace("members = []", "members = [\"app\", \"./lib/\"]")
                ),
                ("app/Cargo.toml", INHERITS),
                ("app/src/main.rs", "fn main() {}\nunsafe fn f() {}\n"),
                ("lib/Cargo.toml", "[package]\nname = \"lib\"\n"),
                ("lib/src/lib.rs", FORBID),
                ("crates/group/x/Cargo.toml", ""),
                ("crates/group/x/src/lib.rs", "unsafe fn f() {}\n"),
                ("crates/pdf-env/Cargo.toml", ""),
                ("crates/pdf-env/src/lib.rs", safe),
                ("crates/pdf-env/fuzz/Cargo.toml", ""),
                ("crates/pdf-env/fuzz/src/main.rs", FORBID),
                ("crates/pdf-env/fuzz/targets/a.rs", safe),
                ("crates/pdf-env/fuzz/tests/t.rs", "#[test]\nfn t() {}\n"),
            ]),
            [
                "US001 app/src/main.rs:1: the crate root lacks `#![forbid(unsafe_code)]`",
                "US001 app/src/main.rs:2: `unsafe` in app; it may stand only in \
                 crates/pdf-simd, crates/pdf-env, crates/ffi and tools/testrt",
                "US001 crates/group/x/src/lib.rs:1: the crate root lacks `#![forbid(unsafe_code)]`",
                "US001 crates/group/x/src/lib.rs:1: `unsafe` in crates/group/x; it may stand \
                 only in crates/pdf-simd, crates/pdf-env, crates/ffi and tools/testrt",
                "US002 crates/pdf-env/src/lib.rs:2: the `// SAFETY:` comment names the test \
                 `t`, which the crate does not have",
                "US001 crates/pdf-env/fuzz/targets/a.rs:2: `unsafe` in crates/pdf-env/fuzz; it \
                 may stand only in crates/pdf-simd, crates/pdf-env, crates/ffi and \
                 tools/testrt",
                "US001 lib/Cargo.toml:1: the crate does not take the workspace's lints: \
                 `[lints]` lacks `workspace = true`",
            ]
        );
        // A member written as a pattern cannot be followed by name.
        assert_eq!(
            lines(&[(
                "Cargo.toml",
                &WORKSPACE.replace("members = []", "members = [\"apps/*\"]")
            )]),
            [
                "US001 Cargo.toml:2: the member `apps/*` is a pattern; `lint-unsafe` reads \
                 members outside `crates/` and `tools/` by name only"
            ]
        );
        assert_eq!(
            lines(&[(
                "Cargo.toml",
                &WORKSPACE.replace("members = []", "members = [\"crates/*\", \"tools/*\"]")
            )]),
            [""; 0]
        );
    }

    // spec: rules:never-broken:6
    // CLAUDE.md, rule 7 (review of A10, item 6): source that a crate pulls
    // in from outside its directory, or from a file that is not Rust
    // source, is not read by this check, so pulling it in is a finding
    // (US005) in every crate. Accepting: a path that stays in the crate
    // and names a `.rs` file; `include_str!` and `include_bytes!`, which
    // include data; the words in other places.
    #[test]
    fn source_pulled_in_from_outside_the_crate_is_us005() {
        let with = |lib: &str| {
            lines(&[
                ("tools/a/Cargo.toml", ""),
                ("tools/a/src/sub/lib.rs", lib),
                ("crates/pdf-env/Cargo.toml", ""),
                ("crates/pdf-env/fuzz/Cargo.toml", ""),
            ])
        };
        let outside = |what: &str, name: &str| {
            format!(
                "US005 tools/a/src/sub/lib.rs:2: {what} names `{name}`, which is not a Rust \
                 file of tools/a; `lint-unsafe` does not read it"
            )
        };
        for good in [
            "\n#[path = \"other.rs\"]\nmod m;\n",
            "\n#[path = \"../../tests/../src/x.rs\"]\nmod m;\n",
            "\ninclude!(\"gen.rs\");\n",
            "\ninclude! { r\"./deep/gen.rs\" }\n",
            "\nconst A: &str = include_str!(\"../../../../x.txt\");\n",
            "\nconst A: &[u8] = include_bytes!(\"../../../../x.bin\");\n",
            "\nfn f(path: &str) { println!(\"{path}\", path = \"../../../x.rs\"); }\n",
            "\n// #[path = \"../../../x.rs\"]\n",
            // An argument of another attribute is not the attribute `path`.
            "\n#[other(path = \"../../../x.rs\")]\nmod m;\n",
        ] {
            assert_eq!(with(good), [""; 0], "{good}");
        }
        for (bad, what, name) in [
            (
                "\n#[path = \"../../../b/src/x.rs\"]\nmod m;\n",
                "`#[path]`",
                "../../../b/src/x.rs",
            ),
            (
                "\n#[path = \"../../../../x.rs\"]\nmod m;\n",
                "`#[path]`",
                "../../../../x.rs",
            ),
            (
                "\n#[path = \"../../../../../../x.rs\"]\nmod m;\n",
                "`#[path]`",
                "../../../../../../x.rs",
            ),
            (
                "\n#[path = \"/abs/x.rs\"]\nmod m;\n",
                "`#[path]`",
                "/abs/x.rs",
            ),
            ("\n#[path = \"x.txt\"]\nmod m;\n", "`#[path]`", "x.txt"),
            (
                "\n#[cfg_attr(unix, path = \"../../../x.rs\")]\nmod m;\n",
                "`#[path]`",
                "../../../x.rs",
            ),
            (
                "\n#![path = \"../../../x.rs\"]\n",
                "`#[path]`",
                "../../../x.rs",
            ),
            (
                "\n#[path = r\"..\\x.rs\"]\nmod m;\n",
                "`#[path]`",
                "..\\x.rs",
            ),
            (
                "\ninclude!(\"../../../x.rs\");\n",
                "`include!`",
                "../../../x.rs",
            ),
            ("\ninclude!(\"gen.in\");\n", "`include!`", "gen.in"),
            (
                "\nstd::include![\"../../../../crates/pdf-env/src/sys.rs\"];\n",
                "`include!`",
                "../../../../crates/pdf-env/src/sys.rs",
            ),
        ] {
            assert_eq!(with(bad), [outside(what, name)], "{bad}");
        }
        assert_eq!(
            with("\n\ninclude!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));\n"),
            [
                "US005 tools/a/src/sub/lib.rs:3: `include!` of what is not one plain string; \
                 `lint-unsafe` cannot follow it"
            ]
        );
        assert_eq!(
            with("\ninclude!(\"gen.rs\", more);\n"),
            [
                "US005 tools/a/src/sub/lib.rs:2: `include!` of what is not one plain string; \
                 `lint-unsafe` cannot follow it"
            ]
        );
        // One of the four named crates is held to the same, and a package
        // inside it is outside it.
        assert_eq!(
            lines(&[
                ("crates/pdf-env/Cargo.toml", ""),
                (
                    "crates/pdf-env/src/lib.rs",
                    "#[path = \"../fuzz/x.rs\"]\nmod m;\n#[path = \"../benches/x.rs\"]\nmod n;\n"
                ),
                ("crates/pdf-env/fuzz/Cargo.toml", ""),
            ]),
            [
                "US005 crates/pdf-env/src/lib.rs:1: `#[path]` names `../fuzz/x.rs`, which is \
                 not a Rust file of crates/pdf-env; `lint-unsafe` does not read it"
            ]
        );
    }

    /// A manifest that takes the workspace's lints and then says `rest`.
    fn depending(rest: &str) -> String {
        format!("{INHERITS}\n{rest}")
    }

    // spec: rules:never-broken:21
    // CLAUDE.md, "Rules that are never broken", rule 7: "the test-support
    // crate `tools/testrt` (counting allocator, instruction counter, fuzz
    // entry), which nothing that ships may depend on". Rejecting fixture of
    // US003 (phase plan E0, 4.9: "an engine fixture depending on
    // `testrt`"; 2.3: "fails (`US003`) when any package outside `tools/`
    // or any non-dev dependency edge reaches `testrt`"): the dependency is
    // on line 5 of the manifest; it is an edge that is not a
    // dev-dependency, and it makes a package outside `tools/` reach
    // `testrt`.
    #[test]
    fn an_engine_crate_that_depends_on_testrt_is_us003() {
        let manifest = depending("[dependencies]\ntestrt = { path = \"../../tools/testrt\" }\n");
        assert_eq!(
            lines(&[
                ("crates/pdf-io/Cargo.toml", &manifest),
                ("crates/pdf-io/src/lib.rs", FORBID),
                ("tools/testrt/Cargo.toml", ""),
            ]),
            [
                "US003 crates/pdf-io/Cargo.toml:5: `testrt` is declared in `[dependencies]`; \
                 it is test support and may be a dev-dependency only",
                "US003 crates/pdf-io/Cargo.toml:5: crates/pdf-io is outside `tools/` and \
                 reaches `testrt` (crates/pdf-io -> tools/testrt); nothing that ships may \
                 depend on it"
            ]
        );
    }

    // spec: rules:never-broken:21
    // CLAUDE.md, rule 7, as above: "nothing that ships may depend on" it.
    // Phase plan E0, 2.10: the package `tools/fuzz` holds one `[[bin]]`
    // per fuzz target, and each calls `testrt::fuzz_main`; the programs
    // are test tools and ship with nothing. Accepting fixture of the one
    // exception of US003 (step A15): `[dependencies]` of `tools/fuzz`
    // names `testrt`, on line 5 of its manifest.
    #[test]
    fn the_fuzz_package_may_depend_on_testrt() {
        let manifest = depending("[dependencies]\ntestrt = { path = \"../testrt\" }\n");
        assert_eq!(
            lines(&[
                ("tools/fuzz/Cargo.toml", &manifest),
                ("tools/fuzz/src/lib.rs", FORBID),
                ("tools/testrt/Cargo.toml", ""),
            ]),
            [""; 0]
        );
    }

    // spec: rules:never-broken:21
    // CLAUDE.md, rule 7, as above. Rejecting fixtures around the exception
    // for `tools/fuzz`: it covers `[dependencies]` of that one directory
    // and nothing else. A build script of `tools/fuzz` may not have
    // `testrt` (line 5); a package named `fuzz` in another directory is
    // not excepted (line 5); and an engine crate that reaches `testrt`
    // through `tools/fuzz` is rejected like one that reaches it through
    // any other tool (line 5 of its manifest).
    #[test]
    fn the_exception_for_the_fuzz_package_covers_nothing_else() {
        let by_build = depending("[build-dependencies]\ntestrt = { path = \"../testrt\" }\n");
        assert_eq!(
            lines(&[
                ("tools/fuzz/Cargo.toml", &by_build),
                ("tools/fuzz/src/lib.rs", FORBID),
                ("tools/testrt/Cargo.toml", ""),
            ]),
            [
                "US003 tools/fuzz/Cargo.toml:5: `testrt` is declared in `[build-dependencies]`; \
                 it is test support and may be a dev-dependency only"
            ]
        );
        let named = format!(
            "[package]\nname = \"fuzz\"\n{}",
            depending("[dependencies]\ntestrt = { path = \"../testrt\" }\n")
        );
        assert_eq!(
            lines(&[
                ("tools/other/Cargo.toml", &named),
                ("tools/other/src/lib.rs", FORBID),
                ("tools/testrt/Cargo.toml", ""),
            ]),
            [
                "US003 tools/other/Cargo.toml:7: `testrt` is declared in `[dependencies]`; it \
                 is test support and may be a dev-dependency only"
            ]
        );
        let fuzz = depending("[dependencies]\ntestrt = { path = \"../testrt\" }\n");
        let engine = depending("[dependencies]\nfuzz = { path = \"../../tools/fuzz\" }\n");
        assert_eq!(
            lines(&[
                ("crates/pdf-io/Cargo.toml", &engine),
                ("crates/pdf-io/src/lib.rs", FORBID),
                ("tools/fuzz/Cargo.toml", &fuzz),
                ("tools/fuzz/src/lib.rs", FORBID),
                ("tools/testrt/Cargo.toml", ""),
            ]),
            [
                "US003 crates/pdf-io/Cargo.toml:5: crates/pdf-io is outside `tools/` and \
                 reaches `testrt` (crates/pdf-io -> tools/fuzz -> tools/testrt); nothing that \
                 ships may depend on it"
            ]
        );
    }

    // spec: rules:never-broken:21
    // CLAUDE.md, rule 7, as above; phase plan E0, 2: "nothing in `crates/`
    // depends on anything in `tools/` except as a dev-dependency", and
    // 2.10: benchmarks have the dev-dependencies `testkit` and `testrt`.
    // Accepting fixture of US003: a dev-dependency ships with nothing, in
    // an engine crate and in a tool, written with a path, for a target
    // only, or taken from the workspace.
    #[test]
    fn a_dev_dependency_on_testrt_is_accepted() {
        let root = format!(
            "{WORKSPACE}\n[workspace.dependencies]\ntestrt = {{ path = \"tools/testrt\" }}\n"
        );
        let by_path = depending("[dev-dependencies]\ntestrt = { path = \"../../tools/testrt\" }\n");
        let inherited = depending("[dev-dependencies]\ntestrt.workspace = true\n");
        let for_target =
            depending("[target.'cfg(unix)'.dev-dependencies]\ntestrt = { path = \"../testrt\" }\n");
        assert_eq!(
            lines(&[
                ("Cargo.toml", &root),
                ("crates/pdf-io/Cargo.toml", &by_path),
                ("crates/pdf-io/src/lib.rs", FORBID),
                ("crates/pdf-cos/Cargo.toml", &inherited),
                ("crates/pdf-cos/src/lib.rs", FORBID),
                ("tools/sim/Cargo.toml", &for_target),
                ("tools/sim/src/lib.rs", FORBID),
                ("tools/testrt/Cargo.toml", ""),
            ]),
            [""; 0]
        );
    }

    // spec: rules:never-broken:21
    // CLAUDE.md, rule 7, as above; phase plan E0, 2.3: "any non-dev
    // dependency edge". Each table that is not `[dev-dependencies]` is such
    // an edge, in a tool as well: `[dependencies]`, `[build-dependencies]`
    // and the tables of a target; so is an optional dependency, one under
    // another key (`package = "testrt"`), one taken from the workspace,
    // and one named without a path.
    #[test]
    fn every_edge_to_testrt_that_is_not_a_dev_dependency_is_us003() {
        let found = |rest: &str| {
            let manifest = depending(rest);
            let root = format!(
                "{WORKSPACE}\n[workspace.dependencies]\nrt = {{ package = \"testrt\", path = \"tools/testrt\" }}\nother = {{ path = \"tools/other\" }}\n"
            );
            lines(&[
                ("Cargo.toml", &root),
                ("tools/a/Cargo.toml", &manifest),
                ("tools/a/src/lib.rs", FORBID),
                ("tools/other/Cargo.toml", ""),
                ("tools/testrt/Cargo.toml", ""),
            ])
        };
        let finding = |line: usize, table: &str| {
            vec![format!(
                "US003 tools/a/Cargo.toml:{line}: `testrt` is declared in `{table}`; it is \
                 test support and may be a dev-dependency only"
            )]
        };
        assert_eq!(
            found("[dependencies]\ntestrt = { path = \"../testrt\" }\n"),
            finding(5, "[dependencies]")
        );
        assert_eq!(
            found("[build-dependencies]\n\ntestrt = { path = \"../testrt\" }\n"),
            finding(6, "[build-dependencies]")
        );
        assert_eq!(
            found("[target.'cfg(unix)'.dependencies]\ntestrt = { path = \"../testrt\" }\n"),
            finding(5, "[target.'cfg(unix)'.dependencies]")
        );
        assert_eq!(
            found(
                "[target.\"cfg(windows)\".build-dependencies]\ntestrt = { path = \"../testrt\" }\n"
            ),
            finding(5, "[target.'cfg(windows)'.build-dependencies]")
        );
        assert_eq!(
            found("[target.x86_64-apple-darwin.dependencies]\ntestrt = \"1\"\n"),
            finding(5, "[target.x86_64-apple-darwin.dependencies]")
        );
        // The older spelling of the table is named as it is written.
        assert_eq!(
            found("[build_dependencies]\ntestrt = { path = \"../testrt\" }\n"),
            finding(5, "[build_dependencies]")
        );
        assert_eq!(
            found("[dependencies]\ntestrt = { path = \"../testrt\", optional = true }\n"),
            finding(5, "[dependencies]")
        );
        assert_eq!(
            found("[dependencies]\nruntime = { package = \"testrt\", path = \"../testrt\" }\n"),
            finding(5, "[dependencies]")
        );
        // Under another key and without the name: the path says it.
        assert_eq!(
            found("[dependencies]\nruntime = { path = \"../x/../testrt/\" }\n"),
            finding(5, "[dependencies]")
        );
        assert_eq!(
            found("[dependencies]\nrt.workspace = true\n"),
            finding(5, "[dependencies]")
        );
        assert_eq!(
            found("[dependencies]\ntestrt = \"1\"\n"),
            finding(5, "[dependencies]")
        );
        // Another crate, and `testrt` as a dev-dependency beside it.
        assert_eq!(
            found(
                "[dependencies]\nother.workspace = true\n\n[dev-dependencies]\nrt.workspace = true\n"
            ),
            [""; 0]
        );
    }

    // spec: rules:never-broken:21
    // CLAUDE.md, rule 7, as above; phase plan E0, 2.3: "any package
    // outside `tools/` ... reaches `testrt`". A package outside `tools/`
    // reaches it through a tool, named by path or by its package name; the
    // finding gives the way. A dev-dependency on the way breaks it, because
    // the dev-dependencies of a dependency are not built; and a circle of
    // dependencies ends the search.
    #[test]
    fn a_shipping_crate_that_reaches_testrt_through_a_tool_is_us003() {
        let tool_edge = "US003 tools/b/Cargo.toml:8: `testrt` is declared in `[dependencies]`; it \
                         is test support and may be a dev-dependency only";
        let tool = "[package]\nname = \"bee\"\n\n[lints]\nworkspace = true\n\n[dependencies]\ntestrt = { path = \"../testrt\" }\n";
        let through = |rest: &str| {
            let manifest = depending(rest);
            lines(&[
                ("crates/a/Cargo.toml", &manifest),
                ("crates/a/src/lib.rs", FORBID),
                (
                    "crates/c/Cargo.toml",
                    &depending("[dependencies]\na = { path = \"../a\" }\n"),
                ),
                ("crates/c/src/lib.rs", FORBID),
                ("tools/b/Cargo.toml", tool),
                ("tools/b/src/lib.rs", FORBID),
                ("tools/testrt/Cargo.toml", ""),
            ])
        };
        assert_eq!(
            through(
                "[dependencies]\nc = { path = \"../c\" }\n\n[build-dependencies]\nb = { path = \"../../tools/b\" }\n"
            ),
            [
                "US003 crates/a/Cargo.toml:8: crates/a is outside `tools/` and reaches `testrt` \
                 (crates/a -> tools/b -> tools/testrt); nothing that ships may depend on it",
                "US003 crates/c/Cargo.toml:5: crates/c is outside `tools/` and reaches `testrt` \
                 (crates/c -> crates/a -> tools/b -> tools/testrt); nothing that ships may \
                 depend on it",
                tool_edge,
            ]
        );
        // By the package's name, which is not the directory's.
        assert_eq!(
            through("[dependencies]\nbee = \"1\"\n"),
            [
                "US003 crates/a/Cargo.toml:5: crates/a is outside `tools/` and reaches `testrt` \
                 (crates/a -> tools/b -> tools/testrt); nothing that ships may depend on it",
                "US003 crates/c/Cargo.toml:5: crates/c is outside `tools/` and reaches `testrt` \
                 (crates/c -> crates/a -> tools/b -> tools/testrt); nothing that ships may \
                 depend on it",
                tool_edge,
            ]
        );
        // The tool is a dev-dependency: only the tool's own edge is left.
        assert_eq!(
            through(
                "[dependencies]\nc = { path = \"../c\" }\n\n[dev-dependencies]\nb = { path = \"../../tools/b\" }\n"
            ),
            [tool_edge]
        );
    }

    // spec: rules:never-broken:21
    // CLAUDE.md, rule 7, as above. `testrt` itself is not judged for being
    // `testrt`, and a tree without it has no finding of this kind: a
    // dependency of a tool on a tool is nothing to it.
    #[test]
    fn testrt_and_trees_without_it_have_no_us003() {
        let on_testkit = "[lints.rust]\nmissing_docs = \"deny\"\n\n[lints.clippy]\nunwrap_used = \"deny\"\n\n[dependencies]\ntestkit = { path = \"../testkit\" }\n";
        assert_eq!(
            lines(&[
                ("tools/testrt/Cargo.toml", on_testkit),
                ("tools/testkit/Cargo.toml", ""),
                (
                    "tools/a/Cargo.toml",
                    &depending("[dependencies]\ntestkit = { path = \"../testkit\" }\n")
                ),
                ("tools/a/src/lib.rs", FORBID),
            ]),
            [""; 0]
        );
    }

    // spec: rules:never-broken:21
    // CLAUDE.md, rule 7, as above. A manifest whose dependencies cannot be
    // read could hide the edge, so it is a finding and not a pass.
    #[test]
    fn a_manifest_whose_dependencies_cannot_be_read_is_us003() {
        let found = lines(&[
            (
                "tools/a/Cargo.toml",
                &depending("[dependencies]\ntestrt = 5\n"),
            ),
            ("tools/a/src/lib.rs", FORBID),
        ]);
        assert_eq!(
            found,
            [
                "US003 tools/a/Cargo.toml:5: the dependencies cannot be read: the dependency \
                 `testrt` is not a string or a table"
            ]
        );
    }

    // spec: rules:never-broken:21
    // CLAUDE.md, rule 7, as above. The Cargo Book, "Workspaces", "The
    // `members` and `exclude` fields": "All `path` dependencies residing in
    // the workspace directory automatically become members." So a crate
    // may lie anywhere in the tree, and a path that `lint-unsafe` cannot
    // follow could hide the way to `testrt`: a path dependency without a
    // manifest that was read, and one that leaves the tree, are findings
    // in every dependency table; one whose manifest was read is a crate
    // like any other.
    #[test]
    fn a_path_dependency_that_cannot_be_followed_is_us003() {
        let root =
            format!("{WORKSPACE}\n[workspace.dependencies]\nfar = {{ path = \"../far\" }}\n");
        let found = |rest: &str| {
            lines(&[
                ("Cargo.toml", &root),
                ("crates/a/Cargo.toml", &depending(rest)),
                ("crates/a/src/lib.rs", FORBID),
                ("third_party/shim/Cargo.toml", ""),
                ("third_party/shim/src/lib.rs", FORBID),
            ])
        };
        assert_eq!(
            found("[dependencies]\nshim = { path = \"../../third_party/shim\" }\n"),
            [""; 0]
        );
        assert_eq!(
            found("[dependencies]\ngone = { path = \"../../third_party/gone\" }\n"),
            [
                "US003 crates/a/Cargo.toml:5: the dependency `gone` has the path \
                 `../../third_party/gone`, but no manifest of a package was read at \
                 `third_party/gone`; `lint-unsafe` cannot tell what the crate reaches"
            ]
        );
        assert_eq!(
            found("[dev-dependencies]\n\nout = { path = \"../../../out\" }\n"),
            [
                "US003 crates/a/Cargo.toml:6: the dependency `out` has the path `../../../out`, \
                 which leaves the tree; `lint-unsafe` cannot tell what the crate reaches"
            ]
        );
        assert_eq!(
            found("[build-dependencies]\nfar.workspace = true\n"),
            [
                "US003 crates/a/Cargo.toml:5: the dependency `far` has the path `../far`, which \
                 leaves the tree; `lint-unsafe` cannot tell what the crate reaches"
            ]
        );
        // The root of the tree is no package here.
        assert_eq!(
            found("[dependencies]\ntop = { path = \"../..\" }\n"),
            [
                "US003 crates/a/Cargo.toml:5: the dependency `top` has the path `../..`, but no \
                 manifest of a package was read at `.`; `lint-unsafe` cannot tell what the \
                 crate reaches"
            ]
        );
    }

    // spec: rules:never-broken:21
    // CLAUDE.md, rule 7, as above. A `[package]` in the manifest of the
    // workspace is a crate, and one that ships: it is not below `tools/`.
    // All of the lint applies to it: its dependencies (US003; the
    // dependency stands on line 18), its lints and its sources (US001).
    // A crate that reaches `testrt` through it is found as well, and a
    // member written `.` is this crate and no pattern.
    #[test]
    fn a_package_in_the_root_manifest_is_a_crate_that_ships() {
        let package = |rest: &str| {
            format!(
                "{}\n[package]\nname = \"app\"\n\n{rest}",
                WORKSPACE.replace("[]", "[\".\"]")
            )
        };
        let depends = package(
            "[lints]\nworkspace = true\n\n[dependencies]\ntestrt = { path = \"tools/testrt\" }\n",
        );
        let edge = "US003 Cargo.toml:18: `testrt` is declared in `[dependencies]`; it is test \
                    support and may be a dev-dependency only";
        let reach = "US003 Cargo.toml:18: the root package is outside `tools/` and reaches \
                     `testrt` (. -> tools/testrt); nothing that ships may depend on it";
        assert_eq!(
            lines(&[
                ("Cargo.toml", &depends),
                ("src/lib.rs", FORBID),
                ("tools/testrt/Cargo.toml", ""),
            ]),
            [edge, reach]
        );
        assert_eq!(
            lines(&[
                ("Cargo.toml", &depends),
                ("src/lib.rs", FORBID),
                (
                    "crates/a/Cargo.toml",
                    &depending("[dependencies]\napp = { path = \"../..\" }\n")
                ),
                ("crates/a/src/lib.rs", FORBID),
                ("tools/testrt/Cargo.toml", ""),
            ]),
            [
                edge,
                reach,
                "US003 crates/a/Cargo.toml:5: crates/a is outside `tools/` and reaches `testrt` \
                 (crates/a -> . -> tools/testrt); nothing that ships may depend on it"
            ]
        );
        assert_eq!(
            lines(&[
                ("Cargo.toml", &package("")),
                ("src/main.rs", "fn main() {}\nunsafe fn f() {}\n"),
                ("build.rs", "unsafe fn g() {}\n"),
                ("crates/a/Cargo.toml", ""),
                ("crates/a/src/lib.rs", FORBID),
            ]),
            [
                "US001 Cargo.toml:1: the crate does not take the workspace's lints: `[lints]` \
                 lacks `workspace = true`"
                    .to_string(),
                format!(
                    "US001 build.rs:1: `unsafe` in the root package; it may stand only in {}",
                    allowed_list(&ALLOWED)
                ),
                "US001 src/main.rs:1: the crate root lacks `#![forbid(unsafe_code)]`".to_string(),
                format!(
                    "US001 src/main.rs:2: `unsafe` in the root package; it may stand only in {}",
                    allowed_list(&ALLOWED)
                ),
            ]
        );
        // The same manifest without a package: nothing in the root is a
        // crate's.
        assert_eq!(
            lines(&[
                ("Cargo.toml", WORKSPACE),
                ("src/main.rs", "fn main() {}\nunsafe fn f() {}\n"),
            ]),
            [""; 0]
        );
    }

    // spec: rules:never-broken:21
    // CLAUDE.md, rule 7, as above. The Cargo Book, "Specifying
    // Dependencies", lets `path` be absolute. An absolute path is read from
    // the root of the file system and not from the crate: below the tree
    // (here `/work/tree`) it names the crate there, whatever the key, and
    // anywhere else it leaves the tree. `/work/tree-2` is not below
    // `/work/tree`.
    #[test]
    fn an_absolute_path_is_read_from_the_root_of_the_file_system() {
        let found = |rest: &str| {
            lines(&[
                ("tools/a/Cargo.toml", &depending(rest)),
                ("tools/a/src/lib.rs", FORBID),
                ("tools/testrt/Cargo.toml", ""),
            ])
        };
        let edge = "US003 tools/a/Cargo.toml:5: `testrt` is declared in `[dependencies]`; it is \
                    test support and may be a dev-dependency only";
        assert_eq!(
            found("[dependencies]\nruntime = { path = \"/work/tree/tools/testrt\" }\n"),
            [edge]
        );
        assert_eq!(
            found("[dependencies]\nruntime = { path = \"/work/./tree/tools/x/../testrt/\" }\n"),
            [edge]
        );
        let leaves = |path: &str| {
            vec![format!(
                "US003 tools/a/Cargo.toml:5: the dependency `runtime` has the path `{path}`, \
                 which leaves the tree; `lint-unsafe` cannot tell what the crate reaches"
            )]
        };
        for path in [
            "/work/elsewhere/testrt",
            "/work/tree-2/tools/testrt",
            "/work/tree/../other",
            "/",
        ] {
            assert_eq!(
                found(&format!(
                    "[dev-dependencies]\nruntime = {{ path = \"{path}\" }}\n"
                )),
                leaves(path)
            );
        }
    }

    // spec: rules:never-broken:7
    // CLAUDE.md, rule 7, as in `only_the_inner_forbid_attribute_counts`:
    // brackets nested in the list of lints are passed whole, and an
    // attribute inside a bracket stays inside it however its brackets
    // nest.
    #[test]
    fn brackets_are_counted_around_and_inside_the_attribute() {
        assert_eq!(
            lines(&one(
                "tools/a/Cargo.toml",
                "tools/a/src/lib.rs",
                "#![forbid(f(g(a)), unsafe_code)]\n"
            )),
            [""; 0]
        );
        assert_eq!(
            lines(&one(
                "tools/a/Cargo.toml",
                "tools/a/src/lib.rs",
                "m! { f(x); #![forbid(unsafe_code)] }\n"
            )),
            ["US001 tools/a/src/lib.rs:1: the crate root lacks `#![forbid(unsafe_code)]`"]
        );
    }

    // spec: rules:never-broken:8
    // CLAUDE.md, rule 7, as in
    // `a_safety_comment_before_the_statement_or_item_is_accepted`: going
    // back from the comment, doc comments and attributes (outer or inner,
    // with white space after the `#`) are passed over; brackets that are
    // no attribute, and code behind a comment, end the search.
    #[test]
    fn what_stands_before_the_comment_is_passed_over_or_ends_the_search() {
        let judged = |lib: &str| {
            lines(&one(
                "crates/pdf-env/Cargo.toml",
                "crates/pdf-env/src/lib.rs",
                &format!("{lib}#[test]\nfn t() {{}}\n"),
            ))
        };
        for good in [
            "/// Reads.\n// SAFETY: x. test: t\npub unsafe fn f() {}\n",
            "#[cfg(unix)]\n// SAFETY: x. test: t\nunsafe impl Send for X {}\n",
            "# [cfg(unix)]\n// SAFETY: x. test: t\nunsafe impl Send for X {}\n",
            "#![allow(dead_code)]\n// SAFETY: x. test: t\nunsafe fn f() {}\n",
        ] {
            assert_eq!(judged(good), [""; 0], "{good}");
        }
        let none = "US002 crates/pdf-env/src/lib.rs:4: `unsafe` without a `// SAFETY:` \
                    comment directly before its statement or item";
        for bad in [
            "fn f() {\n    let v = a[0]\n        // SAFETY: x. test: t\n        + unsafe { g() };\n}\n",
            "fn f() {\n    let v = g()/* c */\n        // SAFETY: x. test: t\n        + unsafe { g() };\n}\n",
        ] {
            assert_eq!(judged(bad), [none], "{bad}");
        }
    }

    // spec: rules:never-broken:8
    // CLAUDE.md, rule 7, and phase plan E0, 4.10, as in
    // `the_named_test_must_be_a_test_of_the_crate`: the tests a comment of
    // several lines names are reported in the order they are written.
    #[test]
    fn missing_tests_are_reported_in_the_order_of_the_comment() {
        let lib =
            "fn f() {\n    // SAFETY: x. test: gone\n    // test: lost\n    unsafe { g() };\n}\n";
        let missing = |name: &str| {
            format!(
                "US002 crates/pdf-env/src/lib.rs:4: the `// SAFETY:` comment names the test \
                 `{name}`, which the crate does not have"
            )
        };
        assert_eq!(
            lines(&one(
                "crates/pdf-env/Cargo.toml",
                "crates/pdf-env/src/lib.rs",
                lib
            )),
            [missing("gone"), missing("lost")]
        );
    }

    // spec: rules:never-broken:6
    // CLAUDE.md, rule 7, as in
    // `source_pulled_in_from_outside_the_crate_is_us005`: `path = ` is the
    // attribute `path` only inside `#[...]` or `#![...]`; the attribute
    // ends at its own `]`, whatever brackets nest inside it.
    #[test]
    fn the_attribute_path_is_read_inside_the_attribute_only() {
        let with =
            |lib: &str| lines(&[("tools/a/Cargo.toml", ""), ("tools/a/src/sub/lib.rs", lib)]);
        for good in [
            "\nm![path = \"../../../x.rs\"];\n",
            "\nfn f(mut path: &str) { let _ = [path = \"../../../x.rs\"]; }\n",
            "\n#[inline]\nfn f(path: &str) { println!(\"{path}\", path = \"../../../x.rs\"); }\n",
            "\n#[cfg_attr(unix, inline)]\nfn f(path: &str) { println!(\"{path}\", path = \"../../../x.rs\"); }\n",
        ] {
            assert_eq!(with(good), [""; 0], "{good}");
        }
        assert_eq!(
            with("\n#[cfg_attr(all(not(unix)), path = \"../../../x.rs\")]\nmod m;\n"),
            [
                "US005 tools/a/src/sub/lib.rs:2: `#[path]` names `../../../x.rs`, which is not a \
                 Rust file of tools/a; `lint-unsafe` does not read it"
            ]
        );
    }

    // spec: rules:never-broken:6
    // CLAUDE.md, rule 7, as in
    // `lints_of_a_named_crate_that_differ_from_the_workspace_are_us004`: a
    // table is the same whatever the order of its keys, but not with
    // another value; an array is the same only element by element.
    #[test]
    fn lint_values_are_compared_element_by_element() {
        let tree = |workspace: &str, own: &str| {
            let workspace = WORKSPACE.replace("unwrap_used = \"deny\"", workspace);
            lines(&[
                ("Cargo.toml", &workspace),
                (
                    "crates/pdf-env/Cargo.toml",
                    &OWN.replace("unwrap_used = \"deny\"", own),
                ),
                ("crates/pdf-env/src/lib.rs", ""),
            ])
        };
        let differs = |what: &str| {
            format!(
                "US004 crates/pdf-env/Cargo.toml:5: the crate's lints are not the workspace's \
                 without `rust.unsafe_code`: `clippy.unwrap_used` is {what}"
            )
        };
        assert_eq!(
            tree(
                "unwrap_used = { level = \"deny\", priority = 1 }",
                "unwrap_used = { level = \"deny\", priority = 2 }"
            ),
            [differs(
                "`{ level = \"deny\", priority = 2 }` here and \
                 `{ level = \"deny\", priority = 1 }` in the workspace"
            )]
        );
        let array = "unwrap_used = [\"deny\", { a = 1, b = 2 }]";
        assert_eq!(
            tree(array, "unwrap_used = [\"deny\", { b = 2, a = 1 }]"),
            [""; 0]
        );
        assert_eq!(
            tree(array, "unwrap_used = [\"deny\"]"),
            [differs(
                "`[\"deny\"]` here and `[\"deny\", { a = 1, b = 2 }]` in the workspace"
            )]
        );
    }

    // spec: rules:never-broken:7
    // CLAUDE.md, rule 7, as in
    // `a_workspace_that_does_not_forbid_unsafe_code_is_us001`: a table of
    // lints written only through dotted keys has no line of its own; the
    // finding then names line 1.
    #[test]
    fn a_dotted_table_of_lints_is_reported_on_line_1() {
        let found = lines(&[(
            "Cargo.toml",
            "[workspace]\nmembers = []\n\n[workspace.lints]\nrust.missing_docs = \"deny\"\n",
        )]);
        assert_eq!(
            found,
            [
                "US001 Cargo.toml:1: the workspace does not forbid unsafe code: \
                 `[workspace.lints.rust]` lacks `unsafe_code = \"forbid\"`"
            ]
        );
    }

    // spec: rules:never-broken:6
    // CLAUDE.md, rule 7, as in
    // `a_nested_package_and_a_member_elsewhere_are_crates_of_their_own`: a
    // member named by its path is a crate even without a manifest, which
    // is then reported; one that leaves the tree is not the root, and is
    // reported as what it is, not as a pattern.
    #[test]
    fn a_member_is_a_crate_even_without_a_manifest() {
        let members = |list: &str| {
            let manifest = WORKSPACE.replace("members = []", &format!("members = [{list}]"));
            let mut facts = Facts::default();
            facts
                .files
                .insert("Cargo.toml".to_string(), manifest.into_bytes());
            let found: Vec<String> = check(&facts, &[ROOT])
                .iter()
                .map(ToString::to_string)
                .collect();
            (found, crates_of(&facts).0)
        };
        let (found, crates) = members("\"gone\"");
        assert_eq!(
            found,
            ["US001 gone/Cargo.toml:1: the crate has no manifest"]
        );
        assert_eq!(crates, BTreeSet::from(["gone".to_string()]));
        let (found, crates) = members("\"../x\"");
        assert_eq!(
            found,
            [
                "US001 Cargo.toml:2: the member `../x` is no relative path inside the tree; \
                 `lint-unsafe` reads members outside `crates/` and `tools/` by such a path only"
            ]
        );
        assert_eq!(crates, BTreeSet::new());
        let (found, _) = members("\"/\"");
        assert_eq!(
            found,
            [
                "US001 Cargo.toml:2: the member `/` is no relative path inside the tree; \
                 `lint-unsafe` reads members outside `crates/` and `tools/` by such a path only"
            ]
        );
    }

    // spec: rules:never-broken:6
    // CLAUDE.md, rule 7, as in `the_workspace_has_no_finding`, on a small
    // tree written to disk (cheap enough for every mutant of `read_tree`):
    // the root gives its manifest and, as a package, its Rust files; the
    // members and what `path` dependencies name, relative or absolute (by
    // the tree's resolved path), are read at depth, and a file whose name
    // only ends in `Cargo.toml` is no manifest.
    #[test]
    fn the_tree_is_read_from_disk_as_far_as_its_manifests_lead() {
        let root = std::env::temp_dir().join(format!("xtask-lint-unsafe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let resolved = root.canonicalize().unwrap();
        let resolved = resolved.to_str().unwrap();
        let manifest = format!(
            "[package]\nname = \"r\"\n\n[lints]\nworkspace = true\n\n[dependencies]\n\
             dep = {{ path = \"dep\" }}\n\n{}",
            WORKSPACE.replace("members = []", "members = [\"app\"]")
        );
        let a = format!("{INHERITS}\n[dependencies]\next = {{ path = \"{resolved}/ext\" }}\n");
        let far = "[dependencies]\nfar = { path = \"../../../far\" }\n";
        let files: [(&str, &str); 14] = [
            ("Cargo.toml", &manifest),
            ("README.md", "r\n"),
            ("src/main.rs", FORBID),
            ("app/Cargo.toml", INHERITS),
            ("app/src/lib.rs", ""),
            ("dep/Cargo.toml", INHERITS),
            ("dep/src/lib.rs", ""),
            ("ext/Cargo.toml", INHERITS),
            ("ext/src/lib.rs", ""),
            ("far/Cargo.toml", INHERITS),
            ("far/src/lib.rs", ""),
            ("tools/a/Cargo.toml", &a),
            ("tools/a/xCargo.toml", far),
            ("tools/a/src/lib.rs", FORBID),
        ];
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let read = read_tree(&root)
            .map(|(facts, roots)| (facts.files.keys().cloned().collect::<Vec<String>>(), roots));
        let found = findings(&root).map(|found| {
            found
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<String>>()
        });
        std::fs::remove_dir_all(&root).unwrap();
        let (paths, roots) = read.unwrap();
        assert_eq!(
            paths,
            [
                "Cargo.toml",
                "app/Cargo.toml",
                "app/src/lib.rs",
                "dep/Cargo.toml",
                "dep/src/lib.rs",
                "ext/Cargo.toml",
                "ext/src/lib.rs",
                "src/main.rs",
                "tools/a/Cargo.toml",
                "tools/a/src/lib.rs",
                "tools/a/xCargo.toml",
            ]
        );
        assert_eq!(roots, [resolved]);
        let lacks = |dir: &str| {
            format!("US001 {dir}/src/lib.rs:1: the crate root lacks `#![forbid(unsafe_code)]`")
        };
        assert_eq!(found.unwrap(), [lacks("app"), lacks("dep"), lacks("ext")]);
    }

    // spec: none - this module: files outside a crate (no `Cargo.toml` in
    // a directory below `crates/` or `tools/`, and no member of the
    // workspace) are not judged, and a tree without sources has no
    // findings.
    #[test]
    fn files_outside_a_crate_are_not_judged() {
        assert_eq!(lines(&[]), [""; 0]);
        assert_eq!(
            lines(&[
                ("tools/notes.rs", "unsafe fn f() {}\n"),
                ("tools/a/src/lib.rs", "unsafe fn f() {}\n"),
                ("docs/x.rs", "unsafe fn f() {}\n"),
            ]),
            [""; 0]
        );
    }

    // spec: rules:never-broken:6 rules:never-broken:7 rules:never-broken:8
    // CLAUDE.md, rule 7, the whole of it, on the workspace itself (phase
    // plan E0, 4.10: "Self-application: ... `lint-unsafe` on the
    // workspace"; exit criterion 13).
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn the_workspace_has_no_finding() {
        let found = findings(Path::new(crate::fixture_root())).unwrap();
        let printed: Vec<String> = found.iter().map(ToString::to_string).collect();
        assert_eq!(printed, [""; 0]);
    }
}
