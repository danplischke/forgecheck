//! The unit tests of [`crate::text`], cheap enough to run within the cap
//! of a mutant (U19-E1, U28-E1). Each builds a small text by hand and
//! compares the lines, pages, kinds, units and blocks that phase plan E0,
//! 3.3 rules 1 to 4 and 6, and phase plan E1, 3.3, give for it.

use crate::text::{Headings, Line, Structure, Text, indent, marker, pages};
use std::collections::BTreeMap;

fn kinds(text: &str, headings: Headings) -> Vec<Line> {
    let text = Text::new(text);
    let structure = Structure::new(&text, headings);
    (1..=structure.line_count())
        .map(|line| structure.kind(line))
        .collect()
}

/// The blocks of rule 6 of the quoted lines, in the unit of the whole
/// text.
fn blocks(text: &str, headings: Headings, quoted: &[usize]) -> Vec<(usize, usize)> {
    let text = Text::new(text);
    let structure = Structure::new(&text, headings);
    let unit = (1, text.line_count());
    quoted
        .iter()
        .map(|&line| structure.block(&text, unit, line))
        .collect()
}

// spec: none - phase plan E0, 3.3 rule 1: lines end at line feeds, and a
// final line feed opens no line; tokens are runs of non-white-space.
#[test]
fn a_text_is_lines_of_tokens() {
    let text = Text::new("a b\n\nc\n");
    assert_eq!(text.line_count(), 3);
    assert_eq!(text.line(2), Some(""));
    assert_eq!(text.line(4), None);
    let tokens: Vec<(&str, usize)> = text
        .tokens()
        .iter()
        .map(|token| (token.text, token.line))
        .collect();
    assert_eq!(tokens, [("a", 1), ("b", 1), ("c", 3)]);
    assert_eq!(text.tokens_of_lines(1, 1), 0..2);
    assert_eq!(text.tokens_of_lines(2, 3), 2..3);
    assert_eq!(text.tokens_of_lines(3, 9), 2..3);
}

// spec: none - phase plan E0, 3.3 rule 2: a page runs from the line after
// its marker `<!-- page N -->` to the line before the next; a number that
// occurs twice keeps its first page.
#[test]
fn pages_run_between_their_markers() {
    let text =
        Text::new("<!-- page 1 -->\na\nb\n<!-- page 2 -->\n<!-- page 1 -->\n<!-- page 3 -->\nc");
    assert_eq!(
        pages(&text),
        BTreeMap::from([(1, (2, 3)), (2, (5, 4)), (3, (7, 7))])
    );
    for marker in ["<!-- page +5 -->", "<!-- page  -->", "<!-- page x -->"] {
        assert_eq!(pages(&Text::new(marker)), BTreeMap::new(), "{marker}");
    }
}

// spec: none - phase plan E0, 3.3 rule 3: a Markdown heading is one to six
// `#` and a space; fences open and close code in markup only.
#[test]
fn markdown_lines_are_headings_fences_code_or_plain() {
    use Line::{Blank, Code, Fence, Heading, PageBreak, Plain};
    assert_eq!(
        kinds(
            "# a\n###### b\n####### c\n#d\n a\n\n```\n# e\n```\n<!-- page 2 -->",
            Headings::Markdown
        ),
        [
            Heading(1),
            Heading(6),
            Plain,
            Plain,
            Plain,
            Blank,
            Fence,
            Code,
            Fence,
            PageBreak
        ]
    );
    assert_eq!(kinds("```\n1.  A", Headings::Rfc), [Plain, Heading(1)]);
    assert_eq!(
        kinds("a\n\u{c}\nb", Headings::Markdown),
        [Plain, Blank, Plain]
    );
}

// spec: none - phase plan E0, 3.3 rule 3, and phase plan E1, 3.3: RFC
// headings `N.  Title`, old RFC headings `N. Title` indented by
// 3 x (L - 1) with a capital and no leader dots, HTML `<h1>` to `<h6>`.
#[test]
fn rfc_and_html_headings_have_their_levels() {
    use Line::{Heading, Plain};
    assert_eq!(
        kinds("8.1.  Title\n8.  \nx.  Title", Headings::Rfc),
        [Heading(2), Plain, Plain]
    );
    assert_eq!(
        kinds(
            "1. Intro\n   1.1. Scope\n1.1. Scope\nX. Intro\n1. lower\n1. Intro ....... 3",
            Headings::RfcOld
        ),
        [Heading(1), Heading(2), Plain, Plain, Plain, Plain]
    );
    assert_eq!(
        kinds("<h1>a\n<h6 id=x>b\n<h0>c\n<h7>d\n<h2x", Headings::Html),
        [Heading(1), Heading(6), Plain, Plain, Plain]
    );
}

// spec: none - phase plan E1, 3.3: around a form feed of an RFC text, the
// running foot before it, the running head after it (when the form feed
// stands alone) and the line itself are page breaks.
#[test]
fn a_form_feed_marks_its_foot_and_head() {
    use Line::{Blank, PageBreak, Plain};
    assert_eq!(
        kinds("Foot\n\u{c}\nHead\nbody", Headings::Rfc),
        [PageBreak, PageBreak, PageBreak, Plain]
    );
    assert_eq!(
        kinds("a\nFoot\n\n\u{c}Head\nbody", Headings::Rfc),
        [Plain, PageBreak, Blank, PageBreak, Plain]
    );
}

// spec: none - phase plan E0, 3.3 rule 3: a heading's unit runs to the line
// before the next heading of the same or a higher level; a `<tr>` line's to
// the line with its `</tr>`; any other line opens none.
#[test]
fn units_end_at_the_next_heading_or_the_row_close() {
    let text = Text::new("# a\n# b\nx\n## c\ny\n# d\nz");
    let structure = Structure::new(&text, Headings::Markdown);
    let ends: Vec<Option<usize>> = (1..=7)
        .map(|line| structure.unit_end(&text, line))
        .collect();
    assert_eq!(ends, [Some(1), Some(5), None, Some(5), None, Some(7), None]);
    let text = Text::new("a\n<tr>\n<td>x</td>\n</tr>\n<tr class=b>\n</tr>");
    let structure = Structure::new(&text, Headings::Html);
    let ends: Vec<Option<usize>> = (1..=6)
        .map(|line| structure.unit_end(&text, line))
        .collect();
    assert_eq!(ends, [None, Some(4), None, None, Some(6), None]);
}

// spec: none - phase plan E0, 3.3 rule 6: a paragraph's block runs to a
// blank line, a heading or a fence, and downwards to the first item of a
// list; in a row the block is the unit, a table line is its own block.
#[test]
fn a_paragraph_is_its_block() {
    let text = "x\n\na\nb\nc\n- d\n# h\n| t |";
    assert_eq!(
        blocks(text, Headings::Markdown, &[1, 3, 4, 5, 8]),
        [(1, 1), (3, 5), (3, 5), (3, 5), (8, 8)]
    );
    let text = Text::new("<tr>\n<td>a</td>\n</tr>");
    let structure = Structure::new(&text, Headings::Html);
    assert_eq!(structure.block(&text, (1, 3), 2), (1, 3));
}

// spec: none - phase plan E0, 3.3 rule 6: a lead-in ending in `:` takes the
// list or the fenced block that follows it directly.
#[test]
fn a_lead_in_takes_the_list_or_fence_after_it() {
    let md = Headings::Markdown;
    assert_eq!(blocks("Lead:\n- a\n\nx", md, &[1]), [(1, 2)]);
    assert_eq!(
        blocks("Lead:\n- a\n  b\n\n- c\n```\nk\n```\nz", md, &[1]),
        [(1, 5)]
    );
    assert_eq!(blocks("Lead:\n- a\n# H", md, &[1]), [(1, 2)]);
    assert_eq!(
        blocks("Lead:\n- a\n  ```\n  k\n  ```\nz", md, &[1]),
        [(1, 5)]
    );
    assert_eq!(blocks("Lead:\n```\nk\n```\nz", md, &[1]), [(1, 4)]);
    assert_eq!(blocks("Lead:\n```\n```\nz\n```", md, &[1]), [(1, 3)]);
    assert_eq!(blocks("Lead:\n\nnext", md, &[1]), [(1, 1)]);
    assert_eq!(blocks("Lead:", md, &[1]), [(1, 1)]);
}

// spec: none - phase plan E0, 3.3 rule 6: a line of fenced code stands in
// the code between the fences, blank lines included.
#[test]
fn code_is_the_block_between_its_fences() {
    let md = Headings::Markdown;
    assert_eq!(
        blocks("x\n```\n\na\n\nb\n```\ny", md, &[4, 6]),
        [(3, 6), (3, 6)]
    );
    assert_eq!(blocks("```\na", md, &[2]), [(2, 2)]);
    assert_eq!(blocks("```\na\nb\n```\nz", md, &[2, 3]), [(2, 3), (2, 3)]);
}

// spec: none - phase plan E0, 3.3 rule 6: a line in a list stands in the
// item of the nearest marker above that is indented less than every line
// between, with its nested lines.
#[test]
fn a_list_line_stands_in_its_item() {
    let md = Headings::Markdown;
    let text = "Intro\n\n- one\n  more\n  - two\n    deep\n\n  tail\n- three\n\nAfter";
    assert_eq!(
        blocks(text, md, &[1, 3, 4, 6, 8, 9, 11]),
        [(1, 1), (3, 8), (3, 8), (5, 6), (3, 8), (9, 9), (11, 11)]
    );
    assert_eq!(blocks("- a\n  - b\n  c\n    d", md, &[4]), [(1, 4)]);
    assert_eq!(blocks("# H\n  x", md, &[2]), [(2, 2)]);
    let rfc = "o item\n   more\n   Foot\n\u{c}\n   Head\n   rest";
    assert_eq!(blocks(rfc, Headings::Rfc, &[2]), [(1, 2)]);
}

// spec: none - phase plan E0, 3.3 rule 6: list markers `-`, `*`, `+`,
// `o` and one to nine digits with `.` or `)`, each before a space; their
// length with the indent before them.
#[test]
fn markers_and_indents_are_measured_in_bytes() {
    assert_eq!(indent("  x "), 2);
    assert_eq!(indent("x"), 0);
    for (line, expected) in [
        ("- a", Some(1)),
        ("  * a", Some(3)),
        ("+ a", Some(1)),
        ("o a", Some(1)),
        ("-a", None),
        ("-", None),
        ("12. a", Some(3)),
        ("  3) a", Some(4)),
        ("123456789. a", Some(10)),
        ("1234567890. a", None),
        ("1.a", None),
        ("1 a", None),
        (". a", None),
        ("1.", None),
        ("", None),
    ] {
        assert_eq!(marker(line), expected, "{line:?}");
    }
}
