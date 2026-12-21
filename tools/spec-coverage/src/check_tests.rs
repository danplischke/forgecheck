//! The unit tests of [`crate::check`], cheap enough to run within the cap
//! of a mutant (U19-E1, U28-E1). Each checks the accepting fixture of
//! `tests/fixtures/base`, held in memory, with one change, and compares the
//! findings and facts with those phase plan E0, 2.6, and phase plan E1
//! give for it, worked out by hand.

use crate::check::{self, Options};
use crate::{Checked, MemTree, Tree};

/// The files of `tests/fixtures/base`; a Rust source of it is stored as
/// `.rs.txt`.
const BASE: [(&str, &str); 14] = [
    (
        "docs/deviations.md",
        include_str!("../tests/fixtures/base/docs/deviations.md"),
    ),
    (
        "docs/guide.md",
        include_str!("../tests/fixtures/base/docs/guide.md"),
    ),
    (
        "spec-coverage/documents.tsv",
        include_str!("../tests/fixtures/base/spec-coverage/documents.tsv"),
    ),
    (
        "spec-coverage/guide.tsv",
        include_str!("../tests/fixtures/base/spec-coverage/guide.tsv"),
    ),
    (
        "spec-coverage/memo.tsv",
        include_str!("../tests/fixtures/base/spec-coverage/memo.tsv"),
    ),
    (
        "spec-coverage/paper.tsv",
        include_str!("../tests/fixtures/base/spec-coverage/paper.tsv"),
    ),
    (
        "spec-coverage/unrowed.tsv",
        include_str!("../tests/fixtures/base/spec-coverage/unrowed.tsv"),
    ),
    (
        "specs-text/paper.md",
        include_str!("../tests/fixtures/base/specs-text/paper.md"),
    ),
    (
        "specs/README.md",
        include_str!("../tests/fixtures/base/specs/README.md"),
    ),
    (
        "specs/SOURCES.tsv",
        include_str!("../tests/fixtures/base/specs/SOURCES.tsv"),
    ),
    (
        "specs/text/memo.txt",
        include_str!("../tests/fixtures/base/specs/text/memo.txt"),
    ),
    (
        "tools/demo/src/lib.rs",
        include_str!("../tests/fixtures/base/tools/demo/src/lib.rs.txt"),
    ),
    (
        "tools/demo/tests/data/cases.tsv",
        include_str!("../tests/fixtures/base/tools/demo/tests/data/cases.tsv"),
    ),
    ("spec-coverage/phases.tsv", "phase\n"),
];

pub(crate) fn base() -> MemTree {
    let mut tree = MemTree::new();
    for (path, text) in BASE {
        tree.insert(path, text);
    }
    tree
}

/// The base with each `(path, old, new)` edit made; `old` occurs once.
pub(crate) fn edited(edits: &[(&str, &str, &str)]) -> MemTree {
    let mut tree = base();
    for &(path, old, new) in edits {
        let text = tree.need(path).unwrap_or_default();
        assert_eq!(text.matches(old).count(), 1, "`{old}` in {path}");
        tree.insert(path, text.replace(old, new));
    }
    tree
}

fn run(tree: &MemTree) -> Checked {
    check::check(tree, &Options::default()).unwrap_or_else(|error| panic!("{error:?}"))
}

/// The findings as `CODE file:line`.
fn found(tree: &MemTree) -> Vec<String> {
    run(tree)
        .findings
        .iter()
        .map(|f| format!("{} {}:{}", f.code, f.file, f.line))
        .collect()
}

// spec: none - phase plan E0, 2.6: the accepting fixture has no finding.
#[test]
fn the_base_has_no_finding() {
    assert_eq!(found(&base()), Vec::<String>::new());
}

/// `tree` with each `(path, text)` appended to its file.
fn appended(tree: &mut MemTree, additions: &[(&str, &str)]) {
    for &(path, more) in additions {
        let text = tree.need(path).unwrap_or_default();
        tree.insert(path, format!("{text}{more}"));
    }
}

/// The findings as `CODE file:line text`.
fn said(tree: &MemTree) -> Vec<String> {
    run(tree)
        .findings
        .iter()
        .map(|f| format!("{} {}:{} {}", f.code, f.file, f.line, f.text))
        .collect()
}

fn row<'a>(checked: &'a Checked, id: &str) -> &'a check::RowFact {
    checked
        .rows
        .iter()
        .find(|row| row.id == id)
        .unwrap_or_else(|| panic!("no row {id}"))
}

const LIMITS_1: &str = "test: hostile_input_is_refused;";

// spec: none - phase plan E0, 2.6, SC007: "a deviation without `test:
// <name>` naming an existing test and an entry in `docs/deviations.md`".
#[test]
fn a_deviation_needs_its_entry_and_an_existing_test() {
    let finding = ["SC007 spec-coverage/guide.tsv:11"];
    let tree = edited(&[(
        "docs/deviations.md",
        "1. 2026-12-01: `guide:limits:1` follows real files.",
        "",
    )]);
    assert_eq!(found(&tree), finding);
    let tree = edited(&[("spec-coverage/guide.tsv", LIMITS_1, "test: missing_test;")]);
    assert_eq!(found(&tree), finding);
}

// spec: none - phase plan E0, 2.10: a fuzz target is a test of its file,
// named by its stem on line 1; a deviation names a `#[test]` function, which
// a target is not. A `#[test]` on line 1 is one.
#[test]
fn a_deviation_names_a_test_function_not_a_target() {
    let mut tree = edited(&[("spec-coverage/guide.tsv", LIMITS_1, "test: parse;")]);
    tree.insert(
        "tools/demo/fuzz/parse.rs",
        "//! Parses.\n// spec: none - no panic on arbitrary bytes\nfn main() {}\n",
    );
    assert_eq!(found(&tree), ["SC007 spec-coverage/guide.tsv:11"]);
    let mut tree = edited(&[("spec-coverage/guide.tsv", LIMITS_1, "test: one;")]);
    tree.insert(
        "tools/demo/tests/one.rs",
        "#[test] fn one() {\n    // spec: none - the line-1 case\n}\n",
    );
    assert_eq!(found(&tree), Vec::<String>::new());
}

// spec: none - phase plan E0, 2.6: the facts of a row, its physical page
// (a paged document's `p<N>`), and whether its reason begins "not checkable
// by a tool, because" (rules, "Statuses").
#[test]
fn a_row_states_its_page_and_whether_it_is_uncheckable() {
    // One run, to stay within the cap of a mutant: the not-applicable row
    // `guide:kinds:4` and the planned row `guide:limits:2` both get the
    // reason; only the first is uncheckable.
    let reason = "not checkable by a tool, because it is advice";
    let checked = run(&edited(&[
        (
            "spec-coverage/guide.tsv",
            "a remark that states no behaviour",
            reason,
        ),
        (
            "spec-coverage/guide.tsv",
            "typed errors.\t-\tplanned\tE0a\t\tr",
            &format!("typed errors.\t-\tplanned\tE0a\t{reason}\tr"),
        ),
    ]));
    assert_eq!(row(&checked, "paper:1:1").page, Some(1));
    assert_eq!(row(&checked, "paper:2:2").page, Some(2));
    assert_eq!(row(&checked, "guide:intro:1").page, None);
    assert!(row(&checked, "guide:kinds:4").uncheckable);
    assert!(!row(&checked, "guide:limits:2").uncheckable);
}

// spec: none - phase plan E0, 2.6, SC001: `replaces:` names an existing
// row (rules, "Requirement list": "Errata rows replace the text they
// correct").
#[test]
fn a_replacement_names_an_existing_row() {
    let tree = edited(&[(
        "spec-coverage/guide.tsv",
        "typed errors.\t-\tplanned\tE0a\t\tr",
        "typed errors.\t-\tplanned\tE0a\treplaces: guide:nope:9\tr",
    )]);
    assert_eq!(found(&tree), ["SC001 spec-coverage/guide.tsv:12"]);
}

// spec: none - phase plan E0, 2.6: findings are sorted, and a finding
// stated twice is stated once.
#[test]
fn a_finding_is_stated_once() {
    let mut tree = base();
    appended(
        &mut tree,
        &[("tools/demo/src/lib.rs", "\n// spec: reader reader\n")],
    );
    assert_eq!(
        said(&tree),
        ["SC004 tools/demo/src/lib.rs:28 `reader` follows no ID, or a half"]
    );
}

// spec: none - phase plan E0, 2.6: `phases.tsv` is the header `phase`, then
// one phase per line.
#[test]
fn the_phases_are_a_header_and_one_phase_per_line() {
    let lines = |text: &str| {
        let mut tree = base();
        tree.insert("spec-coverage/phases.tsv", text);
        found(&tree)
    };
    assert_eq!(
        lines("phase\nphase\n"),
        ["SC001 spec-coverage/phases.tsv:2"]
    );
    assert_eq!(lines("E0a\n"), ["SC001 spec-coverage/phases.tsv:1"]);
}

// spec: none - phase plan E0, 2.6, SC012: "a registered document without a
// row in `specs/SOURCES.tsv` and a line in `specs/README.md`".
#[test]
fn a_document_is_listed_in_sources_and_readme() {
    let finding = ["SC012 spec-coverage/documents.tsv:4"];
    let tree = edited(&[(
        "specs/SOURCES.tsv",
        "text/memo.txt\thttps://example.invalid/memo.txt\n",
        "",
    )]);
    assert_eq!(found(&tree), finding);
    let tree = edited(&[(
        "specs/README.md",
        "- `text/memo.txt`: the memo format\n",
        "",
    )]);
    assert_eq!(found(&tree), finding);
}

// spec: none - phase plan E0, 2.6, SC009: a quote of at least three words,
// or one token of 12 or more characters.
#[test]
fn a_quote_is_three_words_or_one_long_token() {
    let with_row = |path: &str, row: &str| {
        let mut tree = base();
        appended(&mut tree, &[(path, row)]);
        found(&tree)
    };
    let paper = "spec-coverage/paper.tsv";
    assert_eq!(
        with_row(paper, "paper:2:3\tp2\tValues are\t-\tplanned\tE0a\t\tr\n"),
        ["SC009 spec-coverage/paper.tsv:6"]
    );
    assert_eq!(
        with_row(paper, "paper:1:3\tp1\thalf-upward\t-\tplanned\tE0a\t\tr\n"),
        ["SC009 spec-coverage/paper.tsv:6"]
    );
    assert_eq!(
        with_row(
            "spec-coverage/memo.tsv",
            "memo:2:3\tL6/L10\tInformational\t-\tplanned\tE0a\tkind: grammar\tr\n"
        ),
        Vec::<String>::new()
    );
}

// spec: none - phase plan E0, 2.6, SC002: the quote begins on the line the
// loc names; a rejected row has no source, and the rows after it keep
// theirs, and its sentence is quoted by none.
#[test]
fn a_quote_begins_on_its_line() {
    let tree = edited(&[(
        "spec-coverage/guide.tsv",
        "guide:intro:1\tL1/L3",
        "guide:intro:1\tL1/L4",
    )]);
    // The rejected row quotes nothing, so its sentence is uncovered.
    assert_eq!(
        found(&tree),
        ["SC015 docs/guide.md:3", "SC002 spec-coverage/guide.tsv:2"]
    );
    let checked = run(&tree);
    assert_eq!(row(&checked, "guide:intro:1").source, None);
    let kinds = row(&checked, "guide:kinds:1").source.clone();
    assert_eq!(
        kinds.map(|source| (source.first, source.last)),
        Some((7, 7))
    );
}

// spec: none - phase plan E0, 3.3 rule 6: an item is the token "surrounding
// punctuation and backticks ignored".
#[test]
fn an_item_is_a_token_without_its_punctuation() {
    for (token, item, same) in [
        ("x", "y", false),
        ("`ledger`", "ledger", true),
        ("ledger.", "`ledger`", true),
        ("--", "--", true),
        ("-", "--", false),
        ("a.", "b", false),
    ] {
        assert_eq!(check::same_item(token, item), same, "{token} {item}");
    }
}

// spec: none - phase plan E0, 2.6, SC007: "`not-applicable` without a reason
// of 10 characters".
#[test]
fn not_applicable_needs_a_reason_of_ten_characters() {
    let reason = |note: &str| {
        found(&edited(&[(
            "spec-coverage/guide.tsv",
            "a remark that states no behaviour",
            note,
        )]))
    };
    assert_eq!(reason("123456789"), ["SC007 spec-coverage/guide.tsv:6"]);
    assert_eq!(reason("1234567890"), Vec::<String>::new());
}

// spec: none - phase plan E0, 2.6, SC014: the kind of a row is one of its
// document's kinds.
#[test]
fn a_kind_is_one_of_the_documents() {
    let tree = edited(&[(
        "spec-coverage/memo.tsv",
        "feed.\t-\tplanned\tE0a\tkind: grammar",
        "feed.\t-\tplanned\tE0a\tkind: nonsense",
    )]);
    assert_eq!(found(&tree), ["SC014 spec-coverage/memo.tsv:4"]);
}

// spec: none - phase plan E0, 2.6, SC008: the source of a row is the lines
// its quote spans, with their SHA-256 (FIPS 180-4; computed by `shasum -a
// 256`); the project's own documents have no registered hash.
#[test]
fn a_row_has_the_source_of_its_quote() {
    let checked = run(&base());
    assert_eq!(
        row(&checked, "guide:intro:1").source,
        Some(check::Source {
            path: "docs/guide.md".to_string(),
            first: 3,
            last: 3,
            hash: "9c92e4a6d0d033c994dba2e9ae37ee23b4cadaea308567b7707c1e88140d20c0".to_string(),
            own: true,
        })
    );
    assert!(
        row(&checked, "paper:1:1")
            .source
            .as_ref()
            .is_some_and(|s| !s.own)
    );
}

// spec: none - phase plan E0, appendix A: `unrowed.tsv` has its header and
// five fields per line, a line range, and a registered document that is no
// model.
#[test]
fn an_unrowed_line_is_well_formed() {
    let tree = edited(&[("spec-coverage/unrowed.tsv", "class\treason", "class\twhy")]);
    assert_eq!(found(&tree), ["SC001 spec-coverage/unrowed.tsv:1"]);
    for line in ["guide\tL40\tL40\tlink\n", "nope\tL1\tL1\tlink\tx\n"] {
        let mut tree = base();
        appended(&mut tree, &[("spec-coverage/unrowed.tsv", line)]);
        assert_eq!(
            found(&tree),
            ["SC001 spec-coverage/unrowed.tsv:5"],
            "{line}"
        );
    }
    let tree = edited(&[(
        "spec-coverage/unrowed.tsv",
        "memo\tL16\tL16",
        "memo\tL15\tL16",
    )]);
    assert_eq!(found(&tree), Vec::<String>::new());
}

// spec: none - phase plan E1, 3.3: a paged document claims the pages its
// rows cite; a page that none cites holds no sentence that is listed.
#[test]
fn an_uncited_page_is_not_claimed() {
    let mut tree = edited(&[(
        "spec-coverage/documents.tsv",
        "0d9764964268460fee5aa88d1efb77b439e9bab6e9d4741d705c6f79b263dd25",
        "-",
    )]);
    appended(
        &mut tree,
        &[(
            "specs-text/paper.md",
            "\n<!-- page 3 -->\nUncited words here.\n",
        )],
    );
    let lines: Vec<usize> = run(&tree)
        .unrowed
        .iter()
        .filter(|unrowed| unrowed.document == "paper")
        .map(|unrowed| unrowed.line)
        .collect();
    assert_eq!(lines, [2, 5]);
}

// spec: none - phase plan E0, 2.6, SC018: a row on a page that the document
// neither claims nor names under `partly:` is told once for the page, at its
// first row, with the sentences there that no row quotes (page 1 has two,
// page 2 none, as `uncovered` lists them). A page that `partly:` names and no
// row cites is told at the registry line.
#[test]
fn a_row_on_a_page_that_the_document_does_not_name_is_told() {
    const REGISTRY: &str = "spec-coverage/documents.tsv";
    const PAGES: &str = "paper.pdf\t-\tprinted: -1; partly: p1-p2";
    let says = |claims: &str, partly: &str| {
        let entry = format!("paper.pdf\t{claims}\tprinted: -1{partly}");
        let findings = said(&edited(&[(REGISTRY, PAGES, &entry)]));
        let told = findings.into_iter().filter(|f| f.starts_with("SC018"));
        told.collect::<Vec<_>>()
    };
    let page = |line: usize, page: u64, sentences: usize| {
        format!(
            "SC018 spec-coverage/paper.tsv:{line} `paper` does not name p{page}, which 2 of its \
             rows cite, under `claims` or `partly`; {sentences} sentences there have no row"
        )
    };
    let none = Vec::<String>::new();
    assert_eq!(says("-", "; partly: p1-p2"), none);
    assert_eq!(says("p1-p2", ""), none);
    assert_eq!(says("p1", "; partly: p2"), none);
    assert_eq!(says("-", ""), [page(2, 1, 2), page(4, 2, 0)]);
    assert_eq!(says("p2", ""), [page(2, 1, 2)]);
    assert_eq!(says("-", "; partly: p1"), [page(4, 2, 0)]);
    assert_eq!(
        says("-", "; partly: p1-p4000000000"),
        ["SC018 spec-coverage/documents.tsv:3 `partly` names p3, which no row of `paper` cites"]
    );
}

/// The base with a section `Extra` appended to the guide from line 41 on,
/// claimed, and the rows of `rows` added to it.
fn extra(rows: &str) -> MemTree {
    let mut tree = edited(&[("spec-coverage/documents.tsv", "L18-L40", "L18-L60")]);
    appended(
        &mut tree,
        &[
            (
                "docs/guide.md",
                "\n## Extra\n\n| x. y | z z z |\n| p. q |\nw v u.\n\n<table>\n\
                 <tr><td>a</td></tr>\n<tr><td>b</td> <td>c</td></tr>\n</table>\n\n\
                 Alpha one. Beta gamma delta.\n\n- First words here. Item x\nc.\n",
            ),
            ("spec-coverage/guide.tsv", rows),
        ],
    );
    tree
}

const EXTRA_ROWS: &str = "guide:extra:1\tL42/L44\tz z z\t-\tplanned\tE0a\t\tr\n\
                          guide:extra:2\tL42/L45\tq | w\t-\tplanned\tE0a\t\tr\n\
                          guide:extra:3\tL42/L50\t<td>c</td></tr>\t-\tplanned\tE0a\t\tr\n\
                          guide:extra:4\tL42/L53\tBeta gamma delta.\t-\tplanned\tE0a\titem: Alpha\tr\n\
                          guide:extra:5\tL42/L55\tFirst words here.\t-\tplanned\tE0a\titem: Item\tr\n";

// spec: none - phase plan E0, 2.6, SC015, and step A6 of phase E0a: a
// sentence counts as quoted when a quote stands in it, when it stands in
// the first cell of a table line and a quote in another cell of that line,
// or when it holds the item of an item row and stands in its block.
#[test]
fn a_sentence_is_quoted_in_itself_beside_its_cell_or_by_its_item() {
    // L44: `x.` and `y` stand in the first cell beside `z z z`. L45: `p.`
    // stands in a first cell with no other cell; the quote `q | w` begins
    // after it. L49: `a` is a row of one cell. L50: `b` stands beside the
    // quoted `c`. L53: `Alpha one.` holds the item and begins its block.
    // L55: `Item x c.` holds the item but runs past its block, the item of
    // L55 alone.
    assert_eq!(
        found(&extra(EXTRA_ROWS)),
        [
            "SC015 docs/guide.md:45",
            "SC015 docs/guide.md:49",
            "SC015 docs/guide.md:55"
        ]
    );
}

/// The text `uncovered` lists for the sentence on line 40 of the guide when
/// it is `sentence`.
fn shown(sentence: &str) -> Vec<String> {
    let tree = edited(&[("docs/guide.md", "See the ledger for numbers.", sentence)]);
    run(&tree)
        .unrowed
        .iter()
        .filter(|unrowed| unrowed.line == 40)
        .map(|unrowed| unrowed.text.clone())
        .collect()
}

// spec: none - phase plan E0, 2.6: `uncovered` shows a sentence of more than
// 80 characters as its first 77 and `...`.
#[test]
fn a_long_sentence_is_shown_cut_at_80_characters() {
    let words = "abcd ".repeat(15);
    let eighty = format!("{words}ends.");
    assert_eq!(eighty.len(), 80);
    assert_eq!(shown(&eighty), std::slice::from_ref(&eighty));
    assert_eq!(shown(&format!("{words}ended.")), [format!("{words}en...")]);
}

// spec: none - phase plan E1, 3.5: a `running-head` range holds no sentence
// with a modal verb; another class may.
#[test]
fn a_running_head_holds_no_modal_verb() {
    // One run, to stay within the cap of a mutant: L40 is a running head
    // with a modal verb, L42 a link with one, L44 a running head without.
    let mut tree = edited(&[
        ("spec-coverage/documents.tsv", "L18-L40", "L18-L44"),
        (
            "spec-coverage/unrowed.tsv",
            "L40\tL40\tlink\ta pointer to the ledger",
            "L40\tL40\trunning-head\ta pointer to the ledger\n\
             guide\tL42\tL42\tlink\ta pointer to the notes\n\
             guide\tL44\tL44\trunning-head\ta pointer to the index",
        ),
        (
            "docs/guide.md",
            "See the ledger for numbers.",
            "See the ledger, you must.",
        ),
    ]);
    appended(
        &mut tree,
        &[(
            "docs/guide.md",
            "\nSee the notes, you must.\n\nSee the index for more.\n",
        )],
    );
    assert_eq!(found(&tree), ["SC015 spec-coverage/unrowed.tsv:2"]);
}

// spec: none - phase plan E0, 3.3 rule 2: a line stands on the page whose
// range holds it; a marker line on none.
#[test]
fn a_line_stands_on_the_page_that_holds_it() {
    let pages = std::collections::BTreeMap::from([(1, (2, 5)), (2, (8, 10))]);
    assert_eq!(check::page_of(&pages, 3), Some(1));
    assert_eq!(check::page_of(&pages, 9), Some(2));
    assert_eq!(check::page_of(&pages, 6), None);
}

// spec: none - phase plan E1, 3.5, "Reason format": the reason of a paged
// document's range begins `p<N>` or `p<N>-p<M>`.
#[test]
fn a_paged_reason_begins_with_its_pages() {
    let mut tree = base();
    appended(
        &mut tree,
        &[(
            "spec-coverage/unrowed.tsv",
            "paper\tL2\tL2\tdescription\tnonsense\n",
        )],
    );
    assert_eq!(found(&tree), ["SC001 spec-coverage/unrowed.tsv:5"]);
}

/// The base with the model of `tests/model.rs` registered, one row of it.
fn model(loc: &str) -> MemTree {
    let mut tree = base();
    for (set, kids) in [("1.0", ""), ("2.0", "Kids\tarray\t2.0\n")] {
        tree.insert(
            &format!("specs/machine-readable/model/tsv/{set}/Thing.tsv"),
            format!("Key\tType\tSinceVersion\nSize\tinteger\t1.0\n{kids}"),
        );
    }
    appended(
        &mut tree,
        &[
            (
                "spec-coverage/documents.tsv",
                "model\tmodel\tspecs/machine-readable/model/tsv\t-\t-\tmodel/tsv/\t-\t-\n",
            ),
            (
                "specs/README.md",
                "- `machine-readable/model/tsv/`: the model\n",
            ),
        ],
    );
    tree.insert(
        "spec-coverage/model.tsv",
        format!(
            "id\tloc\tquote\tversions\tstatus\tphase\tnote\trw\n\
             model:Thing:Size@1.0-2.0\t{loc}\tSize\\tinteger\\t1.0\t1.0-2.0\tplanned\tE0a\t\tr\n"
        ),
    );
    tree
}

// spec: none - phase plan E1, section 8, "Order of S1 and S2": the loc of a
// model row is `<set>/<object>.tsv:<line>`, set and object plain names; a
// model has no sentences for `unrowed.tsv`.
#[test]
fn a_model_row_cites_a_plain_file() {
    assert_eq!(found(&model("1.0/Thing.tsv:2")), Vec::<String>::new());
    for loc in ["./Thing.tsv:2", "1.0/./Thing.tsv:2", "1.0/...tsv:2"] {
        assert_eq!(
            said(&model(loc)),
            [format!(
                "SC002 spec-coverage/model.tsv:2 loc `{loc}` is not `<set>/<object>.tsv:<line>`"
            )],
            "{loc}"
        );
    }
    let mut tree = model("1.0/Thing.tsv:2");
    appended(
        &mut tree,
        &[("spec-coverage/unrowed.tsv", "model\tL1\tL1\tlink\tx\n")],
    );
    assert_eq!(found(&tree), ["SC001 spec-coverage/unrowed.tsv:5"]);
}

// spec: none - phase plan E0, 2.6, SC011: rows that differ from the
// generated ones in loc, quote or versions; the header is no row.
#[test]
fn generated_rows_are_compared_without_the_header() {
    let guide = BASE[3].1;
    let generated = |text: String| {
        let mut tree = base();
        tree.insert("gen.tsv", text);
        let options = Options {
            generated: vec![("guide".to_string(), "gen.tsv".to_string())],
        };
        let checked = check::check(&tree, &options).unwrap_or_else(|error| panic!("{error:?}"));
        checked
            .findings
            .iter()
            .map(|f| format!("{} {}:{}", f.code, f.file, f.line))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        generated(guide.replace("id\tloc", "id\tLOC")),
        Vec::<String>::new()
    );
    assert_eq!(
        generated(guide.replace("guide:intro:1\tL1/L3", "guide:intro:1\tL1/L9")),
        ["SC011 spec-coverage/guide.tsv:2"]
    );
}

/// The said findings with `more` appended to the demo crate's source.
fn tagged(more: &str) -> Vec<String> {
    let mut tree = base();
    appended(&mut tree, &[("tools/demo/src/lib.rs", more)]);
    said(&tree)
}

// spec: none - phase plan E0, 2.6, SC004: a tag names known IDs, halves
// after an ID, and well-formed range tags of at most 100000 IDs.
#[test]
fn a_tag_names_known_ids_and_bounded_ranges() {
    // One run, to stay within the cap of a mutant: the tags stand on the
    // lines 28, 31, 33 and 35. A range of 100000 IDs, which is expanded and
    // so costs more, has a test of its own.
    let found = tagged(
        "\n// spec: guide:nope:1\n#[test]\nfn unknown() {}\n\
         // spec: a:b..c\nfn b() {}\n\
         // spec: memo:1:1..100001\nfn c() {}\n\
         // spec: memo:1:1..100002\n",
    );
    let more = "the range tag names more than 100000 IDs";
    assert_eq!(
        found,
        [
            "SC004 tools/demo/src/lib.rs:28 the tag names the unknown ID `guide:nope:1`"
                .to_string(),
            "SC004 tools/demo/src/lib.rs:31 `a:b..c` is not a range tag".to_string(),
            format!("SC004 tools/demo/src/lib.rs:33 {more}"),
            format!("SC004 tools/demo/src/lib.rs:35 {more}"),
        ]
    );
}

// spec: none - phase plan E0, 2.6, SC004: a range tag of exactly 100000 IDs
// is within the bound, and each of its IDs must exist.
#[test]
fn a_range_of_100000_ids_is_checked_id_by_id() {
    assert_eq!(
        tagged("\n// spec: memo:1:1..100000\n"),
        ["SC004 tools/demo/src/lib.rs:28 the range tag names `memo:1:3`, which does not exist"]
    );
}

// spec: none - phase plan E0, 3.3 rule 8: a physical page cited under a tag
// is the page of one of its rows; a tag with an unknown ID is not checked
// for it.
#[test]
fn a_cited_page_is_the_page_of_a_row_of_the_tag() {
    let tree = edited(&[("tools/demo/src/lib.rs", "PDF page 2", "PDF page 3")]);
    assert_eq!(found(&tree), ["SC004 tools/demo/src/lib.rs:12"]);
    assert_eq!(
        tagged("\n// spec: paper:1:1\n// Paper, p. 0 (PDF page 2).\n#[test]\nfn one() {}\n"),
        [
            "SC004 tools/demo/src/lib.rs:28 the citation gives PDF page 2, where no row of the tag stands"
        ]
    );
    assert_eq!(
        tagged(
            "\n// spec: paper:1:1 paper:9:9\n// Paper, p. 0 (PDF page 3).\n#[test]\nfn one() {}\n"
        ),
        ["SC004 tools/demo/src/lib.rs:28 the tag names the unknown ID `paper:9:9`"]
    );
}

// spec: none - phase plan E0, 2.6, SC004: a range tag of more than 100000
// IDs is refused, and names no row: the test under it carries none.
#[test]
fn an_overlong_range_names_no_row() {
    let tree = edited(&[(
        "tools/demo/src/lib.rs",
        "// spec: memo:1:1..2\n",
        "// spec: memo:1:1..100001\n",
    )]);
    let checked = run(&tree);
    assert_eq!(
        said(&tree),
        ["SC004 tools/demo/src/lib.rs:22 the range tag names more than 100000 IDs"]
    );
    assert_eq!(row(&checked, "memo:1:1").tests, 0);
    assert_eq!(row(&checked, "memo:1:2").tests, 0);
}

/// The facts of `guide:kinds:7` with its `rw` and its tag changed.
fn kinds_7(rw: &str, tag: &str) -> (Checked, Vec<String>) {
    let tree = edited(&[
        (
            "spec-coverage/guide.tsv",
            "carried by glyph_limit_holds\tr",
            &format!("carried by glyph_limit_holds\t{rw}"),
        ),
        ("tools/demo/src/lib.rs", "// spec: guide:kinds:7\n", tag),
    ]);
    (run(&tree), found(&tree))
}

// spec: none - phase plan E1, 6.13: a plain tag carries the reader half,
// of a `w` row the writer half; `rw` and `tested` needs both (SC016), and
// a row without a test is SC003 alone.
#[test]
fn a_plain_tag_carries_the_half_of_its_row() {
    let plain = "// spec: guide:kinds:7\n";
    let halves = |rw: &str| {
        let (checked, _) = kinds_7(rw, plain);
        let row = row(&checked, "guide:kinds:7");
        (row.reader, row.writer)
    };
    assert_eq!(halves("r"), (true, false));
    assert_eq!(halves("w"), (false, true));
    let both = "// spec: guide:kinds:7 guide:kinds:7 writer\n";
    assert_eq!(kinds_7("rw", both).1, Vec::<String>::new());
    assert_eq!(
        kinds_7("rw", "// spec: none - x\n").1,
        ["SC003 spec-coverage/guide.tsv:9"]
    );
}

// spec: none - phase plan E0, 2.6: `none` counts per crate directory, the
// path before `src`, `tests`, `benches`, `fuzz` or `examples`.
#[test]
fn a_crate_is_the_path_before_its_source_directory() {
    assert_eq!(check::crate_of("a/b/c.rs"), "a/b");
    assert_eq!(check::crate_of("a/src/c.rs"), "a");
}

// spec: none - rules, "IDs": "IDs never change once tests refer to them";
// and SC008: a row of an own document whose lines differ from the hash of
// the last closed phase is listed.
#[test]
fn closed_phases_keep_their_ids_and_hashes() {
    let closed = |record: &str| {
        let mut tree = base();
        tree.insert("spec-coverage/phases.tsv", "phase\nE9\n");
        tree.insert("spec-coverage/closed/E9.tsv", record);
        tree
    };
    let tree = closed("id\tsha256\nguide:gone:1\tabc\n");
    assert_eq!(found(&tree), ["SC001 spec-coverage/closed/E9.tsv:2"]);
    let checked = run(&closed("id\tsha256\nguide:intro:1\t0000\n"));
    assert_eq!(checked.findings, []);
    assert_eq!(
        checked.changed,
        ["guide:intro:1 spec-coverage/guide.tsv:2 (docs/guide.md:3)"]
    );
}

// spec: none - rules, "Requirement list": "Errata rows replace the text they
// correct": a replaced `tested` row needs no test; the note is column 7.
#[test]
fn a_replaced_row_needs_no_test() {
    let tree = edited(&[
        (
            "spec-coverage/guide.tsv",
            "typed errors.\t-\tplanned\tE0a\t\tr",
            "typed errors.\t-\tplanned\tE0a\treplaces: guide:kinds:7\tr",
        ),
        (
            "tools/demo/src/lib.rs",
            "// spec: guide:kinds:7\n",
            "// spec: none - x\n",
        ),
    ]);
    assert_eq!(found(&tree), Vec::<String>::new());
}

// spec: none - phase plan E0, 2.6, SC001: a `.tsv` file in `spec-coverage/`
// that is neither the tool's own nor a registered document's row file.
#[test]
fn a_stray_row_file_is_a_finding() {
    let mut tree = base();
    tree.insert("spec-coverage/stray.tsv", "id\n");
    tree.insert("spec-coverage/notes.md", "notes\n");
    assert_eq!(found(&tree), ["SC001 spec-coverage/stray.tsv:1"]);
}

// spec: none - phase plan E0, 2.6, SC006: "`planned` for a closed phase".
#[test]
fn planned_for_a_closed_phase_is_a_finding() {
    let mut tree = base();
    tree.insert("spec-coverage/phases.tsv", "phase\nE0a\n");
    let found = found(&tree);
    assert!(found.contains(&"SC006 spec-coverage/guide.tsv:2".to_string()));
    assert!(found.iter().all(|f| f.starts_with("SC006 ")), "{found:?}");
}

// spec: none - step A6 of phase E0a: the other cells of a table line end
// with the line; a quote that begins on the next line is not beside the
// first cell.
#[test]
fn the_other_cells_end_with_their_line() {
    let rows = EXTRA_ROWS.replace("L42/L44\tz z z", "L42/L45\t| p. q");
    assert_eq!(
        found(&extra(&rows)),
        [
            "SC015 docs/guide.md:44",
            "SC015 docs/guide.md:44",
            "SC015 docs/guide.md:44",
            "SC015 docs/guide.md:49",
            "SC015 docs/guide.md:55"
        ]
    );
}

// spec: none - phase plan E0, 2.6, SC004: a range tag whose first number is
// greater than its last names its first ID, which does not exist; one of a
// single number is that ID.
#[test]
fn a_backward_range_names_no_row() {
    assert_eq!(
        tagged("\n// spec: memo:1:2..1\n"),
        ["SC004 tools/demo/src/lib.rs:28 the range tag names `memo:1:2`, which does not exist"]
    );
    assert_eq!(tagged("\n// spec: memo:1:1..1\n"), Vec::<String>::new());
}

// spec: none - phase plan E0, 2.6: per crate the tests tagged `none`, and
// per row the tests that carry it, each test once.
#[test]
fn tests_are_counted_once() {
    let checked = run(&base());
    assert_eq!(
        checked.none,
        std::collections::BTreeMap::from([("tools/demo".to_string(), 1)])
    );
    assert_eq!(row(&checked, "guide:kinds:7").tests, 1);
}
