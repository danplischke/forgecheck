//! The genre `constant`: the `const` and `static` items whose literals are
//! mutated, their variants, and the uses that name them for certain.
//! Phase plan E0, 6.10, "Constants". The grammar of items is the Rust
//! Reference's, `[items.const]` and `[items.static]`; nothing here is
//! derived from another mutation tool.

use super::expr;
use super::schema::{close, word};
use testkit::rustlex::{Literal, Span, Token, TokenKind};

/// Where an item stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// In a module: the innermost inline module of the file, as an index
    /// into `rustlex::Items::modules`, or the top of the file.
    Module(Option<usize>),
    /// In an inherent `impl` block, by the span of its braces.
    Impl(Span),
}

/// An integer literal of an item's value.
#[derive(Debug)]
struct Entry {
    /// The literal, with its minus when it is negated directly.
    span: Span,
    value: u128,
    negative: bool,
    suffix: String,
}

/// One variant of an item: one mutant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    /// The byte by which the mutant is named.
    pub at: usize,
    /// What changes.
    pub what: String,
    /// The literals replaced, with their new text.
    pub edits: Vec<(Span, String)>,
}

/// A `const` or `static` item that the genre mutates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The name.
    pub name: String,
    /// The span of the name.
    pub name_span: Span,
    /// From the first outer attribute to the `;`.
    pub span: Span,
    /// The token index of `const` or `static`.
    pub keyword: usize,
    /// The token index of the `;`.
    pub semi: usize,
    /// The token indices of the `#[cfg(..)]` attributes, `#` and `]`.
    pub cfgs: Vec<(usize, usize)>,
    /// Where it stands.
    pub scope: Scope,
    /// Whether the written type is an array.
    pub array: bool,
    /// The variants, in the order of their numbers.
    pub variants: Vec<Variant>,
}

/// The integer types of Rust (Reference, `[type.numeric.int]`).
fn integer_type(word: &str) -> bool {
    matches!(
        word,
        "u8" | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
    )
}

/// The element type of a written type that the genre mutates (an integer
/// type, an array of one, or a reference to a slice of one), and whether
/// it is an array.
fn element<'t>(words: &[&'t str]) -> Option<(&'t str, bool)> {
    match words {
        [int] if integer_type(int) => Some((int, false)),
        ["[", int, ";", .., "]"] if integer_type(int) => Some((int, true)),
        ["&", "[", int, "]"] if integer_type(int) => Some((int, false)),
        ["&", lifetime, "[", int, "]"] if lifetime.starts_with('\'') && integer_type(int) => {
            Some((int, false))
        }
        _ => None,
    }
}

/// The `const` and `static` items of the file that hold integer literals
/// and stand in a module or an inherent `impl` (plan 6.10: not trait
/// associated constants, not `static mut`, not local items). `modules` are
/// the bodies of the inline modules, in the order of
/// `rustlex::Items::modules`; `inherent` those of the inherent `impl`
/// blocks.
pub fn items(text: &str, tokens: &[Token], modules: &[Span], inherent: &[Span]) -> Vec<Item> {
    let word = |at: usize| word(text, tokens, at);
    let mut found = Vec::new();
    // The open delimiters, by token index.
    let mut open: Vec<usize> = Vec::new();
    for at in 0..tokens.len() {
        match word(at) {
            "(" | "[" | "{" => {
                open.push(at);
                continue;
            }
            ")" | "]" | "}" => {
                open.pop();
                continue;
            }
            "const" | "static" => {}
            _ => continue,
        }
        // The innermost group is the body of a module or an inherent
        // `impl` by the byte of its brace; a `(` or `[` begins no body.
        let scope = match open.last() {
            None => Scope::Module(None),
            Some(&group) => {
                let body = tokens
                    .get(group)
                    .map_or(text.len(), |token| token.span.start);
                if let Some(index) = modules.iter().position(|span| span.start == body) {
                    Scope::Module(Some(index))
                } else if let Some(span) = inherent.iter().find(|span| span.start == body) {
                    Scope::Impl(*span)
                } else {
                    continue;
                }
            }
        };
        // An item is `const NAME:` or `static NAME:`; the colon also rules
        // out `static mut`, `const fn`, `const {` and `*const T`.
        if word(at + 1) == "_" || word(at + 2) != ":" {
            continue;
        }
        let Some((first, cfgs)) = outer(text, tokens, at) else {
            continue;
        };
        found.extend(item(text, tokens, at, first, cfgs, scope));
    }
    found
}

/// The token index where the item whose keyword is at `keyword` begins
/// (its first outer attribute, else its visibility, else the keyword),
/// and its `#[cfg(..)]` attributes; `None` when the keyword is not at the
/// place of an item.
fn outer(text: &str, tokens: &[Token], keyword: usize) -> Option<(usize, Vec<(usize, usize)>)> {
    let word = |at: usize| word(text, tokens, at);
    // The token before `at`; none before the first.
    let before = |at: usize| at.checked_sub(1).map_or("", word);
    let mut first = keyword;
    // The visibility: `pub` or `pub(..)`.
    if before(first) == "pub" {
        first -= 1;
    } else if before(first) == ")" {
        let open = opening(text, tokens, first)?;
        if before(open) == "pub" {
            first = open - 1;
        }
    }
    let mut cfgs = Vec::new();
    while before(first) == "]" {
        let open = opening(text, tokens, first)?;
        if before(open) != "#" {
            break;
        }
        if word(open + 1) == "cfg" && word(open + 2) == "(" {
            cfgs.push((open - 1, first - 1));
        }
        first = open - 1;
    }
    cfgs.reverse();
    let placed = matches!(before(first), "" | ";" | "{" | "}" | "]");
    placed.then_some((first, cfgs))
}

/// The index of the token that opens the group closed just before
/// `after`.
fn opening(text: &str, tokens: &[Token], after: usize) -> Option<usize> {
    let mut depth = 0usize;
    // mutant-equivalent: (replace 0 with 1) in valid Rust the opener that `outer` looks for has `#` or `pub` before it, so it is never token 0.
    for at in (0..after).rev() {
        match word(text, tokens, at) {
            ")" | "]" | "}" => depth += 1,
            "(" | "[" | "{" => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// The index of the first token from `from` on that is `stop` outside
/// every group.
fn until(text: &str, tokens: &[Token], from: usize, stop: &str) -> Option<usize> {
    let mut at = from;
    loop {
        match word(text, tokens, at) {
            // The end of the file, or of the group `from` stands in.
            "" | ")" | "]" | "}" => return None,
            "(" | "[" | "{" => at = close(text, tokens, at)?,
            found if found == stop => return Some(at),
            _ => {}
        }
        at += 1;
    }
}

fn item(
    text: &str,
    tokens: &[Token],
    keyword: usize,
    first: usize,
    cfgs: Vec<(usize, usize)>,
    scope: Scope,
) -> Option<Item> {
    // The type follows `const NAME :`.
    let ty_start = keyword + 3;
    let equals = until(text, tokens, ty_start, "=")?;
    let semi = until(text, tokens, equals, ";")?;
    let ty: Vec<&str> = (ty_start..equals)
        .map(|at| word(text, tokens, at))
        .collect();
    let (bound, array) = element(&ty)?;
    let entries = entries(text, tokens, equals, semi);
    let name_span = tokens.get(keyword + 1)?.span;
    let name = name_span.text(text)?.to_string();
    let variants = variants(text, &entries, bound, &name, name_span.start);
    if variants.is_empty() {
        return None;
    }
    Some(Item {
        name,
        name_span,
        span: Span {
            start: tokens.get(first)?.span.start,
            end: tokens.get(semi)?.span.end,
        },
        keyword,
        semi,
        cfgs,
        scope,
        array,
        variants,
    })
}

/// The integer literals of the value after the `=` at token `from`, up to
/// the `;` at `to`, without those of array lengths, macro invocations, tuple
/// indices and generic arguments.
fn entries(text: &str, tokens: &[Token], from: usize, to: usize) -> Vec<Entry> {
    let word = |at: usize| word(text, tokens, at);
    let value_like = |at: usize| {
        tokens.get(at).is_some_and(|token| {
            matches!(
                token.kind,
                TokenKind::Ident | TokenKind::RawIdent | TokenKind::Literal(_)
            )
        }) || matches!(word(at), ")" | "]" | "}")
    };
    let mut found = Vec::new();
    // The open delimiters of the value, by token index.
    let mut open: Vec<usize> = Vec::new();
    let mut at = from;
    // mutant-equivalent: (replace < with <=) the token at `to` is the `;` of the item, which closes no group and is no literal.
    while at < to {
        let Some(token) = tokens.get(at) else { break };
        let after = |end: Option<usize>| end.map_or(to, |end| end + 1);
        match word(at) {
            "(" | "[" | "{" => open.push(at),
            ")" | "]" | "}" => {
                open.pop();
            }
            // A macro invocation, or generic arguments after `::`.
            // `close` scans on from the `!` to the group after it.
            "!" if matches!(word(at + 1), "(" | "[" | "{") => {
                at = after(close(text, tokens, at));
                continue;
            }
            "::" if word(at + 1) == "<" => {
                at = after(until(text, tokens, at, ">"));
                continue;
            }
            // The tuple index of `x.0`, or a method's name.
            "." => {
                at += 2;
                continue;
            }
            // The length of `[x; N]`, a const context, up to its `]`.
            ";" if open.last().is_some_and(|&open| word(open) == "[") => {
                at = after(open.pop().and_then(|open| close(text, tokens, open)));
                continue;
            }
            _ => {}
        }
        if token.kind == TokenKind::Literal(Literal::Integer)
            && let Some((value, suffix)) = token.span.text(text).and_then(expr::integer)
            && !matches!(suffix, "f32" | "f64")
        {
            let minus = at.checked_sub(1).map_or("", word) == "-"
                && !at.checked_sub(2).is_some_and(value_like);
            let start = if minus {
                tokens
                    .get(at - 1)
                    .map_or(token.span.start, |token| token.span.start)
            } else {
                token.span.start
            };
            found.push(Entry {
                span: Span {
                    start,
                    end: token.span.end,
                },
                value,
                negative: minus,
                suffix: suffix.to_string(),
            });
        }
        at += 1;
    }
    found
}

/// `n ^ 1` of an entry, when it stays inside the range of `bound`.
fn flip(entry: &Entry, bound: &str) -> Option<String> {
    let (max, min) = super::schema::bounds(bound);
    let value = entry.value ^ 1;
    let suffix = &entry.suffix;
    if !entry.negative {
        return max
            .is_none_or(|max| value <= max)
            .then(|| format!("{value}{suffix}"));
    }
    if value == 0 {
        return Some(format!("0{suffix}"));
    }
    // mutant-equivalent: (replace <= with <) `value` is `n ^ 1` of a negative `n` within the range, and `n ^ 1` equals the magnitude of the minimum only for `n` one past it.
    (min.is_some_and(|min| value <= min)).then(|| format!("-{value}{suffix}"))
}

/// The variants of plan 6.10, "Constants": the three of `literal` for one
/// literal, `n ^ 1` in one entry for two to eight, `n ^ 1` in every entry
/// for more.
fn variants(text: &str, entries: &[Entry], bound: &str, name: &str, at: usize) -> Vec<Variant> {
    let written = |entry: &Entry| entry.span.text(text).unwrap_or_default().to_string();
    // The type whose range bounds `entry`: its suffix, else the item's.
    fn bound_of<'a>(entry: &'a Entry, bound: &'a str) -> &'a str {
        if entry.suffix.is_empty() {
            bound
        } else {
            &entry.suffix
        }
    }
    match entries {
        [] => Vec::new(),
        [entry] => super::schema::literal_values(
            entry.value,
            entry.negative,
            &entry.suffix,
            bound_of(entry, bound),
        )
        .into_iter()
        .map(|new| Variant {
            at: entry.span.start,
            what: format!("replace {} with {new} in {name}", written(entry)),
            edits: vec![(entry.span, new)],
        })
        .collect(),
        entries if entries.len() <= 8 => entries
            .iter()
            .filter_map(|entry| {
                let new = flip(entry, bound_of(entry, bound))?;
                Some(Variant {
                    at: entry.span.start,
                    what: format!("replace {} with {new} in {name}", written(entry)),
                    edits: vec![(entry.span, new)],
                })
            })
            .collect(),
        entries => {
            let edits: Vec<(Span, String)> = entries
                .iter()
                .filter_map(|entry| Some((entry.span, flip(entry, bound_of(entry, bound))?)))
                .collect();
            if edits.is_empty() {
                return Vec::new();
            }
            vec![Variant {
                at,
                what: format!("replace each entry n with n ^ 1 in {name}"),
                edits,
            }]
        }
    }
}

/// Whether the tokens of `span` declare an item, an import or a generic
/// parameter named `name`: a function that does cannot name the item by
/// it (plan 6.10). A binding cannot: a pattern that is a constant's name
/// names the constant, and a `let` cannot shadow a static (E0530).
pub fn declares(text: &str, tokens: &[Token], span: Span, name: &str) -> bool {
    let first = tokens.partition_point(|token| token.span.start < span.start);
    let last = tokens.partition_point(|token| token.span.start < span.end);
    let word = |at: usize| word(text, tokens, at);
    let mut importing = false;
    for at in first..last {
        match word(at) {
            "use" => importing = true,
            ";" => importing = false,
            found if found == name => {
                let before = at.checked_sub(1).map_or("", word);
                if importing
                    || matches!(
                        before,
                        "const"
                            | "static"
                            | "fn"
                            | "struct"
                            | "enum"
                            | "union"
                            | "type"
                            | "mod"
                            | "trait"
                            | "as"
                            | "macro_rules"
                    )
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// The tokens from `from` to `to` inclusive, on one line, with `edits`
/// (spans of whole tokens or of runs of them) written instead of their
/// text: the space between two tokens is kept when it is plain space
/// without a line break, else it becomes one space, so that comments and
/// line breaks are left out.
pub fn flat(
    text: &str,
    tokens: &[Token],
    from: usize,
    to: usize,
    edits: &[(Span, String)],
) -> String {
    let mut out = String::new();
    let mut at = from;
    let mut last: Option<usize> = None;
    while at <= to {
        let Some(token) = tokens.get(at) else { break };
        if let Some(end) = last {
            let gap = text.get(end..token.span.start).unwrap_or(" ");
            if gap.chars().all(|c| c == ' ' || c == '\t') {
                out.push_str(gap);
            } else {
                out.push(' ');
            }
        }
        if let Some((span, new)) = edits
            .iter()
            .find(|(span, _)| span.start == token.span.start)
        {
            out.push_str(new);
            last = Some(span.end);
            at = tokens.partition_point(|token| token.span.start < span.end);
            continue;
        }
        out.push_str(token.span.text(text).unwrap_or_default());
        last = Some(token.span.end);
        at += 1;
    }
    out
}
