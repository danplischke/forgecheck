//! The sentences of a line document, for `uncovered` and SC015. Phase plan
//! E0, 2.6 (row SC015) and appendix A.
//!
//! "A sentence is a run of text up to `.`, `!`, `?` or `:` followed by white
//! space or the end of a paragraph, list item or table cell, with headings,
//! table rulers and blank lines not counted." Tokens are split at white
//! space, so a terminator followed by white space is the last character of a
//! token.
//!
//! Decided since (step A6 of phase E0a): the header line of a pipe table,
//! the line directly followed by a ruler line, is no sentence, like a
//! heading. The first cell of a table line counts as quoted when a row's
//! quote stands in another cell of the same line ([`first_cells`]). No
//! sentence ends after `e.g.` or `i.e.`, nor after `etc.` before a token
//! that begins with a lower-case letter. In Markdown an HTML tag or comment
//! holds no text, also when it runs over several tokens, and no sentence
//! ends inside one; nor does one end inside a backtick code span.
//!
//! What ends a run without a terminator ("the end of a paragraph, list item
//! or table cell"): a blank line; a heading; the fence of a fenced block
//! (the content of the block is one paragraph); the marker of a list item; a
//! `|` of a pipe table; in Markdown an HTML tag that opens or closes a table
//! cell, a table row, a list or a list item; in an RFC text a page break
//! with its running foot and head.

use std::ops::Range;

use crate::text::{Headings, Line, Structure, Text, Token, marker};

/// One sentence: a run of tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sentence {
    /// The index of its first token.
    pub first: usize,
    /// The index of its last token.
    pub last: usize,
    /// The line its first token stands on.
    pub line: usize,
}

/// The tags that begin a block of their own.
const OPENING: [&str; 7] = ["<td", "<th", "<tr", "<li", "<ul", "<ol", "<table"];
/// The tags that end one.
const CLOSING: [&str; 8] = [
    "</td>", "</th>", "</tr>", "</li>", "</ul>", "</ol>", "</table>", "<br>",
];

/// The sentences of `text`, in the order of the text.
pub fn sentences(text: &Text<'_>, structure: &Structure, headings: Headings) -> Vec<Sentence> {
    let html = headings.markup();
    let mut found = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    // mutant-equivalent: (replace 1 with 0) line 0 is `Blank` by `kind` and holds no token,
    // and a flush of nothing finds nothing.
    for line in 1..=text.line_count() {
        let content = text.line(line).unwrap_or("");
        let range = text.tokens_of_lines(line, line);
        match structure.kind(line) {
            Line::Blank | Line::Heading(_) | Line::Fence | Line::PageBreak => {
                flush(text, html, &mut open, &mut found);
            }
            Line::Code => open.extend(range),
            Line::Plain => {
                let table = is_table_line(content);
                // A ruler, or the header line that a ruler follows directly.
                if is_ruler(content) || (table && text.line(line + 1).is_some_and(is_ruler)) {
                    flush(text, html, &mut open, &mut found);
                    continue;
                }
                let item = marker(content).is_some();
                if table || item {
                    flush(text, html, &mut open, &mut found);
                }
                for index in range.skip(usize::from(item)) {
                    let Some(token) = text.token(index) else {
                        continue;
                    };
                    if table && token.text == "|" {
                        flush(text, html, &mut open, &mut found);
                        continue;
                    }
                    if html && OPENING.iter().any(|tag| token.text.contains(tag)) {
                        flush(text, html, &mut open, &mut found);
                    }
                    open.push(index);
                    if html && CLOSING.iter().any(|tag| token.text.contains(tag)) {
                        flush(text, html, &mut open, &mut found);
                    }
                }
                if table {
                    flush(text, html, &mut open, &mut found);
                }
            }
        }
    }
    flush(text, html, &mut open, &mut found);
    found
}

/// The first cell of a table line and the cells after it, as token ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cells {
    /// The tokens of the first cell.
    pub first: Range<usize>,
    /// The tokens of the other cells of the same table line.
    pub rest: Range<usize>,
}

/// The table lines of `text` that have more than one cell, in the order of
/// the text: the lines of a pipe table, cells parted by `|`, and in
/// Markdown the rows of an HTML table, `<tr>` to `</tr>`, cells opened by
/// `<td` or `<th`.
pub fn first_cells(text: &Text<'_>, structure: &Structure, headings: Headings) -> Vec<Cells> {
    let html = headings.markup();
    let mut found = Vec::new();
    // Of the open `<tr>`: where its first cell begins, and where that ends.
    let mut row: Option<(Option<usize>, Option<usize>)> = None;
    // mutant-equivalent: (replace 1 with 0) line 0 is `Blank` by `kind`, which is passed over.
    for line in 1..=text.line_count() {
        if structure.kind(line) != Line::Plain {
            continue;
        }
        let range = text.tokens_of_lines(line, line);
        if is_table_line(text.line(line).unwrap_or("")) {
            let mut bars = range
                .clone()
                .filter(|&index| text.token(index).is_some_and(|token| token.text == "|"));
            if let (Some(opens), Some(closes)) = (bars.next(), bars.next()) {
                found.push(Cells {
                    first: opens + 1..closes,
                    rest: closes + 1..range.end,
                });
            }
            continue;
        }
        for index in range.filter(|_| html) {
            let Some(token) = text.token(index) else {
                continue;
            };
            let has = |tags: [&str; 2]| tags.iter().any(|tag| token.text.contains(tag));
            if token.text.contains("<tr") {
                row = Some((None, None));
            }
            let Some((begin, end)) = &mut row else {
                continue;
            };
            if has(["<td", "<th"]) {
                match begin {
                    None => *begin = Some(index),
                    Some(_) => _ = end.get_or_insert(index),
                }
            }
            if has(["</td>", "</th>"]) && begin.is_some() {
                end.get_or_insert(index + 1);
            }
            if token.text.contains("</tr>") {
                if let (Some(begin), Some(end)) = (*begin, *end) {
                    found.push(Cells {
                        first: begin..end,
                        rest: end..index + 1,
                    });
                }
                row = None;
            }
        }
    }
    found
}

/// Whether the line is a line of a pipe table.
fn is_table_line(line: &str) -> bool {
    line.trim_start().starts_with('|')
}

/// Whether the line is the ruler of a pipe table, `|---|:--|`.
fn is_ruler(line: &str) -> bool {
    is_table_line(line) && line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

/// Ends the open block: splits it after every token that ends a sentence,
/// and keeps the runs that hold text.
fn flush(text: &Text<'_>, html: bool, open: &mut Vec<usize>, found: &mut Vec<Sentence>) {
    let block: Vec<(usize, Token<'_>)> = open
        .drain(..)
        .filter_map(|index| Some((index, text.token(index)?)))
        .collect();
    let words: Vec<&str> = block.iter().map(|(_, token)| token.text).collect();
    // The first token of the run that is open, its line, and whether a
    // token of the run holds text.
    let mut run: Option<(usize, usize, bool)> = None;
    for (at, (&(index, token), mark)) in block.iter().zip(marks(&words, html)).enumerate() {
        let (first, line, worded) = run.unwrap_or((index, token.line, false));
        let worded = worded || mark.worded;
        run = Some((first, line, worded));
        let ends = !mark.inside
            && ends_sentence(token.text)
            && !abbreviates(token.text, words.get(at + 1).copied());
        if ends || at + 1 == block.len() {
            if worded {
                found.push(Sentence {
                    first,
                    last: index,
                    line,
                });
            }
            run = None;
        }
    }
}

/// What a token of a block is for the split.
struct Mark {
    /// Whether it holds a letter or a digit outside HTML tags.
    worded: bool,
    /// Whether it ends inside an HTML tag or comment or inside a code span,
    /// where no sentence ends.
    inside: bool,
}

/// Where the scan of a Markdown block stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    /// In text.
    Text,
    /// In a tag, up to its `>`.
    Tag,
    /// In a comment, up to its `-->`.
    Comment,
}

/// The marks of the tokens of one block. In Markdown a tag or comment may
/// run over several tokens, as `<table style="border: 0.25px solid;">`
/// does: it opens at a `<` that a letter, `/`, `!` or `?` follows, when the
/// block holds a `>` (for `<!--`: a `-->`) after it. In other texts a tag
/// is what a token holds between `<` and `>`.
fn marks(words: &[&str], html: bool) -> Vec<Mark> {
    if !html {
        return words
            .iter()
            .map(|word| Mark {
                worded: without_tags(word).chars().any(char::is_alphanumeric),
                inside: false,
            })
            .collect();
    }
    // The last token that could close a tag, and a comment.
    let last = |closer: &str| words.iter().rposition(|word| word.contains(closer));
    let (tag_end, comment_end) = (last(">"), last("-->"));
    let mut part = Part::Text;
    let mut marks = Vec::with_capacity(words.len());
    for (at, (word, coded)) in words.iter().zip(code_spans(words)).enumerate() {
        let mut worded = false;
        let mut rest = *word;
        while let Some(c) = rest.chars().next() {
            let mut step = c.len_utf8();
            match part {
                Part::Text => match opens(rest, tag_end > Some(at), comment_end > Some(at)) {
                    Some(opened) => part = opened,
                    None => worded |= c.is_alphanumeric(),
                },
                Part::Tag if c == '>' => part = Part::Text,
                Part::Comment if rest.starts_with("-->") => {
                    // mutant-equivalent: (delete, replace 3 with 0 or 2) what is left of the
                    // `-->` is neither a letter, a digit nor a `<`, so in text it changes nothing.
                    step = 3;
                    part = Part::Text;
                }
                Part::Tag | Part::Comment => {}
            }
            rest = rest.get(step..).unwrap_or("");
        }
        marks.push(Mark {
            worded,
            inside: coded || part != Part::Text,
        });
    }
    marks
}

/// Per token of a block, whether it ends inside a code span. A span opens
/// at a run of backticks and closes at the next run of the same length; a
/// run that no later run of the block closes opens none.
fn code_spans(words: &[&str]) -> Vec<bool> {
    // The runs of backticks: the token each stands in, and its length.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (at, word) in words.iter().enumerate() {
        let mut rest = *word;
        while let Some(from) = rest.find('`') {
            let tail = rest.get(from..).unwrap_or("");
            let after = tail.trim_start_matches('`');
            runs.push((at, tail.len() - after.len()));
            rest = after;
        }
    }
    let mut inside = vec![false; words.len()];
    let mut next = 0;
    while let Some(&(opens, length)) = runs.get(next) {
        next += 1;
        let closer = runs
            .iter()
            .skip(next)
            .position(|&(_, other)| other == length);
        let Some((offset, &(closes, _))) = closer.and_then(|o| Some((o, runs.get(next + o)?)))
        else {
            continue;
        };
        for token in inside.iter_mut().take(closes).skip(opens) {
            *token = true;
        }
        next += offset + 1;
    }
    inside
}

/// What opens where `rest` begins: a tag or a comment, if its end stands in
/// the rest of the token or, as `later` and `comment_later` say, in a later
/// token of the block.
fn opens(rest: &str, later: bool, comment_later: bool) -> Option<Part> {
    let after = rest.strip_prefix('<')?;
    if let Some(body) = after.strip_prefix("!--") {
        return (comment_later || body.contains("-->")).then_some(Part::Comment);
    }
    let named =
        after.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
    (named && (later || after.contains('>'))).then_some(Part::Tag)
}

/// Whether the token ends a sentence: its last character, HTML closing tags
/// after it apart, is `.`, `!`, `?` or `:`.
fn ends_sentence(token: &str) -> bool {
    let mut rest = token;
    while rest.ends_with('>') {
        match rest.rfind("</") {
            Some(at) => rest = rest.get(..at).unwrap_or(""),
            None => break,
        }
    }
    rest.ends_with(['.', '!', '?', ':'])
}

/// Whether the full stop of the token belongs to an abbreviation after
/// which the sentence goes on: `e.g.` and `i.e.` always, `etc.` when the
/// next token of the block begins with a lower-case letter. Punctuation
/// before the abbreviation, as in `(e.g.`, is not looked at.
fn abbreviates(token: &str, next: Option<&str>) -> bool {
    match token.trim_start_matches(|c: char| !c.is_alphanumeric()) {
        "e.g." | "i.e." => true,
        "etc." => next
            .and_then(|next| next.chars().next())
            .is_some_and(char::is_lowercase),
        _ => false,
    }
}

/// The token without the HTML tags in it.
fn without_tags(token: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in token.chars() {
        match c {
            '<' => inside = true,
            // mutant-equivalent: (replace match guard with true) a `>` outside a tag is no
            // letter or digit, so dropping it changes no answer.
            '>' if inside => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out
}
