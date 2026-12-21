//! What the mutation gate reads of one source file: which code is test
//! code, which function and which trait implementation a place lies in,
//! and the comments that declare a mutant equivalent. Phase plan E0, 6.10.
//! Built on `testkit::rustlex`, as the plan says of the supplement.

use super::exclude::MIN_REASON;
use testkit::rustlex::{self, Span, Token, TokenKind};

/// The words that open an equivalence comment, after `//`.
pub const EXCUSE: &str = "mutant-equivalent:";

/// A function with a body that is not test code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// The name as written.
    pub name: String,
    /// The body, from `{` to `}` inclusive.
    pub body: Span,
    /// The last path segment of the trait, when the function stands in an
    /// `impl <Trait> for <Type>` block.
    pub implements: Option<String>,
}

/// A comment `// mutant-equivalent: <why>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excuse {
    /// The 1-based line of the comment.
    pub comment: usize,
    /// The line whose surviving mutants it accepts: the comment's own line
    /// when code stands before the comment, else the line of the next code.
    pub target: usize,
    /// Whether the comment says the mutant is not equivalent but out of
    /// reach of the cap ([`REACH`]): such a comment is not stale while its
    /// line yields a mutant, killed or not (U29-E1).
    pub reach: bool,
}

/// The words that open the reason of an out-of-reach comment.
pub const REACH: &str = "not equivalent, but out of reach of the cap";

/// One source file, read.
#[derive(Debug, Clone)]
pub struct Source<'a> {
    /// The text.
    pub text: &'a str,
    /// The tokens without whitespace and comments.
    pub code: Vec<Token>,
    /// The functions that are not test code and have a body, in the order
    /// in which they begin.
    pub functions: Vec<Function>,
    comments: Vec<Token>,
    line_starts: Vec<usize>,
    test: Vec<Span>,
}

impl<'a> Source<'a> {
    /// Reads `text`.
    ///
    /// # Errors
    ///
    /// Delimiters that do not match, in words.
    pub fn parse(text: &'a str) -> Result<Source<'a>, String> {
        let items = rustlex::items(text).map_err(|error| format!("the {error}"))?;
        let (mut code, mut comments) = (Vec::new(), Vec::new());
        for token in rustlex::tokens(text) {
            if token.kind == TokenKind::LineComment {
                comments.push(token);
            } else if !token.kind.is_trivia() {
                code.push(token);
            }
        }
        let line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        let mut test: Vec<Span> = items
            .modules
            .iter()
            .filter(|module| module.cfg_test)
            .map(|module| module.span)
            .collect();
        test.extend(
            items
                .functions
                .iter()
                .filter(|function| function.test || function.cfg_test)
                .map(|function| function.span),
        );
        let mut source = Source {
            text,
            code,
            functions: Vec::new(),
            comments,
            line_starts,
            test,
        };
        let impls = source.trait_impls();
        for function in &items.functions {
            let Some(body) = function.body else { continue };
            if function.test || function.cfg_test {
                continue;
            }
            // The innermost block is the one that begins last.
            let implements = impls
                .iter()
                // mutant-equivalent: the brace of an impl block is never
                // the brace of a function's body, so the two starts differ.
                .rfind(|(block, _)| block.start < body.start && body.end <= block.end)
                .and_then(|(_, name)| name.clone());
            source.functions.push(Function {
                name: function.name.to_string(),
                body,
                implements,
            });
        }
        Ok(source)
    }

    /// Every `impl` block: its braces, and the trait's last path segment
    /// when it is `impl <Trait> for <Type>`.
    fn trait_impls(&self) -> Vec<(Span, Option<String>)> {
        let word = |at: usize| self.code.get(at).map(|token| self.text_of(token));
        let mut found = Vec::new();
        for at in 0..self.code.len() {
            // An item begins the text or follows an item, an attribute or a
            // qualifier; `impl Trait` in a type follows something else.
            let item = at.checked_sub(1).and_then(word).is_none_or(|before| {
                matches!(before, "}" | ";" | "]" | "{" | "unsafe" | "default")
            });
            if word(at) != Some("impl") || !item {
                continue;
            }
            let (mut angle, mut name, mut implements) = (0usize, None, None);
            // mutant-equivalent: beginning at `impl` itself (`at`) reads
            // one more word, which the trait's or the type's name replaces.
            let mut next = at + 1;
            let open = loop {
                let Some(token) = self.code.get(next) else {
                    break None;
                };
                match self.text_of(token) {
                    "<" => angle += 1,
                    ">" => angle = angle.saturating_sub(1),
                    ">>" => angle = angle.saturating_sub(2),
                    "for" if angle == 0 => implements = name.take(),
                    "{" | ";" if angle == 0 => break Some(next),
                    text if angle == 0 && token.kind == TokenKind::Ident => {
                        name = Some(text.to_string());
                    }
                    _ => {}
                }
                next += 1;
            };
            if let Some(span) = open.and_then(|open| self.group(open)) {
                found.push((span, implements));
            }
        }
        found
    }

    /// The span of the group that the delimiter at index `open` of the
    /// code tokens opens, from it to its closing delimiter.
    fn group(&self, open: usize) -> Option<Span> {
        let first = self.code.get(open)?;
        let mut depth = 0usize;
        for token in self.code.iter().skip(open) {
            match self.text_of(token) {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(Span {
                            start: first.span.start,
                            end: token.span.end,
                        });
                    }
                }
                _ if depth == 0 => return None,
                _ => {}
            }
        }
        None
    }

    /// `reason`, the text of comment `index` on `line`, with the comments that
    /// continue it on the lines below as far as the words of [`REACH`]
    /// go, each word separated by one space.
    fn wrapped(&self, reason: &str, index: usize, mut line: usize) -> String {
        let mut words: Vec<&str> = reason.split_whitespace().collect();
        for next in self.comments.iter().skip(index + 1) {
            let at = self.line(next.span.start);
            // mutant-equivalent: (of `==` and `>`) the count only stops the
            // reading early; words after those of `REACH` leave
            // `starts_with` as it is.
            if words.len() >= REACH.split_whitespace().count()
                || at != line + 1
                || self.code.iter().any(|token| {
                    // mutant-equivalent: (of `<=` only) no code token begins
                    // where a comment begins.
                    self.line(token.span.start) == at && token.span.start < next.span.start
                })
            {
                break;
            }
            let Some(text) = self.text_of(next).strip_prefix("//") else {
                break;
            };
            words.extend(text.split_whitespace());
            line = at;
        }
        words.join(" ")
    }

    /// The text of a token.
    pub fn text_of(&self, token: &Token) -> &'a str {
        token.span.text(self.text).unwrap_or_default()
    }

    /// The 1-based line of the byte at `offset`.
    pub fn line(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|start| *start <= offset)
    }

    /// The 1-based column of the byte at `offset`, counted in characters.
    pub fn column(&self, offset: usize) -> usize {
        let start = self
            .line(offset)
            .checked_sub(1)
            .and_then(|index| self.line_starts.get(index))
            .copied()
            // mutant-equivalent: `line` is at least 1 and at most the
            // number of line starts, so the value is always found.
            .unwrap_or(0);
        self.text
            .get(start..offset)
            .map_or(1, |before| before.chars().count() + 1)
    }

    /// Whether the byte at `offset` lies in test code: in a function with
    /// `#[test]` or `#[cfg(test)]`, or in a module with `#[cfg(test)]`.
    pub fn in_test(&self, offset: usize) -> bool {
        self.test
            .iter()
            .any(|span| span.start <= offset && offset < span.end)
    }

    /// The innermost function of [`Source::functions`] in whose body the
    /// byte at `offset` lies.
    pub fn function(&self, offset: usize) -> Option<&Function> {
        // The innermost body is the one that begins last.
        self.functions
            .iter()
            .rfind(|function| function.body.start <= offset && offset < function.body.end)
    }

    /// Whether `token` stands between the braces of the body of a function
    /// that is not test code.
    pub fn logic(&self, token: &Token) -> bool {
        self.function(token.span.start).is_some_and(|function| {
            token.span.start != function.body.start && token.span.end != function.body.end
        })
    }

    /// The equivalence comments of the file, in the order written.
    ///
    /// # Errors
    ///
    /// The line of a comment that gives no reason of at least
    /// [`MIN_REASON`] characters, or after which no code follows, and what
    /// is wrong with it.
    pub fn excuses(&self) -> Result<Vec<Excuse>, (usize, String)> {
        let mut found = Vec::new();
        for (index, comment) in self.comments.iter().enumerate() {
            let Some(reason) = self
                .text_of(comment)
                .strip_prefix("//")
                .and_then(|text| text.trim_start().strip_prefix(EXCUSE))
            else {
                continue;
            };
            let line = self.line(comment.span.start);
            if reason.trim().chars().count() < MIN_REASON {
                return Err((
                    line,
                    format!(
                        "the equivalence comment gives no reason of at least {MIN_REASON} characters"
                    ),
                ));
            }
            let next = self
                .code
                // mutant-equivalent: no code token begins where a comment
                // begins, so `<` and `<=` divide the tokens alike.
                .partition_point(|token| token.span.start < comment.span.start);
            let before = next
                .checked_sub(1)
                .and_then(|index| self.code.get(index))
                // mutant-equivalent: (of `- 0` only) the byte behind the
                // token is a space or the comment, on the same line as its last byte.
                .map(|token| self.line(token.span.end.saturating_sub(1)));
            let target = if before == Some(line) {
                line
            } else {
                match self.code.get(next) {
                    Some(token) => self.line(token.span.start),
                    None => {
                        return Err((line, "no code follows the equivalence comment".to_string()));
                    }
                }
            };
            found.push(Excuse {
                comment: line,
                target,
                reach: self.wrapped(reason, index, line).starts_with(REACH),
            });
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "use std::fmt;
pub struct P(u8);
impl fmt::Display for P {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, \"p\") }
}
impl<T: Clone> From<Vec<T>> for P where T: Copy {
    fn from(_: Vec<T>) -> P { P(0) }
}
impl P {
    pub fn get(&self) -> u8 { self.0 }
}
fn free(x: impl fmt::Debug) -> u8 { fn inner() -> u8 { 1 } inner() }
trait T { fn decl(&self); fn given(&self) -> u8 { 2 } }
#[cfg(test)]
mod tests {
    const N: u8 = 3;
    #[test]
    fn t() { assert_eq!(N, 3); }
}
#[test]
fn lone() { let é = 4; }
";

    fn at(needle: &str) -> usize {
        assert_eq!(TEXT.matches(needle).count(), 1, "{needle}");
        TEXT.find(needle).unwrap()
    }

    // spec: none - phase plan E0, 6.10: the exclusions name "`main`
    // functions" and "`Display` implementations", and the supplement
    // mutates "outside tests"; so a place in a file has a function, perhaps
    // a trait it implements, and is test code or not. `#[test]` and
    // `#[cfg(test)]` are what `testkit::rustlex::items` reports.
    #[test]
    fn functions_outside_tests_with_the_trait_they_implement() {
        let source = Source::parse(TEXT).unwrap();
        let listed: Vec<(&str, Option<&str>)> = source
            .functions
            .iter()
            .map(|f| (f.name.as_str(), f.implements.as_deref()))
            .collect();
        assert_eq!(
            listed,
            [
                ("fmt", Some("Display")),
                ("from", Some("From")),
                ("get", None),
                ("free", None),
                ("inner", None),
                ("given", None),
            ]
        );
        assert_eq!(
            source.function(at("P(0)")).map(|f| f.name.as_str()),
            Some("from")
        );
        assert_eq!(
            source.function(at("1 }")).map(|f| f.name.as_str()),
            Some("inner")
        );
        assert_eq!(
            source.function(at("inner() }")).map(|f| f.name.as_str()),
            Some("free")
        );
        assert_eq!(source.function(at("struct P")), None);
        assert_eq!(source.function(at("N, 3")), None);
        assert!(!source.in_test(at("2 }")));
        assert!(!source.in_test(at("#[cfg(test)]") - 1));
        assert!(source.in_test(at("const N")));
        assert!(source.in_test(at("N, 3")));
        assert!(source.in_test(at("let é")));
        assert!(!source.in_test(at("trait T")));
    }

    // spec: none - a finding names `file:line` (phase plan E0, section 2),
    // and a mutant's name gives line and column as `cargo-mutants` does:
    // both 1-based, the column in characters.
    #[test]
    fn lines_and_columns_are_1_based_and_columns_count_characters() {
        let source = Source::parse(TEXT).unwrap();
        assert_eq!((source.line(0), source.column(0)), (1, 1));
        assert_eq!(
            (
                source.line(at("pub struct")),
                source.column(at("pub struct"))
            ),
            (2, 1)
        );
        assert_eq!(
            (source.line(at("P(0)")), source.column(at("P(0)"))),
            (7, 31)
        );
        // `é` is two bytes and one character: `4` is the 21st character.
        assert_eq!(
            (source.line(at("4; }")), source.column(at("4; }"))),
            (21, 21)
        );
        assert_eq!(source.line(at("\nfn lone")), 20);
        assert_eq!(source.line(TEXT.len()), 22);
    }

    // spec: none - phase plan E0, 4.9, "no silent pass": "a changed logic
    // file for which zero mutants were generated". Logic is what stands
    // between the braces of the body of a function outside tests; this step
    // fixes that reading (row A16 of the plan). `scope::logic_lines`
    // adds no exclusion of its own, so with no exclusions it reads the same
    // lines as [`Source::logic`].
    #[test]
    fn logic_lines_are_the_code_lines_of_function_bodies_outside_tests() {
        use super::super::exclude::Exclusions;
        use super::super::scope;
        let exclusions = Exclusions::default();
        let lines = |text| scope::logic_lines("f.rs", &Source::parse(text).unwrap(), &exclusions);
        assert_eq!(
            lines(TEXT).into_iter().collect::<Vec<_>>(),
            [4, 7, 10, 12, 13]
        );
        let spread = "fn f() -> u8 {\n    // a comment\n\n    1\n}\nconst A: u8 = 2;\n";
        assert_eq!(lines(spread).into_iter().collect::<Vec<_>>(), [4]);
        // The braces of the body are no logic: a line that changes only
        // the signature (`fn f` to `pub fn f`) changes no behaviour, and no
        // mutator of either source has anything to act on there.
        assert!(lines("pub fn f() {\n}\n").is_empty());
    }

    // spec: rules:must-fail:6
    // CLAUDE.md, "Tests must be able to fail": "add it, or record next to
    // the code why the mutant is equivalent." Phase plan E0, 6.10:
    // "`// mutant-equivalent: <why>` next to the code". Next to the code is
    // behind it on its line, or on the line or lines before it.
    #[test]
    fn an_equivalence_comment_accepts_the_line_it_stands_on_or_before() {
        let text = "fn f(a: u8) -> u8 {
    let b = a + 0; // mutant-equivalent: adding nothing changes nothing
    // mutant-equivalent: the order of the two is free, and the
    // reason goes on in a second line.
    let c = b * 1;

    //mutant-equivalent:   exactly twenty chars
    c
}
";
        assert_eq!(
            Source::parse(text).unwrap().excuses(),
            Ok(vec![
                Excuse {
                    comment: 2,
                    target: 2,
                    reach: false
                },
                Excuse {
                    comment: 3,
                    target: 5,
                    reach: false
                },
                Excuse {
                    comment: 7,
                    target: 8,
                    reach: false
                },
            ])
        );
        // Not such comments: other words, a doc comment, a string.
        let other = "/// mutant-equivalent: this is documentation of f, not code\n\
fn f() -> &'static str {\n    // mutant equivalent: without the hyphen it is prose\n    \
\"// mutant-equivalent: text in a string is text\"\n}\n";
        assert_eq!(Source::parse(other).unwrap().excuses(), Ok(Vec::new()));
    }

    // spec: rules:must-fail:6
    // CLAUDE.md, "Tests must be able to fail": "record next to the code
    // why the mutant is equivalent": a comment without a why, or next to
    // no code, records nothing. The 20 characters are those of `EX001`.
    #[test]
    fn an_equivalence_comment_without_a_reason_or_without_code_is_an_error() {
        for (text, error) in [
            (
                "fn f() {\n    // mutant-equivalent:\n    g();\n}\n",
                (
                    2,
                    "the equivalence comment gives no reason of at least 20 characters",
                ),
            ),
            (
                "fn f() {\n    g(); // mutant-equivalent: nineteen characters\n}\n",
                (
                    2,
                    "the equivalence comment gives no reason of at least 20 characters",
                ),
            ),
            (
                "fn f() {}\n// mutant-equivalent: nothing follows this comment\n",
                (2, "no code follows the equivalence comment"),
            ),
        ] {
            assert_eq!(
                Source::parse(text).unwrap().excuses(),
                Err((error.0, error.1.to_string())),
                "{text:?}"
            );
        }
    }

    // spec: none - `testkit::rustlex::items` reports delimiters that do
    // not match; such a file cannot be mutated and the gate must say so.
    #[test]
    fn a_text_with_delimiters_that_do_not_match_is_an_error() {
        assert_eq!(
            Source::parse("fn f() { (").map(|_| ()),
            Err("the delimiter opened at byte 9 is never closed".to_string())
        );
    }

    fn implemented(text: &str) -> Vec<(String, Option<String>)> {
        Source::parse(text)
            .unwrap()
            .functions
            .into_iter()
            .map(|function| (function.name, function.implements))
            .collect()
    }

    // spec: none - phase plan E0, 6.10: the exclusions name "`Display`
    // implementations"; which trait a block implements is read from
    // `impl <Trait> for <Type>` (Rust Reference, `[items.impl.trait]`),
    // where `for` and the block's `{` stand outside every `<..>`, and a
    // `for<'a>` elsewhere (`[bound.higher-ranked]`) names no trait.
    #[test]
    fn the_trait_of_an_impl_is_read_outside_angle_brackets_only() {
        let trait_of = |text: &str| {
            let found = implemented(text);
            assert_eq!(found.len(), 1, "{text}");
            found.into_iter().next().unwrap().1
        };
        // The first token of the file, and a trait named by one word.
        assert_eq!(
            trait_of("impl Display for P { fn fmt(&self) -> u8 { 1 } }"),
            Some("Display".to_string())
        );
        // An inherent impl whose generics close with `>` and with `>>`
        // before a higher-ranked bound.
        assert_eq!(
            trait_of("impl<A: Into<B>, F: for<'a> Fn(&'a u8)> X<A, F> { fn m() {} }"),
            None
        );
        assert_eq!(
            trait_of("impl<A: Into<Vec<B>>, F: for<'a> Fn(&'a u8)> X<A, F> { fn m() {} }"),
            None
        );
        assert_eq!(
            trait_of("impl X<dyn for<'a> Fn(&'a u8)> { fn m() {} }"),
            None
        );
        // A `;` inside the type's arguments does not end the header.
        assert_eq!(
            trait_of("impl Tr for X<[u8; 4]> { fn m() {} }"),
            Some("Tr".to_string())
        );
        // A function with a higher-ranked `where` clause is no impl.
        assert_eq!(
            implemented("fn outer<F>() where for<'a> F: Fn(&'a u8) { fn inner() {} }"),
            [("outer".to_string(), None), ("inner".to_string(), None)]
        );
    }

    // spec: none - the places of this module (this step's design, row A16
    // of the plan): a group begins at a delimiter; a span ends before the
    // byte after it; a column outside the text is 1.
    #[test]
    fn groups_and_spans_have_exact_ends() {
        let source = Source::parse("fn f() { a; (b) }").unwrap();
        // Tokens: fn f ( ) { a ; ( b ) }
        assert_eq!(source.group(5), None);
        assert_eq!(source.group(7), Some(Span { start: 12, end: 15 }));

        let two = Source::parse("fn f() { 1 } fn g() { 2 }").unwrap();
        // The body begins with its `{` (byte 7), which lies in it.
        assert_eq!(two.function(7).map(|f| f.name.as_str()), Some("f"));
        assert_eq!(two.function(6).map(|f| f.name.as_str()), None);
        assert_eq!(two.function(11).map(|f| f.name.as_str()), Some("f"));
        assert_eq!(two.function(12).map(|f| f.name.as_str()), None);
        assert_eq!(two.column(two.text.len() + 1), 1);

        let text = "#[cfg(test)]\nmod tests { fn t() {} }\nfn f() {}\n";
        let tests = Source::parse(text).unwrap();
        assert!(tests.in_test(text.find("fn t").unwrap()));
        assert!(tests.in_test(text.find("}\nfn f").unwrap()));
        assert!(!tests.in_test(text.find("\nfn f").unwrap()));
    }

    // spec: rules:must-fail:6
    // CLAUDE.md, "Tests must be able to fail": "record next to the code why
    // the mutant is equivalent". The comment stands behind code on its
    // line also when that code is one character at the start of the line.
    #[test]
    fn an_equivalence_comment_behind_a_single_character_accepts_its_line() {
        let text = "fn f() {\n    g(\n) // mutant-equivalent: the call has no effect at all\n    ;\n    h();\n}\n";
        assert_eq!(
            Source::parse(text).unwrap().excuses(),
            Ok(vec![Excuse {
                comment: 3,
                target: 3,
                reach: false
            }])
        );
    }

    // spec: none - phase plan E0, 6.10, "Equivalence comments", as changed
    // by U29-E1 (docs/deviations.md): a comment whose reason opens with the
    // words of `REACH` is marked, and no other is.
    #[test]
    fn an_out_of_reach_comment_is_marked() {
        let text = "fn f() {\n    // mutant-equivalent: not equivalent, but out of reach of the cap:\n    // `t` fails on it.\n    g();\n    // mutant-equivalent: it is not equivalent, but out of reach of the cap\n    h();\n}\n";
        assert_eq!(
            Source::parse(text).unwrap().excuses(),
            Ok(vec![
                Excuse {
                    comment: 2,
                    target: 4,
                    reach: true
                },
                Excuse {
                    comment: 5,
                    target: 6,
                    reach: false
                },
            ])
        );
    }

    // spec: none - phase plan E0, 6.10, "Equivalence comments", as changed
    // by U29-E1: the words of `REACH` may wrap onto one or more comment
    // lines that follow; a comment after code or a blank line does not
    // continue them.
    #[test]
    fn an_out_of_reach_comment_may_wrap() {
        let text = "fn f() {\n    // mutant-equivalent: not equivalent, but out of reach of the\n    //   cap: `t` fails on it.\n    g();\n    // mutant-equivalent: not equivalent, but out of reach of the\n    g();\n    // cap\n    h();\n    // mutant-equivalent: not equivalent, but out of reach of the\n\n    // cap\n    k();\n    // mutant-equivalent: not equivalent, but out of\n    // reach of the\n    // cap\n    l();\n    // mutant-equivalent: not equivalent, but out of reach of the\n    m(); // cap\n    n();\n}\n";
        let reach: Vec<bool> = Source::parse(text)
            .unwrap()
            .excuses()
            .unwrap()
            .iter()
            .map(|excuse| excuse.reach)
            .collect();
        assert_eq!(reach, [true, false, false, true, false]);
    }
}
