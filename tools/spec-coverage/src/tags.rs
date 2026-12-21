//! The `// spec:` tags of the Rust sources and the tests they belong to.
//! Phase plan E0, 2.6 ("Range tags") and 6.3:
//!
//! "Tag discovery: for each function with `#[test]` […], the `// spec:`
//! comment directly above its attributes, else the first comment in the
//! body, else the enclosing `mod`'s. Fuzz targets, benchmarks and sim
//! workloads need a file-level tag."
//!
//! A tag is a line comment that begins `// spec:`. After it stand either
//! `none - <source>`, or row IDs, range tags `<doc>:<section>:<a>..<b>` and
//! optionally `@<tier>`, separated by white space. After an ID or a range
//! tag may stand `reader` or `writer`, the half of the rows it proves (phase
//! plan E1, 6.13).

use std::collections::BTreeSet;

use testkit::rustlex::{self, Span, Token, TokenKind};
use testkit::tsv;

use crate::{Error, Tree};

/// One word of a tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Word {
    /// A row ID.
    Id(String),
    /// `<prefix>:<first>..<last>`: the IDs `<prefix>:<n>` for n from first
    /// to last.
    Range {
        /// `<doc>:<section>`.
        prefix: String,
        /// The first number.
        first: usize,
        /// The last number.
        last: usize,
    },
    /// A word that is neither: a range whose numbers cannot be read, or a
    /// half that follows no ID.
    Bad(String),
}

/// The half of a row a tag proves (phase plan E1, 6.13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Half {
    /// `reader`.
    Reader,
    /// `writer`.
    Writer,
}

/// One `// spec:` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    /// The source file.
    pub file: String,
    /// The line of the comment.
    pub line: usize,
    /// Whether it is `// spec: none - <source>`.
    pub none: bool,
    /// Whether the line is usable: `none` with a source, or at least one
    /// word.
    pub valid: bool,
    /// The IDs and ranges it names.
    pub words: Vec<Word>,
    /// Per word, the half written after it.
    pub halves: Vec<Option<Half>>,
    /// Whether it names a tier (`@nightly`), so that a test outside the
    /// `commit` tier still counts for its IDs.
    pub tier: bool,
    /// The physical pages that the comment under the tag cites, `(PDF page
    /// N)` or `(PDF pages A-B)`, each as first and last page (3.3 rule 8).
    pub cited: Vec<(u64, u64)>,
    /// The lines of the plain comments directly under the tag that hold
    /// only words of a tag: IDs lost to it unless prefixed `// spec:`
    /// (SC017).
    pub continued: Vec<usize>,
}

/// A function with `#[test]`, a fuzz target or a benchmark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Test {
    /// Whether this test contains only trivial assertions or an empty body.
    pub placeholder: bool,
    /// The source file.
    pub file: String,
    /// The line of the function's name; 1 for a fuzz target or benchmark.
    pub line: usize,
    /// The function's name; the file's stem for a fuzz target or benchmark.
    pub name: String,
    /// Whether it runs in the `commit` tier: not `#[ignore]`d and under no
    /// `cfg` other than `cfg(test)`.
    pub runs: bool,
    /// The tags that belong to it, as indices into [`Scan::tags`].
    pub tags: Vec<usize>,
}

/// What the sources hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    /// Every `// spec:` line, attached to a test or not.
    pub tags: Vec<Tag>,
    /// Every test.
    pub tests: Vec<Test>,
    /// Per source file that holds a range tag: the first fields of the
    /// lines of the data files it includes with `include_str!`.
    pub data: Vec<(String, BTreeSet<String>)>,
}

/// The directories whose Rust sources are scanned.
pub const ROOTS: [&str; 3] = ["crates", "src", "tools"];

/// Directories that are not entered: build output, and fixtures, whose
/// sources are data for a tool and no tests of the workspace.
pub const SKIP: [&str; 2] = ["fixtures", "target"];

/// Scans every `.rs` file below the [`ROOTS`] of `tree`.
pub fn scan(tree: &dyn Tree) -> Result<Scan, Error> {
    scan_names(tree, false)
}

/// Preserve inline module paths for exact libtest name matching.
pub fn scan_qualified(tree: &dyn Tree) -> Result<Scan, Error> {
    scan_names(tree, true)
}

fn scan_names(tree: &dyn Tree, qualified: bool) -> Result<Scan, Error> {
    let mut scan = Scan::default();
    let mut programs: BTreeSet<String> = BTreeSet::new();
    for root in ROOTS {
        for path in tree.files(root, &SKIP)? {
            if let Some(dir) = path.strip_suffix("/Cargo.toml") {
                programs.extend(harnessless(dir, &tree.need(&path)?));
            }
        }
    }
    for root in ROOTS {
        for path in tree.files(root, &SKIP)? {
            if path.ends_with(".rs") {
                let source = tree.need(&path)?;
                let program = programs.contains(&path);
                scan_file(tree, &path, &source, program, &mut scan, qualified)?;
            }
        }
    }
    Ok(scan)
}

/// The test programs without the test harness that the manifest of the
/// crate in `dir` declares: each `[[test]]` section with `harness = false`,
/// at its `path`, else at `tests/<name>.rs` (phase plan E1, row S26). Such
/// a program installs the counting allocator, so it cannot run under the
/// harness; its tests are the tagged functions its `main` calls.
fn harnessless(dir: &str, manifest: &str) -> Vec<String> {
    let mut programs = Vec::new();
    // Each piece after a line break and `[` is a section; the text before
    // the first header is none. The header loses its first `[` to the split.
    let text = format!("\n{manifest}");
    // mutant-equivalent: (replace 1 with 0) the first piece is empty or begins with a line
    // break, so its first line is never `[test]]`.
    for section in text.split("\n[").skip(1) {
        let mut lines = section.lines().map(str::trim);
        if lines.next() != Some("[test]]") {
            continue;
        }
        let lines: Vec<&str> = lines.collect();
        let value = |key: &str| {
            lines.iter().find_map(|line| {
                let (left, right) = line.split_once('=')?;
                (left.trim() == key).then(|| right.trim().trim_matches('"'))
            })
        };
        if value("harness") != Some("false") {
            continue;
        }
        let path = match (value("path"), value("name")) {
            (Some(path), _) => path.to_string(),
            (None, Some(name)) => format!("tests/{name}.rs"),
            (None, None) => continue,
        };
        programs.push(format!("{dir}/{path}"));
    }
    programs
}

/// Reads one tag line; `comment` begins `// spec:`.
pub(crate) fn parse_tag(file: &str, line: usize, comment: &str) -> Tag {
    let words: Vec<&str> = comment
        .strip_prefix("// spec:")
        .unwrap_or("")
        .split_whitespace()
        .collect();
    let mut tag = Tag {
        file: file.to_string(),
        line,
        none: words.first() == Some(&"none"),
        valid: !words.is_empty(),
        words: Vec::new(),
        halves: Vec::new(),
        tier: false,
        cited: Vec::new(),
        continued: Vec::new(),
    };
    if tag.none {
        tag.valid = words.get(1) == Some(&"-") && words.len() >= 3;
        return tag;
    }
    for word in words {
        let half = match word {
            "reader" => Some(Half::Reader),
            "writer" => Some(Half::Writer),
            _ => None,
        };
        if let Some(half) = half {
            match (tag.words.last(), tag.halves.last_mut()) {
                (Some(Word::Id(_) | Word::Range { .. }), Some(slot @ None)) => *slot = Some(half),
                _ => {
                    tag.words.push(Word::Bad(word.to_string()));
                    tag.halves.push(None);
                }
            }
        } else if word.len() > 1 && word.starts_with('@') {
            tag.tier = true;
        } else if let Some((head, last)) = word.split_once("..") {
            let range = head.rsplit_once(':').and_then(|(prefix, first)| {
                Some(Word::Range {
                    prefix: prefix.to_string(),
                    first: first.parse().ok()?,
                    last: last.parse().ok()?,
                })
            });
            tag.words
                .push(range.unwrap_or_else(|| Word::Bad(word.to_string())));
            tag.halves.push(None);
        } else {
            tag.words.push(Word::Id(word.to_string()));
            tag.halves.push(None);
        }
    }
    tag
}

/// Whether the comment line `comment` holds at least one word and only
/// words of a tag: row IDs or range tags (`<doc>:<section>:<n>`, at least
/// three non-empty fields of letters, digits and `.-_@*`), halves and tiers.
pub(crate) fn only_ids(comment: &str) -> bool {
    let words = || comment.trim_start_matches('/').split_whitespace();
    let field = |field: &str| {
        !field.is_empty()
            && field
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-_@*".contains(c))
    };
    let id = |word: &str| word.split(':').count() >= 3 && word.split(':').all(field);
    words().any(id)
        && words()
            .all(|word| id(word) || matches!(word, "reader" | "writer") || word.starts_with('@'))
}

/// The physical pages cited in the comment lines `comments`: after the
/// words `PDF page` or `PDF pages` a number or a range `A-B`. The words may
/// be spread over two lines.
pub(crate) fn cited_pages(comments: &[&str]) -> Vec<(u64, u64)> {
    let words: Vec<&str> = comments
        .iter()
        .flat_map(|comment| comment.trim_start_matches('/').split_whitespace())
        .collect();
    let mut cited = Vec::new();
    for window in words.windows(3) {
        let &[pdf, page, number] = window else {
            continue;
        };
        if pdf.trim_start_matches('(') != "PDF" || !matches!(page, "page" | "pages") {
            continue;
        }
        let number = number.trim_end_matches(|c: char| !c.is_ascii_digit());
        let (first, last) = number.split_once('-').unwrap_or((number, number));
        if let (Ok(first), Ok(last)) = (first.parse(), last.parse()) {
            cited.push((first, last));
        }
    }
    cited
}

/// Whether the file is a fuzz target or a benchmark (plan 2.10): `<crate
/// dir>/fuzz/<target>.rs` or `<crate dir>/benches/<name>.rs`.
pub(crate) fn is_target(file: &str) -> bool {
    let mut parts = file.rsplit('/');
    parts.next();
    matches!(parts.next(), Some("fuzz" | "benches"))
}

/// The 1-based line of the byte offset `offset` in `source`.
fn line_of(starts: &[usize], offset: usize) -> usize {
    starts.partition_point(|&start| start <= offset)
}

fn scan_file(
    tree: &dyn Tree,
    path: &str,
    source: &str,
    program: bool,
    scan: &mut Scan,
    qualified: bool,
) -> Result<(), Error> {
    let tokens = rustlex::tokens(source);
    let starts: Vec<usize> = std::iter::once(0)
        // mutant-equivalent: (replace + with *, replace 1 with 0) the starts become the line
        // feeds, and no comment, name or function begins at a line feed.
        .chain(source.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    // The tags of this file: token index → index into `scan.tags`.
    let mut here: Vec<(usize, usize)> = Vec::new();
    let mut ranged = false;
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != TokenKind::LineComment {
            continue;
        }
        let Some(comment) = token
            .span
            .text(source)
            .filter(|c| c.starts_with("// spec:"))
        else {
            continue;
        };
        let mut tag = parse_tag(path, line_of(&starts, token.span.start), comment);
        // The citation: the comment lines that follow without a blank line.
        let under: Vec<(usize, &str)> = tokens
            .iter()
            .skip(index + 1)
            .take_while(|next| match next.kind {
                TokenKind::Whitespace => next
                    .span
                    .text(source)
                    .is_some_and(|gap| gap.matches('\n').count() < 2),
                TokenKind::LineComment => next
                    .span
                    .text(source)
                    .is_some_and(|c| !c.starts_with("// spec:")),
                _ => false,
            })
            .filter(|next| next.kind == TokenKind::LineComment)
            .filter_map(|next| Some((next.span.start, next.span.text(source)?)))
            .collect();
        tag.continued = under
            .iter()
            .take_while(|(_, comment)| only_ids(comment))
            .map(|&(at, _)| line_of(&starts, at))
            .collect();
        let under: Vec<&str> = under.iter().map(|&(_, comment)| comment).collect();
        tag.cited = cited_pages(&under);
        ranged |= tag
            .words
            .iter()
            .any(|word| matches!(word, Word::Range { .. }));
        here.push((index, scan.tags.len()));
        scan.tags.push(tag);
    }
    if ranged {
        scan.data
            .push((path.to_string(), included_ids(tree, path, source, &tokens)?));
    }
    let items = rustlex::items(source).map_err(|error| Error::Source {
        path: path.to_string(),
        message: error.to_string(),
    })?;
    // The tag, if the token with this index is one.
    let tag_at = |(index, _): (usize, &Token)| -> Option<usize> {
        here.iter()
            .find(|(token, _)| *token == index)
            .map(|&(_, tag)| tag)
    };
    // The comments that stand directly before the token at `offset`, or
    // directly after it when `forward` is set: the tags among them.
    let tags_at = |offset: usize, forward: bool| -> Vec<usize> {
        let at = tokens.partition_point(|token| token.span.start < offset);
        let run: Box<dyn Iterator<Item = (usize, &Token)>> = if forward {
            Box::new(tokens.iter().enumerate().skip(at + 1))
        } else {
            Box::new(tokens.iter().enumerate().take(at).rev())
        };
        let mut found: Vec<usize> = run
            .take_while(|(_, token)| {
                matches!(token.kind, TokenKind::Whitespace | TokenKind::LineComment)
            })
            .filter_map(tag_at)
            .collect();
        found.sort_unstable();
        found
    };
    // The file-level tag: the tags among the comments the file begins with.
    let file_level: Vec<usize> = tokens
        .iter()
        .enumerate()
        .take_while(|(_, token)| {
            token.kind.is_trivia()
                || matches!(
                    token.kind,
                    TokenKind::InnerLineDoc | TokenKind::InnerBlockDoc
                )
        })
        .filter_map(tag_at)
        .collect();
    let attribute = |span: &Span| -> String {
        span.text(source)
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect()
    };
    let ignored = |text: &str| {
        text.starts_with("#[ignore") || (text.starts_with("#[cfg_attr(") && text.contains("ignore"))
    };
    let conditional = |text: &str| text.starts_with("#[cfg(") && text != "#[cfg(test)]";
    for function in items.functions.iter().filter(|function| function.test) {
        let mut attributes: Vec<String> = function.attributes.iter().map(attribute).collect();
        let mut tags = tags_at(function.span.start, false);
        if tags.is_empty()
            && let Some(body) = function.body
        {
            tags = tags_at(body.start, true);
        }
        let mut name = function.name.to_string();
        let mut module = function.module;
        while let Some(outer) = module.and_then(|index| items.modules.get(index)) {
            if qualified {
                name = format!("{}::{name}", outer.name);
            }
            attributes.extend(outer.attributes.iter().map(attribute));
            if tags.is_empty() {
                tags = tags_at(outer.span.start, false);
            }
            module = outer.parent;
        }
        // The name is the first token after the keyword `fn`.
        // mutant-equivalent: (replace < with <=) the first token of a test is the `#` of an
        // attribute or a doc comment, never `fn`.
        let from = tokens.partition_point(|t| t.span.start < function.span.start);
        let name_at = tokens
            .iter()
            .skip(from)
            .skip_while(|t| t.span.text(source) != Some("fn"))
            // mutant-equivalent: (replace 1 with 2) white space always stands between `fn` and
            // the name, and the search skips it.
            .skip(1)
            .find(|t| !t.kind.is_trivia())
            .map_or(function.span.start, |t| t.span.start);
        scan.tests.push(Test {
            placeholder: qualified && function.placeholder(source),
            file: path.to_string(),
            line: line_of(&starts, name_at),
            name,
            runs: !attributes.iter().any(|a| ignored(a) || conditional(a)),
            tags,
        });
    }
    // A test program without the harness: the tagged functions at the top
    // of the file that `main` calls by name, and the program as a whole
    // when the file begins with a tag (phase plan E1, row S26).
    if program {
        let called = called_by_main(source, &tokens, &items);
        for function in items.functions.iter().filter(|function| {
            function.module.is_none() && !function.test && called.contains(function.name)
        }) {
            let mut tags = tags_at(function.span.start, false);
            if tags.is_empty()
                && let Some(body) = function.body
            {
                tags = tags_at(body.start, true);
            }
            if tags.is_empty() {
                continue;
            }
            scan.tests.push(Test {
                placeholder: qualified && function.placeholder(source),
                file: path.to_string(),
                line: line_of(&starts, function.span.start),
                name: function.name.to_string(),
                runs: !function
                    .attributes
                    .iter()
                    .any(|span| conditional(&attribute(span))),
                tags,
            });
        }
    }
    // 2.10: a fuzz target is `<crate dir>/fuzz/<target>.rs`, a benchmark
    // `<crate dir>/benches/<name>.rs`; a test program without the harness
    // with a tag at its head counts as one test, as they do.
    if is_target(path) || (program && !file_level.is_empty()) {
        let stem = path.rsplit('/').next().unwrap_or(path);
        let stem = stem.trim_end_matches(".rs");
        scan.tests.push(Test {
            placeholder: false,
            file: path.to_string(),
            line: 1,
            name: stem.to_string(),
            runs: true,
            tags: file_level,
        });
    }
    Ok(())
}

/// The names that the body of the function `main` at the top of the text
/// calls directly: an identifier followed by `(` and preceded by neither
/// `.` nor `::`.
fn called_by_main<'a>(
    source: &'a str,
    tokens: &[Token],
    items: &rustlex::Items<'a>,
) -> BTreeSet<&'a str> {
    let Some(body) = items
        .functions
        .iter()
        .find(|function| function.module.is_none() && function.name == "main")
        .and_then(|function| function.body)
    else {
        return BTreeSet::new();
    };
    let solid: Vec<&Token> = tokens
        .iter()
        .filter(|token| !token.kind.is_trivia())
        // mutant-equivalent: (replace > with >=, replace < with <=) the tokens at the bounds are
        // `{` and the one after `}`; at the top of a file neither is a name called with `(`.
        .filter(|token| token.span.start > body.start && token.span.start < body.end)
        .collect();
    let text = |token: &Token| token.span.text(source).unwrap_or("");
    let mut called = BTreeSet::new();
    for (at, token) in solid.iter().enumerate() {
        let open = solid.get(at + 1).is_some_and(|next| text(next) == "(");
        let before = at.checked_sub(1).and_then(|at| solid.get(at));
        let qualified = before.is_some_and(|before| matches!(text(before), "." | "::"));
        if token.kind == TokenKind::Ident && open && !qualified {
            called.insert(text(token));
        }
    }
    called
}

/// The first fields of the lines of every file that `source` includes with
/// `include_str!("<path>")`, the path taken relative to the source file.
fn included_ids(
    tree: &dyn Tree,
    path: &str,
    source: &str,
    tokens: &[Token],
) -> Result<BTreeSet<String>, Error> {
    let mut ids = BTreeSet::new();
    let solid: Vec<&Token> = tokens.iter().filter(|t| !t.kind.is_trivia()).collect();
    for window in solid.windows(4) {
        let [name, bang, open, literal] = window else {
            continue;
        };
        let text = |token: &Token| token.span.text(source).unwrap_or("");
        if text(name) != "include_str" || text(bang) != "!" || text(open) != "(" {
            continue;
        }
        let Some(relative) = text(literal)
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
        else {
            continue;
        };
        let Some(target) = resolve(path, relative) else {
            continue;
        };
        if let Some(data) = tree.text(&target)? {
            ids.extend(
                tsv::rows(&data)
                    .iter()
                    .filter_map(|row| row.fields.first())
                    .map(|field| field.to_string()),
            );
        }
    }
    Ok(ids)
}

/// `relative` as seen from the directory of the file `from`, with `..`
/// resolved; `None` when it leaves the tree.
pub(crate) fn resolve(from: &str, relative: &str) -> Option<String> {
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in relative.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}
