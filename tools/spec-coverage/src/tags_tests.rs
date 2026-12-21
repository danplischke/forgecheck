//! The unit tests of [`crate::tags`], cheap enough to run within the cap
//! of a mutant (U19-E1, U28-E1). Each reads a tag line, or scans a small
//! tree held in memory, and compares the tags and tests with those phase
//! plan E0, 2.6 and 6.3, and phase plan E1 give for it, worked out by hand.

use crate::MemTree;
use crate::tags::{self, Half, Scan, Word};

fn scan(files: &[(&str, &str)]) -> Scan {
    let mut tree = MemTree::new();
    for &(path, text) in files {
        tree.insert(path, text);
    }
    tags::scan(&tree).unwrap_or_else(|error| panic!("{error:?}"))
}

/// The tests of `files`, ordered by file: file, name, line, whether it
/// runs, and the lines of its tags.
fn tests(files: &[(&str, &str)]) -> Vec<(String, String, usize, bool, Vec<usize>)> {
    let scan = scan(files);
    let mut tests: Vec<_> = scan
        .tests
        .iter()
        .map(|test| {
            let lines = test
                .tags
                .iter()
                .map(|&tag| scan.tags.get(tag).map_or(0, |tag| tag.line))
                .collect();
            (
                test.file.clone(),
                test.name.clone(),
                test.line,
                test.runs,
                lines,
            )
        })
        .collect();
    tests.sort();
    tests
}

fn id(text: &str) -> Word {
    Word::Id(text.to_string())
}

fn bad(text: &str) -> Word {
    Word::Bad(text.to_string())
}

// spec: none - phase plan E0, 2.6: a tag is `none - <source>`, usable only
// with the dash and a source, or at least one word.
#[test]
fn a_none_tag_needs_a_dash_and_a_source() {
    for (comment, none, valid) in [
        ("// spec: none - plan", true, true),
        ("// spec: none -", true, false),
        ("// spec: none plan x", true, false),
        ("// spec: none", true, false),
        ("// spec:", false, false),
        ("// spec: A:b:1", false, true),
    ] {
        let tag = tags::parse_tag("f.rs", 7, comment);
        assert_eq!(
            (tag.none, tag.valid, tag.line),
            (none, valid, 7),
            "{comment}"
        );
    }
}

// spec: none - phase plan E1, 6.13: `reader` or `writer` after an ID or a
// range tag is the half it proves; a half after no ID, or after a half, is a
// bad word.
#[test]
fn a_half_follows_an_id_or_a_range() {
    let tag = tags::parse_tag(
        "f.rs",
        1,
        "// spec: reader A:b:1 writer A:b:2..3 reader writer",
    );
    let range = Word::Range {
        prefix: "A:b".to_string(),
        first: 2,
        last: 3,
    };
    assert_eq!(
        tag.words,
        [bad("reader"), id("A:b:1"), range, bad("writer")]
    );
    assert_eq!(
        tag.halves,
        [None, Some(Half::Writer), Some(Half::Reader), None]
    );
}

// spec: none - phase plan E0, 2.6 ("Range tags"): `@<tier>` names a tier; a
// range whose numbers or prefix cannot be read is a bad word.
#[test]
fn tiers_and_bad_ranges_are_read() {
    for (comment, tier, words) in [
        ("// spec: A:b:1 @x", true, vec![id("A:b:1")]),
        ("// spec: @", false, vec![id("@")]),
        ("// spec: A:b:x..2", false, vec![bad("A:b:x..2")]),
        ("// spec: A:b:1..y", false, vec![bad("A:b:1..y")]),
        ("// spec: Ab..2", false, vec![bad("Ab..2")]),
    ] {
        let tag = tags::parse_tag("f.rs", 1, comment);
        assert_eq!((tag.tier, tag.words), (tier, words), "{comment}");
    }
}

// spec: none - phase plan E1, SC017: a plain comment under a tag that holds
// only IDs (three or more fields of letters, digits and `.-_@*`), halves and
// tiers continues the tag.
#[test]
fn a_comment_of_only_ids_continues_a_tag() {
    for (comment, expected) in [
        ("// A:b:1", true),
        ("// A:b:1:2", true),
        ("//  A:b.c:1..3 reader @nightly", true),
        ("// A:b", false),
        ("// A:b:c,d", false),
        ("// A::1", false),
        ("// reader @x", false),
        ("// A:b:1 see", false),
        ("//", false),
    ] {
        assert_eq!(tags::only_ids(comment), expected, "{comment}");
    }
}

// spec: none - phase plan E0, 3.3 rule 8: the comment under a tag cites
// physical pages as `PDF page N` or `PDF pages A-B`, over two lines too.
#[test]
fn cited_pages_follow_the_words_pdf_page() {
    assert_eq!(
        tags::cited_pages(&["// ISO, p. 15 (PDF page", "// 17), and (PDF pages 3-5)."]),
        [(17, 17), (3, 5)]
    );
    assert_eq!(
        tags::cited_pages(&["// Table page 3, PDF p. 4, PDF page x"]),
        []
    );
}

// spec: none - phase plan E0, 6.3: the path of `include_str!` is taken
// relative to the source file, `.` and `..` resolved, none outside the tree.
#[test]
fn an_included_path_is_resolved_in_the_tree() {
    assert_eq!(
        tags::resolve("crates/a/tests/t.rs", "./data/../ids.tsv").as_deref(),
        Some("crates/a/tests/ids.tsv")
    );
    assert_eq!(
        tags::resolve("crates/a/t.rs", "..//x.tsv").as_deref(),
        Some("crates/x.tsv")
    );
    assert_eq!(tags::resolve("crates/a/tests/t.rs", "../../../../x"), None);
}

// spec: none - plan 2.10: a fuzz target is `<crate dir>/fuzz/<target>.rs`,
// a benchmark `<crate dir>/benches/<name>.rs`.
#[test]
fn a_target_is_a_file_in_fuzz_or_benches() {
    for (file, expected) in [
        ("crates/a/fuzz/parse.rs", true),
        ("crates/a/benches/b.rs", true),
        ("crates/a/src/fuzz.rs", false),
        ("crates/fuzz", false),
        ("fuzz", false),
    ] {
        assert_eq!(tags::is_target(file), expected, "{file}");
    }
}

// spec: none - phase plan E0, 6.3: "the `// spec:` comment directly above
// its attributes, else the first comment in the body"; the citation is the
// comment run under the tag up to a blank line; a test's line is that of
// its name; `#[ignore]` keeps it out of the `commit` tier.
#[test]
fn a_test_takes_the_tags_above_it_else_in_its_body() {
    let source = "// spec: A:b:1\n\
                  // A:b:2 reader\n\
                  // ISO, p. 3 (PDF page 5).\n\
                  // spec: A:b:3\n\
                  #[test]\n\
                  fn\n\
                  t\n\
                  () {}\n\
                  // spec: none - plan\n\
                  \n\
                  // (PDF page 9)\n\
                  #[test]\n\
                  #[ignore]\n\
                  fn second() {// spec: A:b:4\n\
                  }\n\
                  #[test]\n\
                  fn third() {// spec: A:b:5\n\
                  }\n";
    let file = "crates/a/src/lib.rs";
    let scan = scan(&[(file, source)]);
    // Per tag: its line, its continued lines and its cited pages.
    type Read = (usize, Vec<usize>, Vec<(u64, u64)>);
    let tags: Vec<Read> = scan
        .tags
        .iter()
        .map(|tag| (tag.line, tag.continued.clone(), tag.cited.clone()))
        .collect();
    assert_eq!(
        tags,
        [
            (1, vec![2], vec![(5, 5)]),
            (4, vec![], vec![]),
            (9, vec![], vec![]),
            (14, vec![], vec![]),
            (17, vec![], vec![])
        ]
    );
    assert_eq!(
        tests(&[(file, source)]),
        [
            (file.into(), "second".into(), 14, false, vec![9]),
            (file.into(), "t".into(), 7, true, vec![1, 4]),
            (file.into(), "third".into(), 17, true, vec![17])
        ]
    );
}

// spec: none - phase plan E0, 6.3: else the enclosing `mod`'s tag; a test
// runs in the `commit` tier unless ignored, also by `cfg_attr`, or under a
// `cfg` other than `cfg(test)`.
#[test]
fn a_test_takes_its_module_tag_and_its_tier_from_attributes() {
    let source = "// spec: A:b:1\n\
                  mod m {\n\
                  #[test]\n\
                  #[cfg_attr(miri, inline)]\n\
                  fn a() {}\n\
                  #[test]\n\
                  #[cfg_attr(miri, ignore)]\n\
                  fn b() {}\n\
                  }\n\
                  #[cfg(test)]\n\
                  mod n {\n\
                  #[test]\n\
                  fn c() {}\n\
                  #[cfg(unix)]\n\
                  #[test]\n\
                  fn d() {}\n\
                  }\n";
    let file = "crates/a/src/lib.rs";
    assert_eq!(
        tests(&[(file, source)]),
        [
            (file.into(), "a".into(), 5, true, vec![1]),
            (file.into(), "b".into(), 8, false, vec![1]),
            (file.into(), "c".into(), 13, true, vec![]),
            (file.into(), "d".into(), 16, false, vec![])
        ]
    );
}

// spec: none - phase plan E1, row S26, and plan 2.10: a test program
// without the harness counts the tagged functions its `main` calls by
// name, and itself when it begins with a tag; a fuzz target or benchmark is
// one test with the file-level tag.
#[test]
fn programs_and_targets_are_tests_of_their_own() {
    let manifest = "[package]\nname = \"a\"\n\n\
                    [[test]]\nname = \"alloc\"\nharness = false\n\n\
                    [[test]]\nname = \"other\"\npath = \"tests/other/main.rs\"\nharness = false\n\n\
                    [[test]]\nname = \"plain\"\n";
    let alloc = "//! Counting allocations.\n\
                 fn helper() {}\n\
                 // spec: A:b:1\n\
                 fn counted() {}\n\
                 // spec: A:b:2\n\
                 fn uncalled() {}\n\
                 // spec: A:b:3\n\
                 #[cfg(unix)]\n\
                 fn conditional() {}\n\
                 fn main() {\n\
                 counted();\n\
                 conditional();\n\
                 let _ = uncalled;\n\
                 x.helper();\n\
                 }\n\
                 mod inner {\n\
                 // spec: A:b:4\n\
                 fn counted() {}\n\
                 }\n";
    let other = "// spec: A:c:1\nfn main() {}\n";
    let plain = "// spec: A:c:2\nfn main() {}\n";
    let fuzz = "// spec: none - plan 2.10\n#![no_main]\n";
    let bench = "fn x() {}\n// spec: A:b:9\n";
    let found = tests(&[
        ("crates/a/Cargo.toml", manifest),
        ("crates/a/tests/alloc.rs", alloc),
        ("crates/a/tests/other/main.rs", other),
        ("crates/a/tests/plain.rs", plain),
        ("crates/a/fuzz/parse.rs", fuzz),
        ("crates/a/benches/speed.rs", bench),
    ]);
    let alloc = "crates/a/tests/alloc.rs";
    assert_eq!(
        found,
        [
            (
                "crates/a/benches/speed.rs".into(),
                "speed".into(),
                1,
                true,
                vec![]
            ),
            (
                "crates/a/fuzz/parse.rs".into(),
                "parse".into(),
                1,
                true,
                vec![1]
            ),
            (alloc.into(), "conditional".into(), 8, false, vec![7]),
            (alloc.into(), "counted".into(), 4, true, vec![3]),
            (
                "crates/a/tests/other/main.rs".into(),
                "main".into(),
                1,
                true,
                vec![1]
            )
        ]
    );
}

// spec: none - phase plan E0, 2.6 ("Range tags"): a file with a range tag
// records the first fields of the files it includes with `include_str!(..)`.
#[test]
fn a_range_tag_reads_the_ids_of_included_files() {
    let source = "// spec: A:b:1..3\n\
                  #[test]\n\
                  fn r() {\n\
                  let _ = include_str!(\"./ids.tsv\");\n\
                  let _ = include_bytes!(\"bytes.tsv\");\n\
                  let _ = include_str![\"brackets.tsv\"];\n\
                  let _ = include_str!(concat!(\"x\"));\n\
                  let _ = include_str!(\"../../../../out.tsv\");\n\
                  }\n";
    let scan = scan(&[
        ("crates/a/tests/r.rs", source),
        ("crates/a/tests/ids.tsv", "A:b:1\tq\n\nA:b:2\n"),
        ("crates/a/tests/bytes.tsv", "B:1\n"),
        ("crates/a/tests/brackets.tsv", "C:1\n"),
        ("out.tsv", "D:1\n"),
    ]);
    assert_eq!(
        scan.data,
        [(
            "crates/a/tests/r.rs".to_string(),
            ["A:b:1", "A:b:2"].map(String::from).into()
        )]
    );
}
