//! The unit tests of [`crate::sentences`], cheap enough to run within the
//! cap of a mutant (U19-E1, U28-E1). Each splits a small text written by
//! hand and compares the sentences and table cells with those phase plan
//! E0, 2.6 (row SC015) and appendix A give for it.

use crate::sentences::{Cells, first_cells, sentences};
use crate::text::{Headings, Structure, Text};

/// The sentences of `text`: the line of each and its tokens.
fn split(text: &str, headings: Headings) -> Vec<(usize, String)> {
    let text = Text::new(text);
    let structure = Structure::new(&text, headings);
    sentences(&text, &structure, headings)
        .iter()
        .map(|sentence| {
            let words: Vec<&str> = (sentence.first..=sentence.last)
                .filter_map(|index| text.token(index))
                .map(|token| token.text)
                .collect();
            (sentence.line, words.join(" "))
        })
        .collect()
}

fn owned(expected: &[(usize, &str)]) -> Vec<(usize, String)> {
    expected
        .iter()
        .map(|&(line, words)| (line, words.to_string()))
        .collect()
}

fn cells(text: &str) -> Vec<Cells> {
    let text = Text::new(text);
    let structure = Structure::new(&text, Headings::Markdown);
    first_cells(&text, &structure, Headings::Markdown)
}

// spec: none - phase plan E0, 2.6, SC015: table rulers are not counted, and
// a run ends at "the end of a [..] table cell"; a ruler or a table line
// ends the paragraph before it, and a table line ends its last cell.
#[test]
fn rulers_and_table_lines_end_the_run_around_them() {
    assert_eq!(
        split("a b\n|---|\nc d", Headings::Markdown),
        owned(&[(1, "a b"), (3, "c d")])
    );
    assert_eq!(
        split("| a b\nc d", Headings::Markdown),
        owned(&[(1, "a b"), (2, "c d")])
    );
}

// spec: none - phase plan E0, step A6 of E0a: the first cell of a pipe
// table line is the tokens between its first two `|`, the rest the tokens
// after them; on the first line of the text too.
#[test]
fn the_first_cell_of_a_pipe_table_lies_between_its_first_bars() {
    assert_eq!(
        cells("| a | b c |"),
        [Cells {
            first: 1..2,
            rest: 3..6
        }]
    );
}

// spec: none - phase plan E0, step A6 of E0a: in an HTML row the first cell
// runs from its `<td` to its `</td>`, the rest to the `</tr>` that closes
// the row; tokens after that row belong to no row.
#[test]
fn the_first_cell_of_an_html_row_ends_at_its_close() {
    let text = "<tr>\n<td>a</td> x\n<td>b</td>\n</tr>\n<td>c</td> <td>d</td>\n</tr>";
    assert_eq!(
        cells(text),
        [Cells {
            first: 1..2,
            rest: 2..5
        }]
    );
}

// spec: none - phase plan E0, step A6 of E0a: "In Markdown an HTML tag or
// comment holds no text [..] and no sentence ends inside one"; a tag opens
// only when a `>` follows, a comment when a `-->` follows, and the comment
// ends there.
#[test]
fn a_tag_or_comment_opens_only_before_its_close() {
    let md = Headings::Markdown;
    assert_eq!(
        split("Word a>.<b. next words.", md),
        owned(&[(1, "Word a>.<b."), (1, "next words.")])
    );
    assert_eq!(
        split("Word x-->.<!--y. next words.", md),
        owned(&[(1, "Word x-->.<!--y."), (1, "next words.")])
    );
    assert_eq!(
        split("<!-- c --> Word end. next.", md),
        owned(&[(1, "<!-- c --> Word end."), (1, "next.")])
    );
    assert_eq!(split("<!--c-->x.", md), owned(&[(1, "<!--c-->x.")]));
    assert_eq!(split("x <b c. y.", md), owned(&[(1, "x <b c."), (1, "y.")]));
}

// spec: none - phase plan E0, step A6 of E0a: no sentence ends "inside a
// backtick code span"; a span closes at the next run of backticks of its
// length, and the run after it opens the next span.
#[test]
fn code_spans_pair_their_runs_in_order() {
    assert_eq!(
        split("`a. b`. c. `d. e`. f.", Headings::Markdown),
        owned(&[(1, "`a. b`."), (1, "c."), (1, "`d. e`."), (1, "f.")])
    );
}

// spec: none - phase plan E0, 2.6, SC015: a run is a sentence only when it
// holds text; outside markup a tag is what a token holds between `<` and
// `>`, and holds none.
#[test]
fn a_tag_outside_markup_holds_no_text() {
    assert_eq!(
        split("<x> <y>. <z>a. Next one.", Headings::Rfc),
        owned(&[(1, "<z>a."), (1, "Next one.")])
    );
}
