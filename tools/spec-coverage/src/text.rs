//! A registered text as tokens with line numbers, and the structure the
//! quote check needs: pages, units and blocks. Phase plan E0, 3.3 rules 1 to
//! 4 and 6.
//!
//! A text is indexed once (token → positions), so that looking up a quote
//! costs the number of places its first token occurs at and not the length
//! of the text.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{BuildHasherDefault, DefaultHasher};
use std::ops::Range;

/// The hasher of every map and set of the check: SipHash with the fixed
/// keys of `DefaultHasher::new()`, not the keys `RandomState` draws at
/// random for each map. A key then lands in the same bucket in every run,
/// so the count of instructions of `spec_quote_check_all` under Callgrind
/// repeats (phase plan E0, 5.2; decision of the user, 2026-12-09). The
/// keys are the lines of the project's own files, so the defence of random
/// keys against chosen collisions buys nothing here.
pub type Fixed = BuildHasherDefault<DefaultHasher>;

/// A `HashMap` with the [`Fixed`] hasher.
pub type FixedMap<K, V> = HashMap<K, V, Fixed>;

/// A `HashSet` with the [`Fixed`] hasher.
pub type FixedSet<T> = HashSet<T, Fixed>;

/// One token of a text: a maximal run of characters that are not Unicode
/// white space (3.3 rule 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token<'a> {
    /// The token.
    pub text: &'a str,
    /// The 1-based line it stands on.
    pub line: usize,
}

/// A text split into lines and tokens.
#[derive(Debug, Clone)]
pub struct Text<'a> {
    lines: Vec<&'a str>,
    tokens: Vec<Token<'a>>,
    /// For line `l` (1-based) at index `l - 1`: the index of the first token
    /// on that line or after it. Lines beyond the last have none, and their
    /// first token is the end.
    first: Vec<usize>,
    index: FixedMap<&'a str, Vec<usize>>,
}

impl<'a> Text<'a> {
    /// Splits `text` into lines (at line feeds) and tokens (at Unicode white
    /// space), and indexes the tokens.
    pub fn new(text: &'a str) -> Text<'a> {
        let mut lines: Vec<&str> = text.split('\n').collect();
        if lines.last() == Some(&"") {
            lines.pop();
        }
        let mut tokens = Vec::new();
        let mut first = Vec::with_capacity(lines.len());
        let mut index: FixedMap<&str, Vec<usize>> = FixedMap::default();
        for (number, line) in lines.iter().enumerate() {
            first.push(tokens.len());
            for word in line.split_whitespace() {
                index.entry(word).or_default().push(tokens.len());
                tokens.push(Token {
                    text: word,
                    line: number + 1,
                });
            }
        }
        Text {
            lines,
            tokens,
            first,
            index,
        }
    }

    /// The number of lines.
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// The line with the 1-based number `line`, without its line feed.
    pub fn line(&self, line: usize) -> Option<&'a str> {
        self.lines.get(line.checked_sub(1)?).copied()
    }

    /// All tokens.
    pub fn tokens(&self) -> &[Token<'a>] {
        &self.tokens
    }

    /// The token at `index`.
    pub fn token(&self, index: usize) -> Option<Token<'a>> {
        self.tokens.get(index).copied()
    }

    /// The indices of the tokens that stand on the lines `first..=last`
    /// (1-based). Lines beyond the end of the text hold no tokens.
    pub fn tokens_of_lines(&self, first: usize, last: usize) -> Range<usize> {
        let at = |line: usize| self.first.get(line).copied().unwrap_or(self.tokens.len());
        let start = at(first.saturating_sub(1));
        start..at(last).max(start)
    }

    /// Where `quote` occurs among the tokens `within`: the index of the
    /// first token of every run of consecutive tokens that equals it and
    /// lies inside the range, in ascending order.
    pub fn find(&self, quote: &[&str], within: Range<usize>) -> Vec<usize> {
        let Some(head) = quote.first() else {
            return Vec::new();
        };
        let Some(places) = self.index.get(head) else {
            return Vec::new();
        };
        let from = places.partition_point(|&place| place < within.start);
        places
            .iter()
            .skip(from)
            .take_while(|&&place| place + quote.len() <= within.end)
            .filter(|&&place| {
                quote
                    .iter()
                    .zip(self.tokens.iter().skip(place))
                    .all(|(word, token)| *word == token.text)
            })
            .copied()
            .collect()
    }
}

/// The pages of a paged text (3.3 rule 2): for each number N of a marker
/// line `<!-- page N -->`, the lines after the marker up to the line before
/// the next marker, as (first, last); `last < first` for an empty page. A
/// number that occurs twice keeps its first page.
pub fn pages(text: &Text<'_>) -> BTreeMap<u64, (usize, usize)> {
    let mut pages = BTreeMap::new();
    let mut open: Option<(u64, usize)> = None;
    for (line, content) in (1..).zip(&text.lines) {
        let Some(number) = page_marker(content) else {
            continue;
        };
        if let Some((previous, first)) = open {
            pages.entry(previous).or_insert((first, line - 1));
        }
        open = Some((number, line + 1));
    }
    if let Some((previous, first)) = open {
        pages.entry(previous).or_insert((first, text.line_count()));
    }
    pages
}

/// The page number of a marker line, `<!-- page N -->`.
fn page_marker(line: &str) -> Option<u64> {
    let digits = line
        .trim()
        .strip_prefix("<!-- page ")?
        .strip_suffix(" -->")?;
    // `parse` alone would take a sign; it refuses an empty number.
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// How headings are written in a line document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Headings {
    /// Markdown: one to six `#` and a space at the start of a line, outside
    /// fenced code.
    Markdown,
    /// RFC text: `N.  Title` at the start of a line, where N is a section
    /// number such as `8.1`.
    Rfc,
    /// Old RFC text (RFC 1950, 1951, 2083): `N. Title`, where N is a section
    /// number of L components indented by 3 × (L − 1) spaces and the title
    /// begins with a capital; a line with leader dots (`....` or `. . .`)
    /// is a line of the table of contents. Phase plan E1, 3.3.
    RfcOld,
    /// HTML: `<h1` to `<h6`, then `>` or a space, at the start of a line;
    /// otherwise as Markdown. Phase plan E1, 3.3.
    Html,
}

impl Headings {
    /// Whether the text is Markdown or HTML, with fenced code and HTML tags.
    pub fn markup(self) -> bool {
        matches!(self, Headings::Markdown | Headings::Html)
    }

    /// Whether the text is an RFC's, with page breaks.
    pub fn rfc(self) -> bool {
        matches!(self, Headings::Rfc | Headings::RfcOld)
    }
}

/// What a line of a line document is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    /// Nothing but white space.
    Blank,
    /// A heading of the given level; 1 is the highest.
    Heading(usize),
    /// A line that opens or closes fenced code.
    Fence,
    /// A line inside fenced code.
    Code,
    /// The running foot or head around a page break of an RFC text, or the
    /// line with the form feed itself.
    PageBreak,
    /// Any other line.
    Plain,
}

/// The structure of a line document.
#[derive(Debug, Clone)]
pub struct Structure {
    kinds: Vec<Line>,
}

impl Structure {
    /// Classifies every line of `text`.
    pub fn new(text: &Text<'_>, headings: Headings) -> Structure {
        let mut kinds = Vec::with_capacity(text.line_count());
        let mut fenced = false;
        for line in &text.lines {
            let kind = if line.trim().is_empty() {
                Line::Blank
            } else if page_marker(line).is_some() {
                Line::PageBreak
            } else if headings.markup() && line.trim_start().starts_with("```") {
                fenced = !fenced;
                Line::Fence
            } else if fenced {
                Line::Code
            } else {
                match heading_level(line, headings) {
                    Some(level) => Line::Heading(level),
                    None => Line::Plain,
                }
            };
            kinds.push(kind);
        }
        let mut structure = Structure { kinds };
        if headings.rfc() {
            structure.mark_page_breaks(text);
        }
        structure
    }

    /// Marks, around every line that holds a form feed, the nearest
    /// non-blank line before it (the running foot) and the nearest after it
    /// (the running head), and the line itself.
    fn mark_page_breaks(&mut self, text: &Text<'_>) {
        for (number, line) in (1..).zip(&text.lines) {
            if !line.contains('\u{c}') {
                continue;
            }
            // mutant-equivalent: (replace 1 with 0) line 0 is `Blank` by `kind`.
            let before = (1..number).rev().find(|&l| self.kind(l) != Line::Blank);
            // A form feed may share its line with the running head; then
            // no later line is one. Standing alone, its line is blank, so
            // the search for the head may begin at it.
            let alone = line.trim().is_empty();
            let after = (number..=text.line_count())
                .find(|&l| self.kind(l) != Line::Blank)
                .filter(|_| alone);
            for line in before.into_iter().chain([number]).chain(after) {
                if let Some(kind) = self.kinds.get_mut(line - 1) {
                    *kind = Line::PageBreak;
                }
            }
        }
    }

    /// What the line with the 1-based number `line` is; `Blank` beyond the
    /// end.
    pub fn kind(&self, line: usize) -> Line {
        line.checked_sub(1)
            .and_then(|index| self.kinds.get(index))
            .copied()
            .unwrap_or(Line::Blank)
    }

    /// The number of lines.
    pub fn line_count(&self) -> usize {
        self.kinds.len()
    }

    /// The unit that line `opens` opens (3.3 rule 3), as its last line: a
    /// heading with everything up to the line before the next heading of the
    /// same or a higher level, or a `<tr>` line up to the line with its
    /// `</tr>`. `None` when the line opens no unit.
    pub fn unit_end(&self, text: &Text<'_>, opens: usize) -> Option<usize> {
        match self.kind(opens) {
            Line::Heading(level) => Some(
                (opens + 1..=self.line_count())
                    .find(|&line| matches!(self.kind(line), Line::Heading(other) if other <= level))
                    .map_or(self.line_count(), |next| next - 1),
            ),
            Line::Plain if is_row_open(text.line(opens)?) => (opens..=self.line_count())
                .find(|&line| text.line(line).is_some_and(|l| l.contains("</tr>"))),
            _ => None,
        }
    }

    /// The block of the line `quoted` for the item rule (3.3 rule 6), as
    /// (first line, last line), inside the unit `unit` that the row cites.
    /// `quoted` is 1-based and at least 1.
    pub fn block(&self, text: &Text<'_>, unit: (usize, usize), quoted: usize) -> (usize, usize) {
        let content = |line: usize| text.line(line).unwrap_or("");
        if is_row_open(content(unit.0)) {
            return unit;
        }
        if content(quoted).trim_start().starts_with('|') {
            return (quoted, quoted);
        }
        if self.kind(quoted) == Line::Code {
            return self.fenced(quoted);
        }
        if let Some(item) = self.list_item(text, quoted) {
            return item;
        }
        // A paragraph: the lines around the quoted one up to a blank line, a
        // heading, a fence or, downwards, the first item of a list.
        let plain = |line: usize| self.kind(line) == Line::Plain;
        // Line 0 is `Blank` by `kind`, so the search stops at line 1.
        let mut first = quoted;
        while plain(first - 1) {
            first -= 1;
        }
        let mut last = quoted;
        while plain(last + 1) && marker(content(last + 1)).is_none() {
            last += 1;
        }
        if !content(last).trim_end().ends_with(':') {
            return (first, last);
        }
        // A lead-in: the list or the fenced block that follows it directly.
        let Some(next) = (last + 1..=self.line_count()).find(|&l| self.kind(l) != Line::Blank)
        else {
            return (first, last);
        };
        if self.kind(next) == Line::Fence {
            let close = (next + 1..=self.line_count())
                .find(|&l| self.kind(l) == Line::Fence)
                .unwrap_or(self.line_count());
            return (first, close);
        }
        if plain(next) && marker(content(next)).is_some() {
            return (first, self.list_end(text, next));
        }
        (first, last)
    }

    /// The fenced block around the code line `line`, without its fences.
    fn fenced(&self, line: usize) -> (usize, usize) {
        // Code has its opening fence above it, where the search stops.
        let mut first = line;
        while matches!(self.kind(first - 1), Line::Code | Line::Blank) {
            first -= 1;
        }
        let mut last = line;
        while self.kind(last + 1) == Line::Code
            || (self.kind(last + 1) == Line::Blank && last < self.line_count())
        {
            last += 1;
        }
        (first, last)
    }

    /// The list item the line stands in, with its nested lines: the nearest
    /// marker line above (or the line itself) that is indented less than
    /// every line between it and the quoted one.
    fn list_item(&self, text: &Text<'_>, quoted: usize) -> Option<(usize, usize)> {
        let content = |line: usize| text.line(line).unwrap_or("");
        let mut least = indent(content(quoted));
        let mut line = quoted;
        let start = loop {
            match self.kind(line) {
                Line::Blank => {}
                Line::Plain | Line::Code | Line::Fence => {
                    let own = indent(content(line));
                    if self.kind(line) == Line::Plain
                        && marker(content(line)).is_some()
                        && (line == quoted || own < least)
                    {
                        break line;
                    }
                    // Only a shortcut: with `least` at 0 no line above is
                    // indented less, and the search ends in `None` anyway.
                    // mutant-equivalent: (any change) the shortcut above.
                    if own == 0 && line != quoted {
                        return None;
                    }
                    least = least.min(own);
                }
                Line::Heading(_) | Line::PageBreak => return None,
            }
            // Line 0 is `Blank` by `kind`; below it the search ends.
            line = line.checked_sub(1)?;
        };
        Some((start, self.item_end(text, start)))
    }

    /// The last line of the list item that begins at the marker line
    /// `start`: the lines after it that are indented more than the marker,
    /// with blank lines between them.
    fn item_end(&self, text: &Text<'_>, start: usize) -> usize {
        let depth = indent(text.line(start).unwrap_or(""));
        let mut last = start;
        for line in start + 1..=self.line_count() {
            match self.kind(line) {
                Line::Blank => {}
                Line::Heading(_) | Line::PageBreak => break,
                _ if indent(text.line(line).unwrap_or("")) > depth => last = line,
                _ => break,
            }
        }
        last
    }

    /// The last line of the list whose first item begins at `start`.
    fn list_end(&self, text: &Text<'_>, start: usize) -> usize {
        let mut last = start;
        for line in start..=self.line_count() {
            let content = text.line(line).unwrap_or("");
            match self.kind(line) {
                Line::Blank => {}
                Line::Heading(_) | Line::PageBreak => break,
                Line::Plain if indent(content) == 0 && marker(content).is_none() => break,
                Line::Fence | Line::Code if indent(content) == 0 => break,
                _ => last = line,
            }
        }
        last
    }
}

/// Whether the line opens a table row of HTML: `<tr>` or `<tr …>`.
fn is_row_open(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("<tr>") || line.starts_with("<tr ")
}

/// The number of spaces a line begins with.
pub fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// If the line begins a list item, the length in bytes of its marker with
/// the white space before it: `- `, `* `, `+ `, `1. `, `1) `, and `o ` as
/// RFC texts write bullets.
pub fn marker(line: &str) -> Option<usize> {
    let rest = line.trim_start_matches(' ');
    let lead = line.len() - rest.len();
    let mut chars = rest.chars();
    let first = chars.next()?;
    let after_bullet = chars.next();
    if matches!(first, '-' | '*' | '+' | 'o') {
        return (after_bullet == Some(' ')).then_some(lead + 1);
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let mut tail = rest.get(digits..)?.chars();
    let stop = tail.next()?;
    (matches!(stop, '.' | ')') && tail.next() == Some(' ')).then_some(lead + digits + 1)
}

/// The level of a heading line, or `None` when the line is no heading.
fn heading_level(line: &str, headings: Headings) -> Option<usize> {
    match headings {
        Headings::Markdown => {
            let level = line.bytes().take_while(|&byte| byte == b'#').count();
            ((1..=6).contains(&level) && line.get(level..)?.starts_with(' ')).then_some(level)
        }
        Headings::Rfc => {
            // `N.  Title`: a section number, a full stop, two spaces.
            let (number, title) = line.split_once(".  ")?;
            let valid = !number.is_empty()
                && number
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()));
            let titled = title.chars().next().is_some_and(|c| !c.is_whitespace());
            (valid && titled).then(|| number.split('.').count())
        }
        Headings::RfcOld => {
            let body = line.trim_start_matches(' ');
            let (number, title) = body.split_once(". ")?;
            let valid = number
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()));
            let level = number.split('.').count();
            let indent = line.len() - body.len();
            let titled = title
                .trim_start_matches(' ')
                .starts_with(|c: char| c.is_ascii_uppercase());
            let leaders = line.contains("....") || line.contains(". . .");
            (valid && titled && !leaders && indent == 3 * (level - 1)).then_some(level)
        }
        Headings::Html => {
            let rest = line.strip_prefix("<h")?;
            let level = rest.bytes().next()?.wrapping_sub(b'0');
            let after = rest.get(1..)?;
            ((1..=6).contains(&level) && (after.starts_with('>') || after.starts_with(' ')))
                .then_some(usize::from(level))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::hash::BuildHasher;

    use super::Text;

    // spec: none - phase plan E0, 5.2 and the user's decision of
    // 2026-12-09: `spec_quote_check_all` repeats its count of instructions
    // under Callgrind, which needs the index to hash a word the same way in
    // every run. Two indexes built one after the other differ in their keys
    // when the hasher is seeded at random.
    #[test]
    fn the_index_hashes_a_word_alike_in_every_text() {
        let first = Text::new("one two\nthree");
        let second = Text::new("four");
        for word in ["one", "two", "three", "four", ""] {
            assert_eq!(
                first.index.hasher().hash_one(word),
                second.index.hasher().hash_one(word),
                "{word:?}"
            );
        }
    }
}
