//! `cargo xtask lint-keys`: dictionary keys read outside the generated
//! accessors (phase plan E1, 6.10, `KY001`; CLAUDE.md, "Specification
//! coverage": "Engine code reads dictionary keys through generated
//! accessors or through the untyped repair path, which is tagged
//! `// spec: none`").
//!
//! Over the `src/` files of the confined engine crates (those `lint-os`
//! confines), except the generated accessors in [`GENERATED`] and test
//! code, a **key read** is
//!
//! - a use of [`UNTYPED`] other than its definition (`fn get_untyped`): a
//!   call, and also a path to the method passed as a value, so that the
//!   untyped path cannot be reached without the tag;
//! - a byte-string literal (`b".."`, `br".."`) inside the parentheses of a
//!   call of a dictionary method of [`METHODS`]: every such literal names a
//!   key, with or without the `/` of a PDF name.
//!
//! Each statement that holds a key read has, directly above the line on
//! which the statement begins, a block of `//` comments in which the line
//! `// spec: none` is followed by a comment line that says where the
//! expectation comes from. A statement begins after the nearest `;`, `{`
//! or `}` before the key read, so a call split over lines is tagged once
//! above its first line.
//!
//! The check reads tokens, not expanded code: a key read built by a macro
//! is not seen (phase plan E1, 6.10: accepted, since engine crates are
//! `no_std` with few macros).

use crate::error::{Finding, XtaskError};
use crate::lint_os;
use crate::lint_unsafe::{Lines, code_of, crates_of, is_punct, prefix_of, read_tree};
use crate::process::{Facts, finding};
use std::collections::BTreeMap;
use std::path::Path;
use testkit::rustlex::{self, Literal, Token, TokenKind};

/// The code of the finding.
pub const CODE: &str = "KY001";
/// The generated accessors, which are exempt.
pub const GENERATED: &str = "crates/pdf-model/src/gen/";
/// The methods of the untyped repair path.
pub const UNTYPED: [&str; 2] = ["get_untyped", "get_raw"];
/// The methods that look a key up in a dictionary, or a name in the
/// `NameId` table.
pub const METHODS: [&str; 5] = ["get", "get_untyped", "get_raw", "contains_key", "lookup"];
/// The tag line.
pub const TAG: &str = "// spec: none";

/// What ends the statement before a key read: the statement it belongs to
/// begins after the nearest of these.
const STATEMENT_ENDS: [&str; 4] = [";", "{", "}", "=>"];

/// The findings of `cargo xtask lint-keys` on the tree in `facts`.
pub fn check(facts: &Facts) -> Vec<Finding> {
    let crates = crates_of(facts);
    let mut findings = Vec::new();
    for dir in crates.0.iter().filter(|dir| lint_os::confined(dir)) {
        let prefix = prefix_of(dir);
        let sources = format!("{prefix}src/");
        for path in crates.files(facts, dir, &prefix) {
            if !path.ends_with(".rs") || !path.starts_with(&sources) || path.starts_with(GENERATED)
            {
                continue;
            }
            // A file that is not UTF-8 is `lint-os`'s finding (`OS001`).
            if let Some(text) = facts.text(path) {
                findings.extend(file_findings(path, text));
            }
        }
    }
    findings
}

/// The name a token is, when it is an identifier.
fn name<'a>(text: &'a str, token: &Token) -> Option<&'a str> {
    (token.kind == TokenKind::Ident)
        .then(|| token.span.text(text))
        .flatten()
}

/// The key reads of one file, as (token index, text), in the order of the
/// file.
fn key_reads(text: &str, code: &[&Token], test: &[bool]) -> Vec<(usize, String)> {
    let depth: Vec<usize> = {
        // mutant-equivalent: (0usize -> 1usize) the depths differ by one
        // until a close saturates and agree after; only their order is read.
        let mut open = 0usize;
        code.iter()
            .map(|token| {
                if crate::lint_unsafe::closes(text, token) {
                    open = open.saturating_sub(1);
                }
                let here = open;
                if crate::lint_unsafe::opens(text, token) {
                    open += 1;
                }
                here
            })
            .collect()
    };
    let mut reads = Vec::new();
    for (at, token) in code.iter().enumerate() {
        if test.get(at).copied().unwrap_or(false) {
            continue;
        }
        let Some(method) = name(text, token) else {
            continue;
        };
        let defined = at
            .checked_sub(1)
            .and_then(|before| code.get(before))
            .is_some_and(|before| name(text, before) == Some("fn"));
        if defined {
            continue;
        }
        if UNTYPED.contains(&method) {
            reads.push((
                at,
                format!("the untyped repair path `{method}` is used without {TAG_WORDS}"),
            ));
        }
        let called = code
            .get(at + 1)
            .is_some_and(|next| is_punct(text, next, "("));
        if !METHODS.contains(&method) || !called {
            continue;
        }
        // mutant-equivalent: (+ -> *, 1 -> 0) the method's name neither
        // opens nor closes, so it has the depth of its `(`; (0 -> 1) `called`
        // holds, so the `(` exists.
        let level = depth.get(at + 1).copied().unwrap_or(0);
        for inside in at + 2..code.len() {
            // mutant-equivalent: (0 -> 1) `inside` is an index of `code`;
            // (<= -> ==) the depth moves by one per token, so the closing
            // `)` meets `level` before any token goes below it.
            if depth.get(inside).copied().unwrap_or(0) <= level {
                break;
            }
            let Some(literal) = code.get(inside) else {
                break;
            };
            if matches!(
                literal.kind,
                TokenKind::Literal(Literal::ByteStr | Literal::RawByteStr)
            ) {
                let written = literal.span.text(text).unwrap_or("");
                reads.push((
                    inside,
                    format!(
                        "the key {written} is written as a byte string for `{method}` without {TAG_WORDS}"
                    ),
                ));
            }
        }
    }
    reads.sort_by_key(|(at, _)| *at);
    reads
}

/// How a finding names what is missing.
const TAG_WORDS: &str = "`// spec: none` and a line of reason above the statement";

/// Whether the comment lines directly above the 1-based line `line` hold
/// [`TAG`] followed by a comment line that is not empty.
fn tagged(lines: &[&str], line: usize) -> bool {
    let above = lines.get(..line.saturating_sub(1)).unwrap_or(&[]);
    let start = above
        .iter()
        .rposition(|text| !text.trim_start().starts_with("//"))
        // mutant-equivalent: (+ -> *, 1 -> 0) the line taken in more is
        // not a comment, so it is neither the tag nor its reason.
        .map_or(0, |last| last + 1);
    let block = above.get(start..).unwrap_or(&[]);
    block.windows(2).any(|pair| {
        let [tag, reason] = pair else {
            return false;
        };
        tag.trim() == TAG
            && reason
                .trim()
                .strip_prefix("//")
                .is_some_and(|rest| !rest.trim().is_empty())
    })
}

/// The findings of one file.
fn file_findings(path: &str, text: &str) -> Vec<Finding> {
    let tokens = rustlex::tokens(text);
    let code = code_of(&tokens);
    let marks = lint_os::marks(text, &code);
    let offsets = Lines::of(text);
    let lines: Vec<&str> = text.lines().collect();
    let line_of = |at: usize| {
        code.get(at)
            // mutant-equivalent: (1 -> 0, 1 -> 2) `at` is always an index
            // of `code`.
            .map_or(1, |token| offsets.line(token.span.start))
    };
    // Whether the statement that begins on a line is tagged.
    let mut checked: BTreeMap<usize, bool> = BTreeMap::new();
    let mut findings = Vec::new();
    for (at, text_of) in key_reads(text, &code, &marks.test) {
        let begins = (0..at)
            .rev()
            .find(|before| {
                code.get(*before).is_some_and(|token| {
                    STATEMENT_ENDS.iter().any(|end| is_punct(text, token, end))
                })
            })
            .map_or(0, |end| end + 1);
        let start = line_of(begins);
        let ok = *checked
            .entry(start)
            .or_insert_with(|| tagged(&lines, start));
        if !ok {
            findings.push(finding(CODE, format!("{path}:{}", line_of(at)), text_of));
        }
    }
    findings
}

/// The findings of `cargo xtask lint-keys` on the tree below `root`.
pub fn findings(root: &Path) -> Result<Vec<Finding>, XtaskError> {
    let (facts, _) = read_tree(root)?;
    Ok(check(&facts))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    /// The findings on a tree of the given files below a workspace
    /// manifest; a manifest given as the empty text is a bare package.
    fn lines(files: &[(&str, &str)]) -> Vec<String> {
        let mut facts = Facts::default();
        facts
            .files
            .insert("Cargo.toml".to_string(), b"[workspace]\n".to_vec());
        for (path, text) in files {
            let text = if path.ends_with("Cargo.toml") && text.is_empty() {
                "[package]\nname = \"x\"\n"
            } else {
                text
            };
            facts
                .files
                .insert((*path).to_string(), text.as_bytes().to_vec());
        }
        check(&facts).iter().map(ToString::to_string).collect()
    }

    /// The findings on the library `lib` of the engine crate `crates/a`.
    fn engine(lib: &str) -> Vec<String> {
        lines(&[("crates/a/Cargo.toml", ""), ("crates/a/src/lib.rs", lib)])
    }

    fn at(line: usize, text: &str) -> String {
        format!("KY001 crates/a/src/lib.rs:{line}: {text}")
    }

    const UNTAGGED: &str = "the untyped repair path `get_untyped` is used without `// spec: none` and a line of reason above the statement";

    // spec: rules:coverage:31 rules:specs:9
    // CLAUDE.md, "Specification coverage": "Engine code reads dictionary
    // keys through generated accessors or through the untyped repair path,
    // which is tagged `// spec: none`." Phase plan E1, 6.10: "a fixture
    // with an untagged `get_untyped` fails; with the tag it passes".
    #[test]
    fn ky001_an_untagged_untyped_read_fails_and_a_tagged_one_passes() {
        let call = "pub fn f<D: DictView>(d: &D) -> bool {\n    d.get_untyped(KEY).is_some()\n}\n";
        assert_eq!(engine(call), [at(2, UNTAGGED)]);
        let tagged = "pub fn f<D: DictView>(d: &D) -> bool {\n    // spec: none\n    // Acrobat reads the key from damaged files (repair).\n    d.get_untyped(KEY).is_some()\n}\n";
        assert_eq!(engine(tagged), [] as [&str; 0]);
        // `Dict::get_raw` is the other untyped method.
        assert_eq!(
            engine("fn f(d: &Dict) {\n    let _ = Dict::get_raw(d, KEY);\n}\n"),
            [at(
                2,
                "the untyped repair path `get_raw` is used without `// spec: none` and a line of reason above the statement"
            )]
        );
        // A path to the method passed as a value is a use too; its
        // definition is not.
        assert_eq!(
            engine("fn f(d: &D) {\n    let _ = Some(d).map(D::get_untyped);\n}\n"),
            [at(2, UNTAGGED)]
        );
        assert_eq!(
            engine(
                "pub trait DictView {\n    fn get_untyped(&self, key: &[u8]) -> Option<u8>;\n}\n"
            ),
            [] as [&str; 0]
        );
        // The tag alone, or the tag as the last comment line, is not enough:
        // a line of reason follows it.
        for above in [
            "    // spec: none\n",
            "    // repair, as Acrobat does\n    // spec: none\n",
            "    // spec: none\n    //\n",
            "    // spec: none - repair\n    // as Acrobat does\n",
            "    // spec: none\n    // repair\n\n",
            "    /* spec: none */\n    // repair\n",
        ] {
            let text = format!("fn f(d: &D) {{\n{above}    d.get_untyped(KEY);\n}}\n");
            let line = 2 + above.lines().count();
            assert_eq!(engine(&text), [at(line, UNTAGGED)], "{above:?}");
        }
        // More comment lines around the tag are fine.
        assert_eq!(
            engine(
                "fn f(d: &D) {\n    // Repair.\n    // spec: none\n    // Acrobat reads it.\n    // See H.3.\n    d.get_untyped(KEY);\n}\n"
            ),
            [] as [&str; 0]
        );
    }

    // spec: rules:coverage:31
    // Phase plan E1, 6.10: "a byte-string literal that starts with `/` or
    // names a key, passed to a dictionary method" is a key read and needs
    // the tag.
    #[test]
    fn ky001_a_key_written_as_a_byte_string_for_a_dictionary_method() {
        for (call, method) in [
            ("d.get(b\"Type\")", "get"),
            ("d.get(br\"/Type\")", "get"),
            ("d.contains_key(b\"/Type\")", "contains_key"),
            ("NameId::lookup(b\"Type\")", "lookup"),
        ] {
            let text = format!("fn f(d: &D) {{\n    let _ = {call};\n}}\n");
            assert_eq!(
                engine(&text),
                [at(
                    2,
                    &format!(
                        "the key {} is written as a byte string for `{method}` without `// spec: none` and a line of reason above the statement",
                        call.split_once('(').unwrap().1.trim_end_matches(')')
                    )
                )],
                "{call}"
            );
        }
        // A call split over lines is tagged once, above its first line, and
        // the finding stands at the literal.
        let split =
            "fn f(d: &D) {\n    let _ = d\n        .get(\n            b\"Type\",\n        );\n}\n";
        assert_eq!(
            engine(split),
            [at(
                4,
                "the key b\"Type\" is written as a byte string for `get` without `// spec: none` and a line of reason above the statement"
            )]
        );
        let tagged = split.replace(
            "    let _ = d\n",
            "    // spec: none\n    // repair of a damaged trailer\n    let _ = d\n",
        );
        assert_eq!(engine(&tagged), [] as [&str; 0]);
        // A literal through a nested call counts; one outside the method's
        // parentheses, a string that is not bytes, and a key from the
        // `NameId` table do not.
        assert_eq!(
            engine("fn f(d: &D) {\n    let _ = d.get(id(b\"Type\"));\n}\n").len(),
            1
        );
        assert_eq!(
            engine(
                "fn f(d: &D) {\n    let _ = d.get(NameId::TYPE);\n    let _ = d.get(0).or(Some(b\"x\"));\n    let _ = d.get(\"Type\");\n    let _ = other(b\"Type\");\n}\n"
            ),
            [] as [&str; 0]
        );
        // Two key reads in one statement need one tag, and give a finding
        // each when it is missing.
        let two = "fn f(d: &D) {\n    let _ = d.get_untyped(b\"A\");\n}\n";
        assert_eq!(engine(two).len(), 2);
    }

    // spec: rules:coverage:31
    // Phase plan E1, 6.10: "Over the confined engine crates, excluding
    // `crates/pdf-model/src/gen/` and test code"; "a call inside `gen/`
    // passes"; "a macro-built call is not seen, which is accepted".
    #[test]
    fn ky001_reads_shipping_code_of_confined_engine_crates_only() {
        let read = "pub fn f(d: &D) {\n    d.get_untyped(KEY);\n}\n";
        let model = |path: &str| lines(&[("crates/pdf-model/Cargo.toml", ""), (path, read)]);
        assert_eq!(
            model("crates/pdf-model/src/gen/catalog.rs"),
            [] as [&str; 0]
        );
        assert_eq!(
            model("crates/pdf-model/src/view.rs"),
            [format!("KY001 crates/pdf-model/src/view.rs:2: {UNTAGGED}")]
        );
        // Not below `src/`: integration tests, benchmarks, fuzz targets.
        for path in ["tests/t.rs", "benches/b.rs", "fuzz/f.rs", "sim/w.rs"] {
            assert_eq!(
                lines(&[
                    ("crates/a/Cargo.toml", ""),
                    (&format!("crates/a/{path}"), read)
                ]),
                [] as [&str; 0],
                "{path}"
            );
        }
        // Not in a tool, nor in the crates `lint-os` exempts.
        for dir in ["tools/t", "crates/pdf-env", "crates/pdf-simd", "crates/ffi"] {
            assert_eq!(
                lines(&[
                    (&format!("{dir}/Cargo.toml"), ""),
                    (&format!("{dir}/src/lib.rs"), read)
                ]),
                [] as [&str; 0],
                "{dir}"
            );
        }
        // Not in test code inside a file.
        assert_eq!(
            engine(
                "#[cfg(test)]\nmod tests {\n    fn t(d: &D) {\n        d.get_untyped(KEY);\n    }\n}\n#[test]\nfn u(d: &D) {\n    d.get(b\"Type\");\n}\n"
            ),
            [] as [&str; 0]
        );
        // A comment, a string or a macro's tokens are not code.
        assert_eq!(
            engine(
                "// d.get_untyped(KEY)\nconst S: &str = \"d.get_untyped(KEY)\";\nfn f(d: &D) {\n    read!(d, Type);\n}\n"
            ),
            [] as [&str; 0]
        );
    }

    // spec: rules:coverage:31
    // Phase plan E1, 6.10: the tag stands "directly above the line on
    // which the statement begins"; a statement begins after the nearest
    // `;`, `{`, `}` or `=>` before the key read, or at the file's first
    // token when there is none.
    #[test]
    fn ky001_a_statement_begins_at_its_first_token() {
        // A file whose first statement is the key read, tagged on its first
        // two lines.
        assert_eq!(
            engine("// spec: none\n// repair\nuse a::get_untyped;\n"),
            [] as [&str; 0]
        );
        // The statement begins at the file's first token, not the second.
        assert_eq!(
            engine("static\n// spec: none\n// repair\nX: u8 = get_raw(KEY);\n"),
            [at(
                4,
                "the untyped repair path `get_raw` is used without `// spec: none` and a line of reason above the statement"
            )]
        );
        // It begins at the token after the end, not the one after that.
        assert_eq!(
            engine(
                "fn f(d: &D) {\n    let\n    // spec: none\n    // repair\n    x = d.get_untyped(KEY);\n}\n"
            ),
            [at(5, UNTAGGED)]
        );
        // A first token that ends a statement is an end too.
        assert_eq!(
            engine("{\n    // spec: none\n    // repair\n    d.get_untyped(KEY);\n}\n"),
            [] as [&str; 0]
        );
    }

    // spec: rules:coverage:31
    // Phase plan E1, 6.10: only literals "inside the parentheses of a call
    // of a dictionary method" are key reads, also after a nested call; the
    // findings come in the order of the file.
    #[test]
    fn ky001_the_parentheses_of_the_method_bound_its_literals() {
        let key = |at_line: usize| {
            at(
                at_line,
                "the key b\"Type\" is written as a byte string for `get` without `// spec: none` and a line of reason above the statement",
            )
        };
        assert_eq!(
            engine("fn f(d: &D) {\n    let _ = d.get(id(x), b\"Type\");\n}\n"),
            [key(2)]
        );
        assert_eq!(
            engine("fn f(d: &D) {\n    let _ = other(get(0), b\"Type\");\n}\n"),
            [] as [&str; 0]
        );
        assert_eq!(
            engine("fn f(d: &D) {\n    let _ = d.get(D::get_untyped, b\"Type\");\n}\n"),
            [at(2, UNTAGGED), key(2)]
        );
    }
}
