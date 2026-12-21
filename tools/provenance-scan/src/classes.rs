//! The shared alphabet and the mapping of C and Rust tokens to it. Phase
//! plan E0, 6.11: "tokenise C and Rust into a shared alphabet of about 40
//! classes (identifiers collapsed, literals by value class, operator
//! families, control keywords, call, index, field access, assignment;
//! declarations, types, casts and punctuation that differ systematically
//! between the languages are dropped)".
//!
//! Source: the keywords and operators of C are those of ISO/IEC 9899:2011,
//! 6.4.1 and 6.4.6 (not in `specs/`); those of Rust are the Reference's as
//! `testkit::rustlex` names it. Which token goes to which class, and what
//! is dropped, is this step's design, tuned on the synthetic tree only
//! (plan 6.11, "Rule 5"); the rules are listed at [`classes`].

use std::ops::Range;

use testkit::rustlex;

use crate::raw::{Lang, Number, Raw, RawKind};

/// A class of the shared alphabet. The discriminant is the byte that is
/// hashed, so the order is part of every stored index: a class is added at
/// the end, and the index version rises with any other change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Class {
    /// `if`, and `?` of C.
    If = 1,
    /// `else`, and the `:` of a C conditional expression.
    Else,
    /// `while`, and `loop` of Rust.
    While,
    /// `for`.
    For,
    /// `switch` and `match`.
    Switch,
    /// `case` and `default` of C, `=>` of Rust.
    Case,
    /// `break`.
    Break,
    /// `continue`.
    Continue,
    /// `return`.
    Return,
    /// `goto`.
    Goto,
    /// Any identifier that is not called.
    Id,
    /// An identifier directly before `(`, a macro invocation, `sizeof`.
    Call,
    /// `[` after an operand.
    Index,
    /// `.`, and `->` of C.
    Field,
    /// `..` and `..=` of Rust.
    Range,
    /// The number 0, and `false`.
    Int0,
    /// The number 1, and `true`.
    Int1,
    /// A whole number from 2 to 16.
    IntSmall,
    /// A whole number above 16.
    IntBig,
    /// Any other number.
    Float,
    /// A string literal.
    Str,
    /// A character literal.
    Char,
    /// `+`.
    Add,
    /// `-`.
    Sub,
    /// `*` between operands.
    Mul,
    /// `/` and `%`.
    Div,
    /// `<<`.
    Shl,
    /// `>>`.
    Shr,
    /// `&` between operands.
    And,
    /// `|`.
    Or,
    /// `^`.
    Xor,
    /// `&&`.
    LAnd,
    /// `||`.
    LOr,
    /// `!` and `~`.
    Not,
    /// `==`.
    Eq,
    /// `!=`.
    Ne,
    /// `<`, `>`, `<=`, `>=`.
    Rel,
    /// `=`.
    Assign,
    /// A compound assignment; `++` and `--` are this and then [`Class::Int1`].
    AssignOp,
}

/// The number of classes.
pub const CLASSES: usize = 39;

#[cfg(test)]
impl Class {
    /// A short name, for the tests.
    pub fn name(self) -> &'static str {
        match self {
            Class::If => "if",
            Class::Else => "else",
            Class::While => "while",
            Class::For => "for",
            Class::Switch => "switch",
            Class::Case => "case",
            Class::Break => "break",
            Class::Continue => "continue",
            Class::Return => "return",
            Class::Goto => "goto",
            Class::Id => "id",
            Class::Call => "call",
            Class::Index => "index",
            Class::Field => "field",
            Class::Range => "range",
            Class::Int0 => "0",
            Class::Int1 => "1",
            Class::IntSmall => "small",
            Class::IntBig => "big",
            Class::Float => "float",
            Class::Str => "str",
            Class::Char => "char",
            Class::Add => "+",
            Class::Sub => "-",
            Class::Mul => "*",
            Class::Div => "/",
            Class::Shl => "<<",
            Class::Shr => ">>",
            Class::And => "&",
            Class::Or => "|",
            Class::Xor => "^",
            Class::LAnd => "&&",
            Class::LOr => "||",
            Class::Not => "!",
            Class::Eq => "==",
            Class::Ne => "!=",
            Class::Rel => "<",
            Class::Assign => "=",
            Class::AssignOp => "op=",
        }
    }
}

/// A token of the shared alphabet with the line it stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// The class.
    pub class: Class,
    /// The 1-based line of the raw token it came from.
    pub line: u32,
}

/// The class of a number: 0, 1, 2 to 16, above, and everything that is no
/// whole number.
fn number_class(number: Number) -> Class {
    match number {
        Number::Int(0) => Class::Int0,
        Number::Int(1) => Class::Int1,
        Number::Int(2..=16) => Class::IntSmall,
        Number::Int(_) => Class::IntBig,
        Number::Float(_) | Number::Odd(_) => Class::Float,
    }
}

/// The class of a word that both languages, or one of them, reserve for
/// control flow or a truth value.
fn keyword(word: &str, lang: Lang) -> Option<Class> {
    Some(match (word, lang) {
        ("if", _) => Class::If,
        ("else", _) => Class::Else,
        ("while", _) | ("loop", Lang::Rust) => Class::While,
        ("for", _) => Class::For,
        ("switch", Lang::C) | ("match", Lang::Rust) => Class::Switch,
        ("case" | "default", Lang::C) => Class::Case,
        ("break", _) => Class::Break,
        ("continue", _) => Class::Continue,
        ("return", _) => Class::Return,
        ("goto", Lang::C) => Class::Goto,
        ("true", _) => Class::Int1,
        ("false", _) => Class::Int0,
        _ => return None,
    })
}

/// The class of an operator that means the same wherever it stands.
fn operator(text: &str) -> Option<Class> {
    Some(match text {
        "+" => Class::Add,
        "-" => Class::Sub,
        "/" | "%" => Class::Div,
        "<<" => Class::Shl,
        ">>" => Class::Shr,
        "|" => Class::Or,
        "^" => Class::Xor,
        "||" => Class::LOr,
        "!" | "~" => Class::Not,
        "==" => Class::Eq,
        "!=" => Class::Ne,
        "<" | ">" | "<=" | ">=" => Class::Rel,
        "=" => Class::Assign,
        "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=" => Class::AssignOp,
        "." | "->" => Class::Field,
        ".." | "..=" | "..." => Class::Range,
        "=>" => Class::Case,
        _ => return None,
    })
}

/// The words of C that name or qualify a type or a storage class (ISO/IEC
/// 9899:2011, 6.4.1), and `do`, which Rust has no word for.
const C_DROPPED: [&str; 24] = [
    "_Bool", "auto", "bool", "char", "const", "do", "double", "enum", "extern", "float", "inline",
    "int", "long", "register", "restrict", "short", "signed", "static", "struct", "typedef",
    "union", "unsigned", "void", "volatile",
];

/// The words of Rust that declare, qualify or bind and have no class.
const RUST_DROPPED: [&str; 23] = [
    "_", "async", "await", "crate", "dyn", "enum", "extern", "impl", "in", "mod", "move", "mut",
    "pub", "ref", "struct", "super", "trait", "type", "unsafe", "use", "where", "union", "box",
];

/// How far a look ahead goes before it gives up, in tokens. A cast or a
/// list of generic arguments longer than this is read as expression text;
/// the bound keeps the work linear on hostile input.
const LOOK: usize = 64;

/// The raw tokens `raw` of a text in `lang` as tokens of the shared
/// alphabet.
///
/// The rules, for both languages:
///
/// - A word of control flow is its class; `true` is 1 and `false` is 0; a
///   number is its value class; a string or character literal is its class.
/// - An identifier directly before `(` is a call, any other an identifier.
/// - `[` after an operand (an identifier, a literal, `)` or `]`) is an
///   index. `*` and `&` after an operand are operators; elsewhere they are
///   a dereference, an address or part of a type, and dropped.
/// - Parentheses, braces, `]`, `;` and `,` are dropped, and so are comments.
///
/// For C: type and storage words are dropped, with the tag after `struct`,
/// `union` and `enum`. `(` followed by a type word, type words, names and
/// `*` up to `)` is a cast and dropped; so is `(name *)` where no operand
/// stands before it, and `(name)` there when a name, a literal or `(`
/// follows and no `if`, `while`, `for` or `switch` stands before. At the
/// beginning of a statement, `name` before `name` (with any `*` between)
/// and then `=`, `;`, `,` or `[` is the type of a declaration and dropped.
/// `?` is `if`; the `:` that answers it is `else`; any other `:` is
/// dropped. `++` and `--` are a compound assignment of 1. `sizeof` is a
/// call. `)` that closes the condition of `if`, `while`, `for` or `switch`
/// is no operand.
///
/// For Rust: the words that declare or bind (`let`, `mut`, `pub`, ...) are
/// dropped; so are attributes, lifetimes, `?`, `_`, the segments of a path
/// but the last with their generic arguments, `as` with the type after it,
/// the type after the `:` of `let`, `const` and `static`, and the
/// signature of a nested `fn`. `name!` before a bracket is a call. `=>` is
/// `case`; `..` and `..=` are a range.
///
/// The work is linear in the number of tokens, and nothing recurses.
pub fn classes(raw: &[Raw<'_>], lang: Lang) -> Vec<Token> {
    let code: Vec<Raw<'_>> = raw
        .iter()
        .filter(|token| !matches!(token.kind, RawKind::Comment | RawKind::Lifetime))
        .copied()
        .collect();
    let mut reader = Reader::new(&code, lang);
    drive(&mut reader, |reader, token| {
        let start = std::mem::replace(&mut reader.start, false);
        let control = reader.control.take();
        match token.kind {
            RawKind::Number(number) => reader.literal(number_class(number), token),
            RawKind::Str => reader.literal(Class::Str, token),
            RawKind::Char => reader.literal(Class::Char, token),
            RawKind::Ident if lang == Lang::C => reader.c_word(token, start),
            RawKind::Ident => reader.rust_word(token),
            RawKind::Punct if lang == Lang::C => reader.c_punct(token, control),
            RawKind::Punct => reader.rust_punct(token),
            // Never reached: `code` was filtered of every comment and
            // lifetime above; `drive` moves past it.
            RawKind::Comment | RawKind::Lifetime => {}
        }
    });
    reader.out
}

/// Hands each token to `step`, from `reader.at` on, until the tokens end.
/// A step that leaves `reader.at` where it was, or moves it back, is moved
/// on to the next token, so the loop ends after at most one step per token
/// whatever the steps do.
fn drive<'a>(reader: &mut Reader<'_, 'a>, mut step: impl FnMut(&mut Reader<'_, 'a>, Raw<'a>)) {
    while let Some(token) = reader.raw.get(reader.at).copied() {
        let before = reader.at;
        step(reader, token);
        reader.at = reader.at.max(before + 1);
    }
}

/// The state of [`classes`].
struct Reader<'r, 'a> {
    raw: &'r [Raw<'a>],
    lang: Lang,
    /// The index of the token that is read next.
    at: usize,
    out: Vec<Token>,
    /// Whether what stands before is an operand.
    operand: bool,
    /// C: whether a statement begins here.
    start: bool,
    /// C: the control word directly before, if there is one.
    control: Option<Class>,
    /// C: for every open parenthesis, whether it holds a condition.
    groups: Vec<bool>,
    /// C: how many `?` wait for their `:`.
    ternary: u32,
    /// Rust: how many brackets are open.
    depth: usize,
    /// Rust: the depth at which a `:` opens the type of a declaration.
    annotate: Option<usize>,
}

impl<'r, 'a> Reader<'r, 'a> {
    fn new(raw: &'r [Raw<'a>], lang: Lang) -> Self {
        Reader {
            raw,
            lang,
            at: 0,
            out: Vec::new(),
            operand: false,
            start: true,
            control: None,
            groups: Vec::new(),
            ternary: 0,
            depth: 0,
            annotate: None,
        }
    }

    fn emit(&mut self, class: Class, token: Raw<'_>) {
        self.out.push(Token {
            class,
            line: token.line,
        });
    }

    // Like every step that takes one token, it leaves `at` in place, and
    // `drive` moves on.
    fn literal(&mut self, class: Class, token: Raw<'_>) {
        self.emit(class, token);
        self.operand = true;
    }

    /// The tokens from index `at` on; none when `at` is past the end.
    fn rest(&self) -> &'r [Raw<'a>] {
        self.raw.get(self.at..).unwrap_or_default()
    }

    /// Whether the token at index `at` is the punctuator `text`.
    fn punct(&self, at: usize, text: &str) -> bool {
        self.raw
            .get(at)
            .is_some_and(|token| token.kind == RawKind::Punct && token.text == text)
    }

    /// The identifier at index `at` that is no word of the language.
    fn name(&self, at: usize) -> Option<&'a str> {
        let token = self.raw.get(at)?;
        let plain = token.kind == RawKind::Ident
            && keyword(token.text, self.lang).is_none()
            && !C_DROPPED.contains(&token.text)
            && token.text != "sizeof";
        plain.then_some(token.text)
    }

    /// The number of `*` from index `at` on.
    fn stars(&self, at: usize) -> usize {
        (0..LOOK).take_while(|n| self.punct(at + n, "*")).count()
    }

    fn c_word(&mut self, token: Raw<'_>, start: bool) {
        let word = token.text;
        if let Some(class) = keyword(word, Lang::C) {
            self.emit(class, token);
            self.operand = matches!(class, Class::Int0 | Class::Int1);
            if matches!(class, Class::If | Class::While | Class::For | Class::Switch) {
                self.control = Some(class);
            }
        } else if C_DROPPED.contains(&word) {
            let tagged =
                matches!(word, "struct" | "union" | "enum") && self.name(self.at + 1).is_some();
            self.at += 1 + usize::from(tagged);
            self.start = start;
            self.operand = false;
        } else if start && self.declaration() {
            // mutant-equivalent: counting the `*` from `self.at` (the name,
            // so none) or from `self.at + 2` (one fewer) leaves some of the
            // declarator's `*` unskipped; each is then read with no operand
            // before it, so it is dropped, emits nothing, keeps the operand
            // false and touches no other state, as when it is skipped here.
            self.at += 1 + self.stars(self.at + 1);
            // mutant-equivalent: `start` is true only after `;`, `{`, `}`,
            // the `(` of `for`, a dropped type word or at the beginning, and
            // each of those leaves the operand false already.
            self.operand = false;
        } else {
            let call = word == "sizeof" || self.punct(self.at + 1, "(");
            self.emit(if call { Class::Call } else { Class::Id }, token);
            self.operand = true;
        }
    }

    /// C: whether the name at `at` is the type of a declaration: a name
    /// follows it, with any `*` between, and then `=`, `;`, `,` or `[`.
    fn declaration(&self) -> bool {
        let next = self.at + 1 + self.stars(self.at + 1);
        self.name(next).is_some()
            && ["=", ";", ",", "["]
                .iter()
                .any(|end| self.punct(next + 1, end))
    }

    /// C: the length in tokens of the cast that the `(` at `at` opens.
    fn cast(&self, control: bool) -> Option<usize> {
        let typed = |at: usize| {
            self.raw.get(at).is_some_and(|t| {
                t.kind == RawKind::Ident && t.text != "do" && C_DROPPED.contains(&t.text)
            })
        };
        let open = self.at;
        if typed(open + 1) {
            let inner = (1..LOOK)
                .take_while(|n| {
                    typed(open + n) || self.name(open + n).is_some() || self.punct(open + n, "*")
                })
                .count();
            return self.punct(open + 1 + inner, ")").then_some(inner + 2);
        }
        if self.operand || self.name(open + 1).is_none() {
            return None;
        }
        let stars = self.stars(open + 2);
        let close = open + 2 + stars;
        if !self.punct(close, ")") {
            return None;
        }
        let operand_follows = self.raw.get(close + 1).is_some_and(|t| {
            matches!(t.kind, RawKind::Number(_) | RawKind::Str | RawKind::Char)
                || (t.kind == RawKind::Ident && !C_DROPPED.contains(&t.text))
                || (t.kind == RawKind::Punct && t.text == "(")
        });
        (stars > 0 || (operand_follows && !control)).then_some(stars + 3)
    }

    fn c_punct(&mut self, token: Raw<'_>, control: Option<Class>) {
        let text = token.text;
        let mut operand = false;
        // mutant-equivalent: a step of 0 is a step of 1, because `drive`
        // moves on by one token when a step does not.
        let mut step = 1;
        match text {
            "(" => {
                if let Some(length) = self.cast(control.is_some()) {
                    step = length;
                } else {
                    self.groups.push(control.is_some());
                    self.start = control == Some(Class::For);
                }
            }
            ")" => operand = !self.groups.pop().unwrap_or(false),
            "[" if self.operand => self.emit(Class::Index, token),
            "]" => operand = true,
            "{" | "}" => self.start = true,
            ";" => {
                self.start = true;
                self.ternary = 0;
            }
            "?" => {
                self.emit(Class::If, token);
                self.ternary = self.ternary.saturating_add(1);
            }
            ":" if self.ternary > 0 => {
                self.emit(Class::Else, token);
                self.ternary -= 1;
            }
            "++" | "--" => {
                self.emit(Class::AssignOp, token);
                self.emit(Class::Int1, token);
                operand = self.operand;
            }
            "*" if self.operand => self.emit(Class::Mul, token),
            "&" if self.operand => self.emit(Class::And, token),
            "&&" => self.emit(Class::LAnd, token),
            // The ellipsis of a parameter list is no range.
            "..." => {}
            _ => {
                if let Some(class) = operator(text) {
                    self.emit(class, token);
                }
            }
        }
        self.operand = operand;
        self.at += step;
    }

    fn rust_word(&mut self, token: Raw<'_>) {
        let word = token.text;
        self.operand = false;
        if let Some(class) = keyword(word, Lang::Rust) {
            self.emit(class, token);
            self.operand = matches!(class, Class::Int0 | Class::Int1);
        } else if word == "as" {
            self.at += 1;
            self.skip_type();
            self.operand = true;
        } else if word == "fn" {
            // The signature of a nested function, up to its body.
            self.annotate = None;
            let rest = self.rest();
            self.at += rest
                .iter()
                .position(|t| t.kind == RawKind::Punct && matches!(t.text, "{" | ";"))
                .unwrap_or(rest.len());
        } else if matches!(word, "let" | "const" | "static") {
            self.annotate = Some(self.depth);
        } else if RUST_DROPPED.contains(&word) {
            // Dropped: nothing is emitted, and `drive` moves on.
        } else {
            let mut next = self.at + 1;
            if self.punct(next, "::") && self.opens_angle(next + 1) {
                next = self.angle_end(next + 1).unwrap_or(next);
            }
            if self.punct(next, "::") {
                // A segment of a path that is not the last.
                // mutant-equivalent: stopping at the `::` (`next`) instead
                // lets `rust_punct` read it next, which emits nothing,
                // changes neither depth nor annotation and leaves the
                // operand false, as this branch has already left it.
                self.at = next + 1;
            } else if self.punct(next, "(") {
                self.emit(Class::Call, token);
                // mutant-equivalent: the `(` at `next` is read next, and
                // `rust_punct` neither reads the operand for `(` nor keeps
                // it: it sets it to false.
                self.operand = true;
                self.at = next;
            } else if self.punct(next, "!")
                && ["(", "[", "{"]
                    .iter()
                    .any(|open| self.punct(next + 1, open))
            {
                self.emit(Class::Call, token);
                self.at = next + 1;
            } else {
                self.emit(Class::Id, token);
                self.operand = true;
                self.at = next;
            }
        }
    }

    /// Rust: whether the token at `at` opens generic arguments: a `<`, or
    /// a `<<` when the first argument is a qualified path (`<T as Tr>::X`),
    /// since the lexer reads the longest punctuator.
    fn opens_angle(&self, at: usize) -> bool {
        self.punct(at, "<") || self.punct(at, "<<")
    }

    /// Rust: the index after the `>` that closes the `<` at `open`, if it
    /// is found within the look-ahead and before a brace or a `;`.
    fn angle_end(&self, open: usize) -> Option<usize> {
        let mut nest: usize = 0;
        for at in open..open + LOOK {
            let token = self.raw.get(at)?;
            if token.kind != RawKind::Punct {
                continue;
            }
            match token.text {
                "<" => nest += 1,
                "<<" => nest += 2,
                ">" | ">>" => {
                    nest = nest.saturating_sub(token.text.len());
                    if nest == 0 {
                        return Some(at + 1);
                    }
                }
                "{" | "}" | ";" => return None,
                _ => {}
            }
        }
        None
    }

    /// Rust: passes over the type that begins at `at`: pointers and
    /// references, then a bracketed type, or a path with generic arguments.
    fn skip_type(&mut self) {
        self.at += self
            .rest()
            .iter()
            .take_while(|t| matches!(t.text, "*" | "&" | "&&" | "const" | "mut" | "dyn" | "impl"))
            .count();
        if self.punct(self.at, "(") || self.punct(self.at, "[") {
            self.skip_group();
            return;
        }
        // Each turn passes over at least one token, so there are no more
        // turns than tokens left; the bound keeps a wrong step from looping.
        for _ in self.rest() {
            if !self
                .raw
                .get(self.at)
                .is_some_and(|t| t.kind == RawKind::Ident)
            {
                break;
            }
            self.at += 1;
            if self.opens_angle(self.at) {
                self.at = self.angle_end(self.at).unwrap_or(self.at);
            }
            if !self.punct(self.at, "::") {
                break;
            }
            self.at += 1;
        }
    }

    /// Rust: passes over the group that the `(` or `[` at `at` opens, to
    /// the bracket that closes it or to the end.
    fn skip_group(&mut self) {
        let mut nest: usize = 0;
        let rest = self.rest();
        let close = rest.iter().position(|token| {
            if token.kind != RawKind::Punct {
                return false;
            }
            match token.text {
                "(" | "[" => nest += 1,
                ")" | "]" => {
                    nest = nest.saturating_sub(1);
                    return nest == 0;
                }
                _ => {}
            }
            false
        });
        self.at += close.map_or(rest.len(), |close| close + 1);
    }

    /// Rust: passes over the type of a declaration, from after its `:` to
    /// the `=` or `;` that ends it, or to a brace.
    fn skip_annotation(&mut self) {
        let mut nest: usize = 0;
        let rest = self.rest();
        let end = rest.iter().position(|token| {
            if token.kind != RawKind::Punct {
                return false;
            }
            match token.text {
                "(" | "[" | "<" => nest += 1,
                "<<" => nest += 2,
                ")" | "]" | ">" => nest = nest.saturating_sub(1),
                ">>" => nest = nest.saturating_sub(2),
                "=" | ";" if nest == 0 => return true,
                "{" | "}" => return true,
                _ => {}
            }
            false
        });
        self.at += end.unwrap_or(rest.len());
    }

    fn rust_punct(&mut self, token: Raw<'_>) {
        let text = token.text;
        let mut operand = false;
        self.at += 1;
        match text {
            "#" => {
                let open = self.at + usize::from(self.punct(self.at, "!"));
                if self.punct(open, "[") {
                    // mutant-equivalent: for `#[` `open` is `self.at`
                    // already; for `#![` `skip_group` from `self.at` first
                    // passes over the `!`, which opens no group, and then
                    // reads the same `[`.
                    self.at = open;
                    self.skip_group();
                }
                operand = self.operand;
            }
            "(" | "{" => self.depth += 1,
            "[" => {
                if self.operand {
                    self.emit(Class::Index, token);
                }
                self.depth += 1;
            }
            ")" | "]" => {
                self.depth = self.depth.saturating_sub(1);
                operand = true;
            }
            "}" => self.depth = self.depth.saturating_sub(1),
            ";" => self.annotate = None,
            "=" => {
                self.annotate = None;
                self.emit(Class::Assign, token);
            }
            ":" if self.annotate == Some(self.depth) => self.skip_annotation(),
            "?" => operand = self.operand,
            "*" if self.operand => self.emit(Class::Mul, token),
            "&" if self.operand => self.emit(Class::And, token),
            "&&" if self.operand => self.emit(Class::LAnd, token),
            "&&" | "->" | "~" => {}
            _ => {
                if let Some(class) = operator(text) {
                    self.emit(class, token);
                }
            }
        }
        self.operand = operand;
    }
}

/// The function bodies of a text in `lang`, as ranges of indices into its
/// raw tokens `raw`, each from the opening brace to the closing one, in
/// the order in which they begin.
///
/// In C a body is a brace group whose `{` follows a `)` (comments apart)
/// and that stands in no other body; no preprocessing is done, so braces
/// that only match after it (`#ifdef` around a `{`) can join two functions
/// into one or cut one short, and a body whose `{` follows a word (`const`
/// or `noexcept` of C++) is not found. In Rust the bodies are those of
/// `testkit::rustlex::items`, nested ones too; a text whose brackets do
/// not match is one body as a whole. Either way the text outside every
/// body is in no function.
pub fn functions(text: &str, raw: &[Raw<'_>], lang: Lang) -> Vec<Range<usize>> {
    match lang {
        Lang::C => c_functions(raw),
        Lang::Rust => rust_functions(text, raw),
    }
}

fn c_functions(raw: &[Raw<'_>]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut before = "";
    // The index of the `{` of the body that is open, and how many braces
    // are open in it.
    let mut open: Option<(usize, usize)> = None;
    for (at, token) in raw.iter().enumerate() {
        if token.kind == RawKind::Comment {
            continue;
        }
        let brace = if token.kind == RawKind::Punct {
            token.text
        } else {
            ""
        };
        open = match (open, brace) {
            (None, "{") if before == ")" => Some((at, 1)),
            (Some((first, nest)), "{") => Some((first, nest + 1)),
            (Some((first, 1)), "}") => {
                found.push(first..at + 1);
                None
            }
            (Some((first, nest)), "}") => Some((first, nest - 1)),
            (state, _) => state,
        };
        before = token.text;
    }
    if let Some((first, _)) = open {
        found.push(first..raw.len());
    }
    found
}

fn rust_functions(text: &str, raw: &[Raw<'_>]) -> Vec<Range<usize>> {
    let Ok(items) = rustlex::items(text) else {
        let whole = 0..raw.len();
        return if raw.is_empty() {
            Vec::new()
        } else {
            Vec::from([whole])
        };
    };
    let index = |offset: usize| raw.partition_point(|token| token.start < offset);
    let mut found: Vec<Range<usize>> = items
        .functions
        .iter()
        .filter_map(|function| function.body)
        .map(|body| index(body.start)..index(body.end))
        .collect();
    // mutant-equivalent: `rustlex::items` lists a function with a body when
    // it reaches the `{` of that body, so the bodies already come in the
    // order of their start; the sort keeps that order should `items` ever
    // list functions by where they begin, as its doc says.
    found.sort_by_key(|range| range.start);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::tokens;

    fn names(text: &str, lang: Lang) -> String {
        let named: Vec<&str> = classes(&tokens(text, lang), lang)
            .iter()
            .map(|t| t.class.name())
            .collect();
        named.join(" ")
    }

    /// The indices `drive` hands to a step that moves by `step`, from
    /// where it stands, over the tokens of `a b c d`.
    fn visits(step: impl Fn(usize) -> usize) -> Vec<usize> {
        let raw = tokens("a b c d", Lang::C);
        let mut reader = Reader::new(&raw, Lang::C);
        let mut seen = Vec::new();
        drive(&mut reader, |reader, _| {
            seen.push(reader.at);
            reader.at = step(reader.at);
        });
        seen
    }

    // spec: none - phase plan E0, 6.11, as changed on 2026-12-10 (user's
    // decision): every step of the loop moves at least one token forward,
    // so a step that does not cannot make the scan hang.
    #[test]
    fn every_step_moves_at_least_one_token_forward() {
        assert_eq!(visits(|at| at + 1), [0, 1, 2, 3]);
        assert_eq!(visits(|at| at), [0, 1, 2, 3]);
        assert_eq!(visits(|at| at.saturating_sub(1)), [0, 1, 2, 3]);
        assert_eq!(visits(|at| at + 2), [0, 2]);
        assert_eq!(visits(|at| at + 9), [0]);
    }

    // spec: none - phase plan E0, 6.11: "a shared alphabet of about 40
    // classes"; 39 here, each with its own byte and its own name.
    #[test]
    fn the_alphabet_has_39_classes_with_distinct_bytes_and_names() {
        let all: Vec<Class> = (0..=255u8).filter_map(class_of).collect();
        assert_eq!(all.len(), CLASSES);
        assert_eq!(all.first(), Some(&Class::If));
        assert_eq!(all.last(), Some(&Class::AssignOp));
        assert_eq!(Class::If as u8, 1);
        assert_eq!(Class::AssignOp as u8, 39);
        let mut names: Vec<&str> = all.iter().map(|c| c.name()).collect();
        assert!(names.iter().all(|name| !name.is_empty()));
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), CLASSES);
    }

    /// The class whose byte is `byte`, found through the names.
    fn class_of(byte: u8) -> Option<Class> {
        use Class::*;
        [
            If, Else, While, For, Switch, Case, Break, Continue, Return, Goto, Id, Call, Index,
            Field, Range, Int0, Int1, IntSmall, IntBig, Float, Str, Char, Add, Sub, Mul, Div, Shl,
            Shr, And, Or, Xor, LAnd, LOr, Not, Eq, Ne, Rel, Assign, AssignOp,
        ]
        .into_iter()
        .find(|class| *class as u8 == byte)
    }

    // spec: none - phase plan E0, 4.1: "C and Rust token class mapping
    // ×30"; 6.11: "identifiers collapsed, literals by value class, operator
    // families, control keywords, call, index, field access, assignment;
    // declarations, types, casts and punctuation that differ systematically
    // between the languages are dropped". Each line is a statement in C,
    // the statement a translator would write in Rust, and the classes both
    // must give, written by hand from the rules at `classes`.
    #[test]
    fn c_and_rust_statements_of_one_meaning_give_the_same_classes() {
        let cases: [(&str, &str, &str); 34] = [
            ("x = y + 1;", "x = y + 1;", "id = id + 1"),
            ("int x = 0;", "let mut x: u32 = 0;", "id = 0"),
            ("gz_item *p = q;", "let p = q;", "id = id"),
            ("struct point *p = q;", "let p: &Point = q;", "id = id"),
            ("unsigned char *p = buf;", "let p: &[u8] = buf;", "id = id"),
            ("const float k = 1.5f;", "const K: f32 = 1.5;", "id = float"),
            (
                "gz_count n;  n = 4;",
                "let n: Vec<Option<u8>>; n = 4;",
                "id id = small",
            ),
            ("x = (int)y;", "x = y as i32;", "id = id"),
            ("x = (gz_item *)y;", "x = y as *const Item;", "id = id"),
            (
                "x = (unsigned long)y + 1;",
                "x = y as u64 + 1;",
                "id = id + 1",
            ),
            ("x = (gz_len)y;", "x = y as Len;", "id = id"),
            (
                "a[i] = b[i + 2];",
                "a[i] = b[i + 2];",
                "id index id = id index id + small",
            ),
            (
                "p->len = s.len;",
                "p.len = s.len;",
                "id field id = id field id",
            ),
            ("f(a, b);", "f(a, b);", "call id id"),
            (
                "x = mem_swap(a, b);",
                "x = mem::swap(a, b);",
                "id = call id id",
            ),
            ("x = make();", "x = Vec::<u8>::new();", "id = call"),
            ("x = sizeof(int);", "x = size_of::<u32>();", "id = call"),
            ("assert(x == 1);", "assert!(x == 1);", "call id == 1"),
            ("v.push(x);", "v.push(x?);", "id field call id"),
            ("i++;", "i += 1;", "id op= 1"),
            ("n--;", "n -= 1;", "id op= 1"),
            (
                "x >>= 2; y |= 1;",
                "x >>= 2; y |= 1;",
                "id op= small id op= 1",
            ),
            (
                "if (a < b) { x = a; } else { x = b; }",
                "if a < b { x = a; } else { x = b; }",
                "if id < id id = id else id = id",
            ),
            (
                "while (n > 0) { n = f(n); }",
                "while n > 0 { n = f(n); }",
                "while id < 0 id = call id",
            ),
            (
                "return a * b / c % d;",
                "return a * b / c % d;",
                "return id * id / id / id",
            ),
            ("x = *p;", "x = *p;", "id = id"),
            ("f(&x);", "f(&mut x);", "call id"),
            (
                "x = a & b | c ^ ~d;",
                "x = a & b | c ^ !d;",
                "id = id & id | id ^ ! id",
            ),
            (
                "x = a << 3 >> 1;",
                "x = a << 3 >> 1;",
                "id = id << small >> 1",
            ),
            (
                "if (a && !b || c != d) return;",
                "if a && !b || c != d { return; }",
                "if id && ! id || id != id return",
            ),
            (
                "x = 0x1F + 017 + 300 + 2.5 + 16 + 17;",
                "x = 0x1F + 0o17 + 300 + 2.5 + 16 + 17;",
                "id = big + small + big + float + small + big",
            ),
            (
                "s = \"a\"; c = 'b';",
                "s = \"a\"; c = b'b';",
                "id = str id = char",
            ),
            (
                "x = true; y = false;",
                "x = true; y = false;",
                "id = 1 id = 0",
            ),
            (
                "x = (a + b) * -c - 2;",
                "x = (a + b) * -c - 2;",
                "id = id + id * - id - small",
            ),
        ];
        for (c, rust, expected) in cases {
            assert_eq!(names(c, Lang::C), expected, "C: {c}");
            assert_eq!(names(rust, Lang::Rust), expected, "Rust: {rust}");
        }
    }

    // spec: none - phase plan E0, 6.11: "punctuation that differ[s]
    // systematically between the languages [is] dropped". In Rust, `->`
    // before a closure's return type, a prefix `&&` (a reference to a
    // reference) and `~` (no Rust operator) are such punctuation, not a
    // field access, a logical and or a negation.
    #[test]
    fn rust_arrow_prefix_and_and_tilde_are_dropped() {
        assert_eq!(
            names("f = |a| -> u8 { a };", Lang::Rust),
            "id = | id | id id"
        );
        assert_eq!(names("y = &&z;", Lang::Rust), "id = id");
        assert_eq!(names("y = ~z;", Lang::Rust), "id = id");
    }

    // spec: none - phase plan E0, 6.11, the same sentence: forms that one
    // language has and the other writes differently. The expected classes
    // are written by hand from the rules at `classes`.
    #[test]
    fn forms_of_one_language_have_their_classes() {
        let c: [(&str, &str); 15] = [
            ("for (;;) { break; }", "for break"),
            (
                "for (gz_n *p = a; p; p = p->next) continue;",
                "for id = id id id = id field id continue",
            ),
            (
                "do { x = f(x); } while (x != 0);",
                "id = call id while id != 0",
            ),
            (
                "switch (c) { case 1: x = 2; break; default: x = 3; }",
                "switch id case 1 id = small break case id = small",
            ),
            ("x = a < b ? a : b;", "id = id < id if id else id"),
            (
                "x = a ? b ? 1 : 2 : 3; y: z = 1;",
                "id = id if id if 1 else small else small id id = 1",
            ),
            ("goto done; done: x = 1;", "goto id id id = 1"),
            // A parenthesised name before a statement is no cast after a
            // control keyword, and none before an operator.
            ("if (p) q = 1;", "if id id = 1"),
            ("x = (y) + 1;", "id = id + 1"),
            ("x = (y)z;", "id = id"),
            ("x = f(y)(z);", "id = call id id"),
            ("#define A(x) ((x) + 1)", "id call id id + 1"),
            ("f(a, ...);", "call id"),
            ("gz_a *a, *b; a * b;", "id id id"),
            (
                "x = -1; y = a - -b; z = a & &b; w = a * *b;",
                "id = - 1 id = id - - id id = id & id id = id * id",
            ),
        ];
        for (text, expected) in c {
            assert_eq!(names(text, Lang::C), expected, "C: {text}");
        }
        let rust: [(&str, &str); 12] = [
            ("loop { break; }", "while break"),
            ("'a: loop { continue 'a; }", "while continue"),
            (
                "match c { 1 => { x = 2; } _ => { x = 3; } }",
                "switch id 1 case id = small case id = small",
            ),
            ("for i in 0..n { s += i; }", "for id 0 range id id op= id"),
            ("for i in 0..=n {}", "for id 0 range id"),
            (
                "x = if a < b { a } else { b };",
                "id = if id < id id else id",
            ),
            ("#[allow(unused)] let x = 1; #![x] y", "id = 1 id"),
            ("let n = v.len() as usize;", "id = id field call"),
            (
                "let Pair { a: b, c } = p; let q = Pair { a: 1, c: 2 };",
                "id id id id = id id = id id 1 id small",
            ),
            (
                "if let Some(x) = y { self.z = Self::W; }",
                "if call id = id id field id = id",
            ),
            (
                "x = a::<T>::b::c; y = x as Vec<Vec<u8>> + 1;",
                "id = id id = id + 1",
            ),
            (
                "unsafe { pub static mut X: u8 = 0; } x && &&y",
                "id = 0 id && id",
            ),
        ];
        for (text, expected) in rust {
            assert_eq!(names(text, Lang::Rust), expected, "Rust: {text}");
        }
    }

    // spec: none - phase plan E0, 4.1: "renaming identifiers leaves
    // fingerprints unchanged" (6.11: "identifiers collapsed"). The classes,
    // and with them the fingerprints, of a function do not change when
    // every name in it is replaced; they change when an operator is.
    #[test]
    fn renaming_identifiers_leaves_fingerprints_unchanged() {
        let prints = |text: &str, lang| {
            let bytes: Vec<u8> = classes(&tokens(text, lang), lang)
                .iter()
                .map(|t| t.class as u8)
                .collect();
            crate::winnow::prints(&bytes)
        };
        let a = "{ int total = 0; for (i = 0; i < n; i++) { total += values[i] * weight(i, n) >> 3; } return total ^ seed; }";
        let b = "{ long acc = 0; for (k = 0; k < len; k++) { acc += table[k] * scale(k, len) >> 3; } return acc ^ salt; }";
        let c = "{ long acc = 0; for (k = 0; k < len; k++) { acc += table[k] / scale(k, len) >> 3; } return acc ^ salt; }";
        assert!(prints(a, Lang::C).len() >= 2);
        assert_eq!(prints(a, Lang::C), prints(b, Lang::C));
        assert_ne!(prints(a, Lang::C), prints(c, Lang::C));
        let r = "{ let mut sum = 0; while j < m { sum += data[j] * factor(j, m) >> 3; j += 1; } return sum ^ key; }";
        let s =
            "{ let mut t = 0; while q < z { t += w[q] * g(q, z) >> 3; q += 1; } return t ^ h; }";
        assert!(!prints(r, Lang::Rust).is_empty());
        assert_eq!(prints(r, Lang::Rust), prints(s, Lang::Rust));
    }

    // spec: none - phase plan E0, 6.11: every token keeps the line of the
    // raw token it came from, so that a finding can name a line.
    #[test]
    fn a_class_keeps_the_line_of_its_token() {
        let lines = |text, lang| -> Vec<u32> {
            classes(&tokens(text, lang), lang)
                .iter()
                .map(|t| t.line)
                .collect()
        };
        assert_eq!(lines("a\n=\n\nb++;", Lang::C), [1, 2, 4, 4, 4]);
        assert_eq!(lines("a\n=\n\nb;", Lang::Rust), [1, 2, 4]);
    }

    /// `n` copies of `piece`, joined by spaces.
    fn repeat(piece: &str, n: usize) -> String {
        vec![piece; n].join(" ")
    }

    // spec: none - phase plan E0, 6.11: "casts ... are dropped"; the rules
    // at `classes`: "`(` followed by a type word, type words, names and `*`
    // up to `)` is a cast and dropped; so is `(name *)` where no operand
    // stands before it, and `(name)` there when a name, a literal or `(`
    // follows". After a dropped cast no operand stands, so a `*` or `&`
    // that follows is a dereference or an address and dropped too.
    #[test]
    fn c_casts_are_dropped_whole() {
        let cases: [(&str, &str); 6] = [
            // One type word.
            ("x = (int)*p;", "id = id"),
            // A type word, a name and a `*`, after an index.
            ("x[0] = (struct gz *)*p;", "id index 0 = id"),
            // A name and a `*`, after an index.
            ("x[0] = (gz_item *)*p;", "id index 0 = id"),
            // `(name *)` before an address: no operand follows, the `*`
            // makes it a cast.
            ("x = (gz_t *)&y;", "id = id"),
            // `(name)` before `(`.
            ("x = (gz_fn)(y);", "id = id"),
            // `(name **)`.
            ("x = (gz_t **)*p;", "id = id"),
        ];
        for (text, expected) in cases {
            assert_eq!(names(text, Lang::C), expected, "C: {text}");
        }
    }

    // spec: none - the rules at `classes`: a cast opens with a type word;
    // `(name)` with no type word is a cast only when a name, a literal or
    // `(` follows. Before `;` it is a parenthesised operand and kept.
    #[test]
    fn a_parenthesised_name_without_a_type_word_is_no_cast() {
        assert_eq!(names("x = (y);", Lang::C), "id = id");
    }

    // spec: none - the rules at `cast`: `do` is one of the dropped words
    // but no type word, so `(do y)` opens no cast; `do` is dropped and `y`
    // is kept as a name.
    #[test]
    fn do_in_parentheses_opens_no_cast() {
        assert_eq!(names("x = (do y);", Lang::C), "id = id");
    }

    // spec: none - doc of `LOOK`: "A cast or a list of generic arguments
    // longer than this is read as expression text". A cast reaches 63
    // tokens between its parentheses (`LOOK` - 1, the look-ahead counted
    // from the token after `(`); a list of generic arguments has its `>`
    // within the 64 tokens from its `<` on, so it holds 62 tokens.
    #[test]
    fn a_cast_or_generic_list_longer_than_the_look_ahead_is_expression_text() {
        let cast = |names: usize| format!("x = (int {})y;", repeat("a", names));
        assert_eq!(names(&cast(62), Lang::C), "id = id");
        assert_eq!(
            names(&cast(63), Lang::C),
            format!("id = {} id", repeat("id", 63))
        );
        // 31 times `u8 ,` is 62 tokens; one more `u8` makes 63.
        let short = format!("x = a::<{}>::b;", repeat("u8,", 31));
        assert_eq!(names(&short, Lang::Rust), "id = id");
        let long = format!("x = a::<{} u8>::b;", repeat("u8,", 31));
        assert_eq!(
            names(&long, Lang::Rust),
            format!("id = < {} < id", repeat("id", 32))
        );
    }

    // spec: none - the rules at `classes`, for C: "type and storage words
    // are dropped, with the tag after `struct`, `union` and `enum`"; "At
    // the beginning of a statement, `name` before `name` (with any `*`
    // between) and then `=` ... is the type of a declaration and dropped";
    // `true` is 1, an operand; "`*` and `&` after an operand are operators;
    // elsewhere they are a dereference, an address or part of a type".
    #[test]
    fn c_words_keep_the_statement_and_operand_state() {
        let cases: [(&str, &str); 6] = [
            // Two `*` between the type and the name.
            ("gz_a **p = q;", "id = id"),
            // `true` is an operand, so `*` after it multiplies.
            ("x = true * 2;", "id = 1 * small"),
            // The tag of a definition goes with `struct`.
            ("struct point { int a; };", "id"),
            // A storage word keeps the beginning of the statement.
            ("static gz_t x = 0;", "id = 0"),
            ("const gz_t *p = q;", "id = id"),
            // A parameter declaration of K&R C: after a type word stands
            // no operand, so its `*` is part of the type.
            ("f(a) char *a;", "call id id"),
        ];
        for (text, expected) in cases {
            assert_eq!(names(text, Lang::C), expected, "C: {text}");
        }
    }

    // spec: none - the rules at `classes`, for C: "`[` after an operand
    // ... is an index"; "`)` that closes the condition of `if` ... is no
    // operand" (a `)` that closes another group is); "At the beginning of
    // a statement" a declaration's type is dropped, and a brace begins a
    // statement; "`?` is `if`; the `:` that answers it is `else`; any
    // other `:` is dropped"; "`++` and `--` are a compound assignment of
    // 1" and leave the operand before them in place.
    #[test]
    fn c_punctuation_keeps_groups_statements_and_conditionals() {
        let cases: [(&str, &str); 7] = [
            // The condition's `)` is no operand; the call's `)` within it
            // is.
            ("if (f(a)) *p = 1;", "if call id id = 1"),
            // A designated initialiser: `[` after no operand.
            ("x = { [2] = 1 };", "id = small = 1"),
            // A brace begins a statement.
            ("{ gz_t y = 2; }", "id = small"),
            ("if (a) { b = 1; } gz_t y = 2;", "if id id = 1 id = small"),
            // A `?` that a `;` cuts off answers no later `:`.
            ("x = a ? b; l: y = 1;", "id = id if id id id = 1"),
            // A `:` answers one `?` only, also where no `;` follows.
            (
                "#define M(a) (a ? 1 : 2)\nl: x = 1;",
                "id call id id if 1 else small id id = 1",
            ),
            // `i++` is still an operand.
            ("x = i++ * 2;", "id = id op= 1 * small"),
        ];
        for (text, expected) in cases {
            assert_eq!(names(text, Lang::C), expected, "C: {text}");
        }
    }

    // spec: none - the rules at `classes`: "`true` is 1"; "`*` and `&`
    // after an operand are operators; elsewhere they are a dereference, an
    // address or part of a type, and dropped"; for Rust, the words that
    // declare or bind are dropped (and are no operand), `as` with the type
    // after it is dropped (what stands before stays an operand), and so is
    // "the signature of a nested `fn`" up to its body.
    #[test]
    fn rust_words_set_the_operand_state() {
        let cases: [(&str, &str); 6] = [
            // `in` is no operand, so `&` after it is a reference.
            ("for x in &v {}", "for id id"),
            ("x = true & y;", "id = 1 & id"),
            ("x = y as u8 * 2;", "id = id * small"),
            // The `:` of a label after a `const fn` opens no type.
            ("const fn f() {} 'a: loop { break 'a; }", "while break"),
            // The body of the nested function is read.
            ("fn g(a) { x = 1; } y = 2;", "id = 1 id = small"),
            // The bracket of a macro counts in the depth.
            ("{ let m!(a): u8 = 1; }", "call id = 1"),
        ];
        for (text, expected) in cases {
            assert_eq!(names(text, Lang::Rust), expected, "Rust: {text}");
        }
    }

    // spec: none - the rules at `classes`, for Rust: "the segments of a
    // path but the last with their generic arguments" are dropped; doc of
    // `angle_end`: the `>` "that closes the `<`", found "before a brace or
    // a `;`", with `<<` and `>>` counting twice.
    #[test]
    fn rust_paths_drop_their_generic_arguments() {
        let cases: [(&str, &str); 5] = [
            // A `>` after a path without generic arguments is an operator.
            ("x = a::b > c;", "id = id < id"),
            // The last segment keeps its place, its arguments are dropped.
            ("x = a::<T> + 1;", "id = id + 1"),
            // Nested arguments.
            ("x = HashMap::<Vec<u8>, u8>::new();", "id = call"),
            // `<<` opens two.
            ("x = a::<Vec<<T as Tr>::X>, u8>::new();", "id = call"),
            // No `>` before the `;`: the `<` is an operator.
            ("x = a::<b; y > z;", "id = < id id < id"),
        ];
        for (text, expected) in cases {
            assert_eq!(names(text, Lang::Rust), expected, "Rust: {text}");
        }
    }

    // spec: none - the rules at `classes`, for Rust: "`as` with the type
    // after it" is dropped; doc of `skip_type`: "pointers and references,
    // then a bracketed type, or a path with generic arguments".
    #[test]
    fn rust_cast_types_are_passed_over() {
        let cases: [(&str, &str); 3] = [
            ("x = y as &Vec<u8> + 1;", "id = id + 1"),
            ("x = p as *const [[u8; 2]; 3];", "id = id"),
            ("x = y as core::ffi::c_int + 1;", "id = id + 1"),
        ];
        for (text, expected) in cases {
            assert_eq!(names(text, Lang::Rust), expected, "Rust: {text}");
        }
    }

    // spec: none - the rules at `classes`, for Rust: the generic arguments
    // of a path are dropped; the lexer reads the longest punctuator, so
    // when the first argument is a qualified path (`<T as Tr>::X`) the `<`
    // that opens the arguments and the `<` of the qualified path are one
    // `<<` token. Defect found while the mutants of A18 were answered.
    #[test]
    fn generic_arguments_that_open_with_a_qualified_path_are_dropped() {
        let cases: [(&str, &str); 3] = [
            ("x = a::<<T as Tr>::X>::new();", "id = call"),
            ("x = a::<<T as Tr>::X, u8>(y);", "id = call id"),
            ("x = y as Vec<<T as Tr>::X> + 1;", "id = id + 1"),
        ];
        for (text, expected) in cases {
            assert_eq!(names(text, Lang::Rust), expected, "Rust: {text}");
        }
    }

    // spec: none - the rules at `classes`, for Rust: "the type after the
    // `:` of `let`, `const` and `static`" is dropped; doc of
    // `skip_annotation`: "from after its `:` to the `=` or `;` that ends
    // it, or to a brace"; an `=` or `;` inside brackets ends nothing.
    #[test]
    fn rust_declaration_types_are_passed_over() {
        let cases: [(&str, &str); 5] = [
            ("let a: [u8; 4] = b;", "id = id"),
            ("let a: [[u8; 2]; 3] = b;", "id = id"),
            // `<<` opens two, so the `=` of the binding is inside.
            ("let a: Tr<<T as U>::X, Item = u8> = b;", "id = id"),
            // `>>` closes two, so one stays open around the `=`.
            ("let a: A<B<C<D>>, E = u8> = b;", "id = id"),
            // A brace ends the type.
            ("let a: u8 { b = 1; }", "id id = 1"),
        ];
        for (text, expected) in cases {
            assert_eq!(names(text, Lang::Rust), expected, "Rust: {text}");
        }
    }

    // spec: none - doc of `Reader::depth` ("how many brackets are open")
    // and `Reader::annotate` ("the depth at which a `:` opens the type of a
    // declaration"): only a `:` at the depth of its `let`, before the `=`
    // or `;` that ends the `let`, opens a type; a stray closing bracket
    // leaves the depth at 0. The rules at `classes`: attributes and `?`
    // are dropped, and leave the operand before them in place.
    #[test]
    fn rust_brackets_and_declarations_track_the_depth() {
        let cases: [(&str, &str); 11] = [
            // A stray `)` leaves the depth at 0, where the `let` stands.
            ("let x ) : u8 = 1;", "id = 1"),
            // Patterns in brackets of each kind before the `:`.
            ("let (a, b): (u8, u8) = c;", "id id = id"),
            ("{ let (a, b): (u8, u8) = c; }", "id id = id"),
            ("{ let [a, b]: [u8; 2] = c; }", "id id = id"),
            ("{ let S { a, b }: S = c; }", "id id id = id"),
            // After the `;` or the `=` of a `let`, the `:` of a label opens
            // no type.
            ("let x; 'a: loop { break; }", "id while break"),
            ("let x = 'a: loop { break 'a 1; };", "id = while break 1"),
            ("x = a #[cfg(b)] * c;", "id = id * id"),
            // The `]` that closes an attribute is passed over with it.
            ("#[cfg(b)] *x = 1;", "id = 1"),
            ("x = f()?[0];", "id = call index 0"),
            ("x = a? * b;", "id = id * id"),
        ];
        for (text, expected) in cases {
            assert_eq!(names(text, Lang::Rust), expected, "Rust: {text}");
        }
    }

    fn bodies(text: &str, lang: Lang) -> Vec<String> {
        let raw = tokens(text, lang);
        functions(text, &raw, lang)
            .into_iter()
            .map(|range| {
                let texts: Vec<&str> = raw[range].iter().map(|t| t.text).collect();
                texts.join(" ")
            })
            .collect()
    }

    // spec: none - phase plan E0, 6.11: "per function, winnow the k-gram
    // hashes". A function of C is a brace group that follows a `)` and
    // stands in no other function; what stands in a structure, an
    // initialiser, a namespace or a class of C++ is found at any depth.
    #[test]
    fn c_functions_are_the_brace_groups_after_a_parenthesis() {
        let text = "struct s { int a; };\nint t[] = { 1, 2 };\nint f(int a) { if (a) { return 1; } return 0; }\n\
                    namespace n { class c { void g() /* c */ { x(); } }; }\nvoid h(void)\n{\n}\nint k(";
        assert_eq!(
            bodies(text, Lang::C),
            [
                "{ if ( a ) { return 1 ; } return 0 ; }",
                "{ x ( ) ; }",
                "{ }"
            ]
        );
        // A body without its end runs to the end of the text; a stray
        // closing brace is passed over.
        assert_eq!(bodies("} f() { a; { b;", Lang::C), ["{ a ; { b ;"]);
        assert_eq!(bodies("", Lang::C), [] as [&str; 0]);
    }

    // spec: none - phase plan E0, 6.11 and 2.2 (`rustlex::items`):
    // functions of Rust are those `items` finds with a body, nested ones
    // too; a text whose brackets do not match is one function as a whole,
    // so that it is still scanned.
    #[test]
    fn rust_functions_are_those_with_a_body() {
        let text =
            "fn a() { b(); }\ntrait T { fn d(); fn e() -> u8 { 1 } }\nfn o() { fn i() { 2 } }";
        assert_eq!(
            bodies(text, Lang::Rust),
            ["{ b ( ) ; }", "{ 1 }", "{ fn i ( ) { 2 } }", "{ 2 }"]
        );
        assert_eq!(bodies("fn a() { ( }", Lang::Rust), ["fn a ( ) { ( }"]);
        assert_eq!(bodies("", Lang::Rust), [] as [&str; 0]);
    }
}
