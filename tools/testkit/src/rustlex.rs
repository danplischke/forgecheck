//! A token-level reader of Rust source text, for the project's own tools:
//! the tag scanner of `spec-coverage`, the confinement lint, the mutation
//! supplement and `provenance-scan`. Phase plan E0, 2.2: "`tokens(&str)` with
//! byte spans; `use_paths`; `items` (functions with their attributes and
//! bodies by brace matching)", and 6.2: "the Rust lexer is token-level ...
//! (limit: code produced by macros is invisible to it)".
//!
//! Source: The Rust Reference as shipped with the pinned toolchain 1.100.1
//! (`share/doc/rust/html/reference/`), chapters "Input format", "Shebang",
//! "Whitespace", "Comments", "Identifiers", "Tokens" and "Use declarations".
//! Rule names such as `[lex.token.life.syntax]` in the comments are the
//! Reference's own. Nothing here is taken from an existing lexer.
//!
//! # What the tokeniser does
//!
//! [`tokens`] is total: every `&str` gives tokens whose spans tile the text,
//! in order, without gaps or overlaps. What the Reference's grammar does not
//! accept becomes a token of kind [`TokenKind::Invalid`]; nothing panics, and
//! the work is linear in the length of the text. Nothing recurses: nested
//! block comments are counted, and [`use_paths`] and [`items`] keep their
//! open delimiters on a heap-allocated stack.
//!
//! The edition is 2024, the workspace's: C strings and raw lifetimes are
//! tokens, and reserved prefixes and reserved guards are errors.
//!
//! # Where it differs from the Reference, on purpose
//!
//! - **Identifiers without Unicode tables.** The Reference defines
//!   identifiers by `XID_Start` and `XID_Continue` `[ident.syntax]`; the
//!   standard library has neither, and a table would be a data set to
//!   maintain. ASCII is exact. A character outside ASCII counts as an
//!   identifier character, at the start and inside alike, unless it is
//!   whitespace by `[whitespace.syntax]` or by `char::is_whitespace`, a
//!   control character, U+200C or U+200D (which `[ident.zero-width-chars]`
//!   forbids), or U+FEFF. Every token outside ASCII in a program that
//!   compiles is an identifier, a comment or a literal, so on such a program
//!   the result is exact; on text that does not compile, a symbol such as an
//!   emoji is read as an identifier where rustc reports an error.
//! - **Content of literals is not checked**, only where they end: escapes,
//!   a carriage return inside a string or doc comment, a character outside
//!   ASCII in a byte string and NUL in a C string all pass.
//! - **A reserved prefix or guard** (`[lex.token.reserved-prefix]`,
//!   `[lex.token.reserved-guards]`) is reported on the prefix alone: `a#b` is
//!   an invalid `a`, then `#`, then `b`, and `#"x"#` is an invalid `#`, a
//!   string and `#`. The quote that follows the prefix therefore still opens
//!   a literal, as it did before the 2021 edition, and one mistake does not
//!   turn the rest of the file inside out.
//! - **More than 255 `#`** around a raw string `[lex.token.literal.str-raw]`
//!   gives one invalid token for the whole literal.
//! - **A lone `_` after a literal** is not taken as the start of a suffix
//!   (`SUFFIX` in `[lex.token.literal.suffix.syntax]` makes `"a"_` an error);
//!   it becomes an identifier token of its own.
//! - Line comments, and the shebang line, end before their line break.
//!
//! # Known limits
//!
//! - `x.0.1` gives the float `0.1`, as the grammar says; the compiler splits
//!   it in its parser, which this module does not have.
//! - Keywords are identifiers; compare the text.
//! - Whatever a macro produces is not in the text and is not seen. What is
//!   written inside a macro invocation or definition is seen as tokens, so a
//!   `fn` or a `use` there is found like any other.

use std::fmt;

/// A range of bytes in the text that was read: `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// The offset of the first byte.
    pub start: usize,
    /// The offset after the last byte.
    pub end: usize,
}

impl Span {
    /// The part of `text` the span covers, or `None` when `text` is not the
    /// text the span was made from (out of range, or not on a character
    /// boundary).
    pub fn text<'a>(&self, text: &'a str) -> Option<&'a str> {
        text.get(self.start..self.end)
    }
}

/// The kinds of literal, by the Reference's token names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Literal {
    /// `'a'`: `CHAR_LITERAL`.
    Char,
    /// `b'a'`: `BYTE_LITERAL`.
    Byte,
    /// `"a"`: `STRING_LITERAL`.
    Str,
    /// `b"a"`: `BYTE_STRING_LITERAL`.
    ByteStr,
    /// `c"a"`: `C_STRING_LITERAL`.
    CStr,
    /// `r#"a"#`: `RAW_STRING_LITERAL`.
    RawStr,
    /// `br#"a"#`: `RAW_BYTE_STRING_LITERAL`.
    RawByteStr,
    /// `cr#"a"#`: `RAW_C_STRING_LITERAL`.
    RawCStr,
    /// `1`, `0xff`, `1u8`, `1f32`: `INTEGER_LITERAL`.
    Integer,
    /// `1.0`, `1.`, `1e5`: `FLOAT_LITERAL`.
    Float,
}

/// Why a piece of text is not a token of the Reference's grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexError {
    /// A block comment whose `*/` is missing; the token runs to the end.
    UnterminatedBlockComment,
    /// A string of any kind whose closing quote is missing; the token runs
    /// to the end.
    UnterminatedString,
    /// A single quote (or `b'`) that opens neither a character literal nor a
    /// lifetime, or an escape that no quote closes.
    UnterminatedChar,
    /// A lifetime directly followed by a quote, such as `'ab'`.
    MalformedChar,
    /// A number the Reference calls invalid: `0b`, `0b12`, `0x8.0`, `2e`.
    InvalidNumber,
    /// A raw string with more than 255 `#` on each side.
    TooManyHashes,
    /// An identifier or lifetime directly followed by `#`, `"` or `'` that is
    /// not one of the literal prefixes. The token is the prefix.
    ReservedPrefix,
    /// `r#_`, `r#crate`, `r#self`, `r#Self`, `r#super`, also as lifetimes.
    ReservedRawIdentifier,
    /// Two or more `#` in a row, or `#` directly before a string. The token
    /// is the run of `#`.
    ReservedGuard,
    /// A character that begins no token.
    UnknownChar,
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            LexError::UnterminatedBlockComment => "block comment without `*/`",
            LexError::UnterminatedString => "string without closing quote",
            LexError::UnterminatedChar => "quote that opens neither a character nor a lifetime",
            LexError::MalformedChar => "lifetime directly followed by a quote",
            LexError::InvalidNumber => "invalid number",
            LexError::TooManyHashes => "raw string with more than 255 `#`",
            LexError::ReservedPrefix => "reserved prefix",
            LexError::ReservedRawIdentifier => "reserved raw identifier",
            LexError::ReservedGuard => "reserved guard",
            LexError::UnknownChar => "character that begins no token",
        })
    }
}

/// What a token is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// A run of whitespace characters `[whitespace.syntax]`.
    Whitespace,
    /// U+FEFF as the first character `[input.byte-order-mark]`.
    ByteOrderMark,
    /// A shebang line, without its line break `[shebang.syntax]`.
    Shebang,
    /// `// ...`, without the line break.
    LineComment,
    /// `/* ... */`, nested ones included.
    BlockComment,
    /// `/// ...`: `OUTER_LINE_DOC`.
    OuterLineDoc,
    /// `//! ...`: `INNER_LINE_DOC`.
    InnerLineDoc,
    /// `/** ... */`: `OUTER_BLOCK_DOC`.
    OuterBlockDoc,
    /// `/*! ... */`: `INNER_BLOCK_DOC`.
    InnerBlockDoc,
    /// An identifier or keyword, `_` included: `IDENTIFIER_OR_KEYWORD`.
    Ident,
    /// `r#name`: `RAW_IDENTIFIER`.
    RawIdent,
    /// `'name` or `'r#name`: `LIFETIME_TOKEN`.
    Lifetime,
    /// A literal, with its suffix if it has one.
    Literal(Literal),
    /// One entry of `PUNCTUATION` `[lex.token.punct.syntax]`, the longest
    /// that matches; brackets are punctuation too.
    Punct,
    /// Text that is no token.
    Invalid(LexError),
}

impl TokenKind {
    /// Whether the token is one the grammar of items and expressions never
    /// sees: whitespace, the byte order mark, a shebang line, or a comment
    /// that is not a doc comment.
    pub fn is_trivia(&self) -> bool {
        matches!(
            self,
            TokenKind::Whitespace
                | TokenKind::ByteOrderMark
                | TokenKind::Shebang
                | TokenKind::LineComment
                | TokenKind::BlockComment
        )
    }
}

/// A token: what it is and where it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// What the token is.
    pub kind: TokenKind,
    /// The bytes it covers.
    pub span: Span,
}

/// The tokens of `text`, in order. Their spans tile `text`: the first begins
/// at 0, each begins where the one before ends, the last ends at
/// `text.len()`, and none is empty.
pub fn tokens(text: &str) -> Vec<Token> {
    let mut cursor = Cursor { text, pos: 0 };
    let mut found = Vec::new();
    let mut push = |kind, start, end| {
        found.push(Token {
            kind,
            span: Span { start, end },
        });
    };
    // [input.byte-order-mark], then [input.shebang.removal].
    if cursor.eat('\u{feff}') {
        push(TokenKind::ByteOrderMark, 0, cursor.pos);
    }
    let start = cursor.pos;
    if cursor.shebang() {
        push(TokenKind::Shebang, start, cursor.pos);
    }
    while let Some(first) = cursor.peek() {
        let start = cursor.pos;
        let kind = cursor.token(first);
        push(kind, start, cursor.pos);
    }
    found
}

/// The characters of `WHITESPACE` in `[whitespace.syntax]`.
fn is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{b}'
            | '\u{c}'
            | '\r'
            | ' '
            | '\u{85}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

/// Whether `c` may begin an identifier: `_`, an ASCII letter, or a character
/// outside ASCII that the rule in the module documentation admits.
fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic() || is_ident_outside_ascii(c)
}

/// Whether `c` may continue an identifier.
fn is_ident_continue(c: char) -> bool {
    is_ident_start(c) || c.is_ascii_digit()
}

/// The module's stand-in for `XID_Start` and `XID_Continue` outside ASCII.
fn is_ident_outside_ascii(c: char) -> bool {
    !c.is_ascii()
        && !is_whitespace(c)
        && !c.is_whitespace()
        && !c.is_control()
        && !matches!(c, '\u{200c}' | '\u{200d}' | '\u{feff}')
}

/// `PUNCTUATION` of `[lex.token.punct.syntax]`, in the Reference's order,
/// which puts a longer entry before each of its prefixes.
const PUNCTUATION: [&str; 52] = [
    "...", "..=", "<<=", ">>=", "!=", "%=", "&&", "&=", "*=", "+=", "-=", "->", "..", "/=", "::",
    "<-", "<<", "<=", "==", "=>", ">=", ">>", "^=", "|=", "||", "!", "#", "$", "%", "&", "(", ")",
    "*", "+", ",", "-", ".", "/", ":", ";", "<", "=", ">", "?", "@", "[", "]", "^", "{", "|", "}",
    "~",
];

/// A raw string may have at most this many `#` on each side
/// `[lex.token.literal.str-raw.syntax]`.
const MAX_RAW_HASHES: usize = 255;

/// A position in the text. Every method leaves `pos` on a character
/// boundary, and none moves it backwards.
struct Cursor<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> Cursor<'a> {
    /// The text from the position on. The position is a character boundary
    /// inside the text, here and in `since`, so the fallback is never taken.
    fn rest(&self) -> &'a str {
        self.text.get(self.pos..).unwrap_or("")
    }

    /// The text from `start` to the position.
    fn since(&self, start: usize) -> &'a str {
        self.text.get(start..self.pos).unwrap_or("")
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    /// The character `n` characters after the next one.
    fn peek_nth(&self, n: usize) -> Option<char> {
        self.rest().chars().nth(n)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        if found {
            self.pos += c.len_utf8();
        }
        found
    }

    fn eat_str(&mut self, s: &str) -> bool {
        let found = self.rest().starts_with(s);
        if found {
            self.pos += s.len();
        }
        found
    }

    fn eat_while(&mut self, accept: impl Fn(char) -> bool) {
        while self.peek().is_some_and(&accept) {
            self.bump();
        }
    }

    /// Moves to the end of the line: before LF, or before CR LF, which
    /// `[input.crlf]` makes one line break, or to the end of the text.
    fn eat_line(&mut self) {
        let rest = self.rest();
        match rest.find('\n') {
            Some(feed) => {
                let line = rest.get(..feed).unwrap_or("");
                self.pos += line.strip_suffix('\r').unwrap_or(line).len();
            }
            None => self.pos += rest.len(),
        }
    }

    /// One token that begins with `first`, the character at the position.
    fn token(&mut self, first: char) -> TokenKind {
        let rest = self.rest();
        if is_whitespace(first) {
            self.eat_while(is_whitespace);
            TokenKind::Whitespace
        } else if rest.starts_with("//") {
            self.line_comment()
        } else if rest.starts_with("/*") {
            self.block_comment()
        } else if first == '\'' {
            self.bump();
            self.quoted(false)
        } else if first == '"' {
            self.string(Literal::Str)
        } else if first.is_ascii_digit() {
            self.number()
        } else if is_ident_start(first) {
            self.word()
        } else if first == '#' {
            self.pounds()
        } else if let Some(punctuation) = PUNCTUATION.iter().find(|p| rest.starts_with(**p)) {
            self.pos += punctuation.len();
            TokenKind::Punct
        } else {
            self.bump();
            TokenKind::Invalid(LexError::UnknownChar)
        }
    }

    /// `[shebang.syntax]`: `#!` at the position, unless what follows, after
    /// whitespace and comments that are not doc comments, is `[`.
    fn shebang(&mut self) -> bool {
        if !self.rest().starts_with("#!") {
            return false;
        }
        let mut probe = Cursor {
            text: self.text,
            pos: self.pos + 2,
        };
        loop {
            let before = probe.pos;
            let skipped = if probe.rest().starts_with("//") {
                probe.line_comment() == TokenKind::LineComment
            } else if probe.rest().starts_with("/*") {
                probe.block_comment() == TokenKind::BlockComment
            } else {
                probe.eat_while(is_whitespace);
                probe.pos > before
            };
            if !skipped {
                probe.pos = before;
                break;
            }
        }
        if probe.peek() == Some('[') {
            return false;
        }
        self.eat_line();
        true
    }

    /// `[comments.syntax]`, the line forms; the position is at `//`.
    fn line_comment(&mut self) -> TokenKind {
        let rest = self.rest();
        let kind = if rest.starts_with("///") && !rest.starts_with("////") {
            TokenKind::OuterLineDoc
        } else if rest.starts_with("//!") {
            TokenKind::InnerLineDoc
        } else {
            TokenKind::LineComment
        };
        self.eat_line();
        kind
    }

    /// `[comments.syntax]`, the block forms; the position is at `/*`. The
    /// nesting is counted, not recursed into.
    fn block_comment(&mut self) -> TokenKind {
        let rest = self.rest();
        let kind = if rest.starts_with("/*!") {
            TokenKind::InnerBlockDoc
        } else if rest.starts_with("/**") && !rest.starts_with("/***") && !rest.starts_with("/**/")
        {
            TokenKind::OuterBlockDoc
        } else {
            TokenKind::BlockComment
        };
        self.pos += 2;
        let mut depth = 1_usize;
        while depth > 0 {
            if self.eat_str("/*") {
                depth += 1;
            } else if self.eat_str("*/") {
                depth -= 1;
            } else if self.bump().is_none() {
                return TokenKind::Invalid(LexError::UnterminatedBlockComment);
            }
        }
        kind
    }

    /// `IDENTIFIER_OR_KEYWORD` at the position; returns its text.
    fn identifier(&mut self) -> &'a str {
        let start = self.pos;
        self.eat_while(is_ident_continue);
        self.since(start)
    }

    /// `SUFFIX?` of `[lex.token.literal.suffix.syntax]`. A lone `_` is left
    /// alone (module documentation).
    fn suffix(&mut self) {
        let lone_underscore =
            self.peek() == Some('_') && !self.peek_nth(1).is_some_and(is_ident_continue);
        if !lone_underscore && self.peek().is_some_and(is_ident_start) {
            self.eat_while(is_ident_continue);
        }
    }

    /// What begins with an identifier: the identifier itself, a raw
    /// identifier, a literal with a prefix, or a reserved prefix
    /// `[lex.token.reserved-prefix.syntax]`.
    fn word(&mut self) -> TokenKind {
        let word = self.identifier();
        let next = self.peek();
        let raw = match word {
            "r" => Some(Literal::RawStr),
            "br" => Some(Literal::RawByteStr),
            "cr" => Some(Literal::RawCStr),
            _ => None,
        };
        match (word, raw, next) {
            (_, Some(kind), Some('"' | '#')) => {
                let hashes = self.rest().chars().take_while(|c| *c == '#').count();
                let after = self.peek_nth(hashes);
                if after == Some('"') {
                    self.raw_string(kind, hashes)
                } else if word == "r" && hashes == 1 && after.is_some_and(is_ident_start) {
                    self.bump();
                    self.raw_identifier()
                } else {
                    TokenKind::Ident
                }
            }
            ("b", _, Some('"')) => self.string(Literal::ByteStr),
            ("c", _, Some('"')) => self.string(Literal::CStr),
            ("b", _, Some('\'')) => {
                self.bump();
                self.quoted(true)
            }
            (_, _, Some('"' | '\'' | '#')) => TokenKind::Invalid(LexError::ReservedPrefix),
            _ => TokenKind::Ident,
        }
    }

    /// The identifier after `r#`: `RAW_IDENTIFIER`, or
    /// `RESERVED_RAW_IDENTIFIER` `[ident.syntax]`. Returns the kind for an
    /// identifier; the caller turns it into a lifetime where it is one.
    fn raw_identifier(&mut self) -> TokenKind {
        match self.identifier() {
            "_" | "crate" | "self" | "Self" | "super" => {
                TokenKind::Invalid(LexError::ReservedRawIdentifier)
            }
            _ => TokenKind::RawIdent,
        }
    }

    /// A string with escapes; the position is at the opening quote.
    /// `[lex.token.literal.str.syntax]`: a backslash takes the next character
    /// with it, whatever it is; the first quote not taken so ends the string.
    fn string(&mut self, kind: Literal) -> TokenKind {
        self.bump();
        loop {
            match self.bump() {
                Some('"') => break,
                Some('\\') => {
                    self.bump();
                }
                Some(_) => {}
                None => return TokenKind::Invalid(LexError::UnterminatedString),
            }
        }
        self.suffix();
        TokenKind::Literal(kind)
    }

    /// A raw string; the position is at the first `#` or at the quote.
    /// `[lex.token.literal.str-raw.body]`: it ends at a quote followed by
    /// `hashes` `#`. Each quote is found once and at most `hashes` bytes are
    /// looked at after it, none of them a quote, so the scan is linear.
    fn raw_string(&mut self, kind: Literal, hashes: usize) -> TokenKind {
        self.pos += hashes + 1;
        loop {
            let rest = self.rest();
            let Some(quote) = rest.find('"') else {
                self.pos += rest.len();
                return TokenKind::Invalid(LexError::UnterminatedString);
            };
            self.pos += quote + 1;
            let closing = self
                .rest()
                .bytes()
                .take(hashes)
                .take_while(|byte| *byte == b'#')
                .count();
            if closing == hashes {
                self.pos += hashes;
                break;
            }
        }
        if hashes > MAX_RAW_HASHES {
            return TokenKind::Invalid(LexError::TooManyHashes);
        }
        self.suffix();
        TokenKind::Literal(kind)
    }

    /// What a single quote opens; the position is after it. For `b'` (`byte`)
    /// only a literal is possible. `[lex.token.literal.char.syntax]`,
    /// `[lex.token.byte.syntax]`, `[lex.token.life.syntax]`.
    fn quoted(&mut self, byte: bool) -> TokenKind {
        let literal = TokenKind::Literal(if byte { Literal::Byte } else { Literal::Char });
        match (self.peek(), self.peek_nth(1)) {
            // An escape: the backslash, the character it takes, then at most
            // what `\x41` and `\u{10_FFFF}` need, then the closing quote.
            (Some('\\'), _) => {
                self.bump();
                self.bump();
                self.eat_while(|c| c.is_ascii_alphanumeric() || matches!(c, '{' | '}' | '_'));
                if !self.eat('\'') {
                    return TokenKind::Invalid(LexError::UnterminatedChar);
                }
                self.suffix();
                literal
            }
            // One character, then the closing quote.
            (Some(c), Some('\'')) if !matches!(c, '\'' | '\n' | '\r' | '\t') => {
                self.bump();
                self.bump();
                self.suffix();
                literal
            }
            (Some(c), _) if !byte && is_ident_start(c) => self.lifetime(),
            _ => TokenKind::Invalid(LexError::UnterminatedChar),
        }
    }

    /// A lifetime; the position is after the quote, at an identifier.
    fn lifetime(&mut self) -> TokenKind {
        let name = self.identifier();
        let mut kind = TokenKind::Lifetime;
        // RAW_LIFETIME: `'r#` and an identifier.
        if name == "r" && self.peek() == Some('#') && self.peek_nth(1).is_some_and(is_ident_start) {
            self.bump();
            if self.raw_identifier() != TokenKind::RawIdent {
                kind = TokenKind::Invalid(LexError::ReservedRawIdentifier);
            }
        }
        if self.eat('\'') {
            // "!'" fails, and a character literal holds one character.
            TokenKind::Invalid(LexError::MalformedChar)
        } else if name != "r" && self.peek() == Some('#') {
            // RESERVED_TOKEN_LIFETIME. (A raw lifetime has the name `r`.)
            TokenKind::Invalid(LexError::ReservedPrefix)
        } else {
            kind
        }
    }

    /// A number; the position is at its first digit.
    /// `[lex.token.literal.int.syntax]`, `[lex.token.literal.float.syntax]`.
    fn number(&mut self) -> TokenKind {
        let radix = if self.eat_str("0b") {
            2
        } else if self.eat_str("0o") {
            8
        } else if self.eat_str("0x") {
            16
        } else {
            return self.decimal();
        };
        // "0b ^ _* BIN_DIGIT ( BIN_DIGIT | _ )* ![e E 2-9]" and its like:
        // after the prefix nothing can be taken back.
        let mut digits = 0_usize;
        while let Some(c) = self.peek() {
            if c.is_digit(radix) {
                // mutant-equivalent: `digits` is only compared with 0, and adding 2 instead of
                // 1 leaves it non-zero exactly when it was
                digits += 1;
            } else if c != '_' {
                break;
            }
            self.bump();
        }
        let mut invalid = digits == 0
            // mutant-equivalent: the check after the digits cannot fire for radix 16: the loop
            // stopped at a character that is neither `_` nor a hex digit, and every ascii digit
            // and `e`/`E` is a hex digit, so making the check apply to 16 changes nothing
            || (radix != 16
                && self
                    .peek()
                    .is_some_and(|c| c.is_ascii_digit() || matches!(c, 'e' | 'E')));
        if !invalid && self.reserved_float() {
            self.bump();
            invalid = true;
        }
        if invalid {
            return self.invalid_number();
        }
        self.suffix();
        TokenKind::Literal(Literal::Integer)
    }

    /// `RESERVED_FLOAT`: "`.` !( `.` | `_` | XID_Start )" at the position.
    fn reserved_float(&self) -> bool {
        self.peek() == Some('.')
            && !self
                .peek_nth(1)
                .is_some_and(|c| c == '.' || is_ident_start(c))
    }

    /// The rest of a number that cannot be one: the Reference rejects the
    /// whole, "rather than splitting them into separate tokens".
    fn invalid_number(&mut self) -> TokenKind {
        self.eat_while(is_ident_continue);
        TokenKind::Invalid(LexError::InvalidNumber)
    }

    /// A decimal integer or a float; the position is at the first digit.
    fn decimal(&mut self) -> TokenKind {
        let digits = |c: char| c.is_ascii_digit() || c == '_';
        self.eat_while(digits);
        let mut kind = Literal::Integer;
        if self.peek() == Some('.') {
            if self.peek_nth(1).is_some_and(|c| c.is_ascii_digit()) {
                // "DEC_LITERAL . DEC_LITERAL"
                self.bump();
                self.eat_while(digits);
                kind = Literal::Float;
            } else if self.reserved_float() {
                // "DEC_LITERAL . !( . | _ | XID_Start )": no suffix.
                self.bump();
                return TokenKind::Literal(Literal::Float);
            }
        }
        // FLOAT_EXPONENT: "( e | E ) ^ ( + | - )? _* DEC_DIGIT ( DEC_DIGIT |
        // _ )*"; after the letter nothing can be taken back.
        if self.eat('e') || self.eat('E') {
            if !self.eat('+') {
                self.eat('-');
            }
            self.eat_while(|c| c == '_');
            if !self.peek().is_some_and(|c| c.is_ascii_digit()) {
                return self.invalid_number();
            }
            self.eat_while(digits);
            kind = Literal::Float;
        }
        self.suffix();
        TokenKind::Literal(kind)
    }

    /// A run of `#`: punctuation when it is one `#` that no string follows,
    /// else a reserved guard `[lex.token.reserved-guards.syntax]`.
    fn pounds(&mut self) -> TokenKind {
        let start = self.pos;
        self.eat_while(|c| c == '#');
        if self.pos - start > 1 || self.peek() == Some('"') {
            TokenKind::Invalid(LexError::ReservedGuard)
        } else {
            TokenKind::Punct
        }
    }
}

/// One path that a `use` declaration brings in, with the groups of the
/// declaration multiplied out: `use a::{b, c::*};` gives `a::b` and `a::*`
/// under `a::c`, each as a `UsePath` of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsePath<'a> {
    /// Whether the path begins with `::`.
    pub global: bool,
    /// The segments, as written: `crate`, `super`, `self` in first position,
    /// `r#try` and a macro's `$crate` are kept as they stand. A `self` that
    /// ends a path of several segments is left out, since it names the
    /// segment before it `[items.use.self]`.
    pub segments: Vec<&'a str>,
    /// Whether the path ends in `::*` (or is `*` alone).
    pub glob: bool,
    /// The name after `as`, `_` included.
    pub alias: Option<&'a str>,
    /// The declaration the path comes from, from `use` to its `;`.
    pub decl: Span,
    /// The last name of the path as written (`self`, where that was left out
    /// of `segments`), or the `*`, through the alias where there is one.
    pub leaf: Span,
}

/// Why a `use` declaration could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UseErrorKind {
    /// A token stands where `UseTree` of `[items.use.syntax]` allows none.
    UnexpectedToken,
    /// The text ends inside the declaration.
    UnexpectedEnd,
    /// A path has more than [`MAX_USE_SEGMENTS`] segments.
    PathTooLong,
}

/// A `use` declaration that could not be read, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UseError {
    /// What is wrong.
    pub kind: UseErrorKind,
    /// The offending token; for [`UseErrorKind::UnexpectedEnd`] the `use`
    /// that opens the declaration.
    pub span: Span,
}

impl fmt::Display for UseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.kind {
            UseErrorKind::UnexpectedToken => "unexpected token in a `use` declaration",
            UseErrorKind::UnexpectedEnd => "`use` declaration without `;`",
            UseErrorKind::PathTooLong => "`use` path of more than 64 segments",
        };
        write!(f, "{what} at byte {}", self.span.start)
    }
}

impl std::error::Error for UseError {}

/// The most segments a path of a `use` declaration may have. The limit is
/// this module's, not the language's: it bounds the size of the result,
/// which is otherwise the number of paths times their depth.
pub const MAX_USE_SEGMENTS: usize = 64;

/// The paths of every `use` declaration in `text`, in the order written,
/// with groups multiplied out. `[items.use.syntax]`.
///
/// A declaration is found wherever the identifier `use` stands as a token
/// and is not followed by `<` (which makes it the precise-capturing bound
/// `use<..>`): at the top of the file, in modules, in function bodies and
/// inside macro invocations alike. Visibility and attributes before it are
/// not looked at. An empty group brings in nothing and gives no path.
///
/// # Errors
///
/// The first declaration that `[items.use.syntax]` does not accept, or whose
/// path is longer than [`MAX_USE_SEGMENTS`], ends the reading; no paths are
/// returned then, so that a caller cannot overlook one.
pub fn use_paths(text: &str) -> Result<Vec<UsePath<'_>>, UseError> {
    let code = Code::new(text);
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(token) = code.tokens.get(at) {
        at += 1;
        if token.kind == TokenKind::Ident && code.text(token) == "use" && !code.is_punct(at, "<") {
            let first = found.len();
            let (end, next) = use_declaration(&code, at, token.span, &mut found)?;
            for path in found.iter_mut().skip(first) {
                path.decl.end = end;
            }
            at = next;
        }
    }
    Ok(found)
}

/// The tokens of a text that the readers above the tokeniser look at:
/// everything but whitespace and comments. Doc comments stay.
struct Code<'a> {
    text: &'a str,
    tokens: Vec<Token>,
}

impl<'a> Code<'a> {
    fn new(text: &'a str) -> Self {
        let mut tokens = tokens(text);
        tokens.retain(|token| !token.kind.is_trivia());
        Code { text, tokens }
    }

    /// The text of a token of this text.
    fn text(&self, token: &Token) -> &'a str {
        token.span.text(self.text).unwrap_or("")
    }

    /// Whether the token at index `at` is the punctuation `punct`.
    fn is_punct(&self, at: usize, punct: &str) -> bool {
        self.tokens
            .get(at)
            .is_some_and(|token| token.kind == TokenKind::Punct && self.text(token) == punct)
    }

    /// The name that begins at index `at`, and how many tokens it takes: an
    /// identifier, or `$` with an identifier directly after it, which is how
    /// a macro's body writes `$crate` and its own variables.
    fn name(&self, at: usize) -> Option<(Span, usize)> {
        let token = self.tokens.get(at)?;
        if matches!(token.kind, TokenKind::Ident | TokenKind::RawIdent) {
            return Some((token.span, 1));
        }
        let after = self.tokens.get(at + 1)?;
        let joined = self.is_punct(at, "$")
            && after.kind == TokenKind::Ident
            && after.span.start == token.span.end;
        joined.then_some((
            Span {
                start: token.span.start,
                end: after.span.end,
            },
            2,
        ))
    }
}

/// Where the reader of a `use` declaration stands in `UseTree`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum UseState {
    /// Before a tree: after `use`, `{` or `,`.
    Start,
    /// After a path segment.
    Segment,
    /// After `::`.
    Separator,
    /// After a complete tree: a path with its alias, `*`, or `}`.
    Leaf,
}

/// A group that is open: what the path was before its `{`.
struct UseGroup {
    segments: usize,
    global: bool,
}

/// Reads one declaration, whose `use` (at `opener`) is the token before
/// index `at`, and adds its paths to `found` with the end of `decl` still
/// open. Returns the offset after the `;` and the index of the token after
/// it. The groups are kept on `groups`, not on the call stack.
fn use_declaration<'a>(
    code: &Code<'a>,
    mut at: usize,
    opener: Span,
    found: &mut Vec<UsePath<'a>>,
) -> Result<(usize, usize), UseError> {
    let end = UseError {
        kind: UseErrorKind::UnexpectedEnd,
        span: opener,
    };
    let mut segments: Vec<&'a str> = Vec::new();
    let mut global = false;
    let mut groups: Vec<UseGroup> = Vec::new();
    let mut state = UseState::Start;
    let mut leaf = opener;
    let mut emit = |segments: &[&'a str], global, glob, alias, leaf| {
        let mut segments = segments.to_vec();
        if segments.len() > 1 && segments.last() == Some(&"self") {
            segments.pop();
        }
        found.push(UsePath {
            global,
            segments,
            glob,
            alias,
            decl: Span {
                start: opener.start,
                end: opener.start,
            },
            leaf,
        });
    };
    loop {
        let token = code.tokens.get(at).ok_or(end)?;
        let unexpected = UseError {
            kind: UseErrorKind::UnexpectedToken,
            span: token.span,
        };
        let before_tree = matches!(state, UseState::Start | UseState::Separator);
        let punct = if token.kind == TokenKind::Punct {
            code.text(token)
        } else {
            ""
        };
        if before_tree && let Some((span, taken)) = code.name(at) {
            if segments.len() == MAX_USE_SEGMENTS {
                return Err(UseError {
                    kind: UseErrorKind::PathTooLong,
                    span,
                });
            }
            segments.push(span.text(code.text).unwrap_or(""));
            leaf = span;
            state = UseState::Segment;
            at += taken;
            continue;
        }
        at += 1;
        match (state, punct) {
            (UseState::Segment, "::") => state = UseState::Separator,
            (UseState::Start, "::") if segments.is_empty() && !global => {
                global = true;
                state = UseState::Separator;
            }
            (UseState::Start | UseState::Separator, "*") => {
                emit(&segments, global, true, None, token.span);
                state = UseState::Leaf;
            }
            (UseState::Start | UseState::Separator, "{") => {
                groups.push(UseGroup {
                    segments: segments.len(),
                    global,
                });
                state = UseState::Start;
            }
            (UseState::Segment, "")
                if token.kind == TokenKind::Ident && code.text(token) == "as" =>
            {
                let alias = code.tokens.get(at).ok_or(end)?;
                if !matches!(alias.kind, TokenKind::Ident | TokenKind::RawIdent) {
                    return Err(UseError {
                        kind: UseErrorKind::UnexpectedToken,
                        span: alias.span,
                    });
                }
                at += 1;
                leaf.end = alias.span.end;
                emit(&segments, global, false, Some(code.text(alias)), leaf);
                state = UseState::Leaf;
            }
            (UseState::Segment | UseState::Leaf, "," | "}" | ";") | (UseState::Start, "}") => {
                if state == UseState::Segment {
                    emit(&segments, global, false, None, leaf);
                }
                state = UseState::Leaf;
                match punct {
                    "," => {
                        let group = groups.last().ok_or(unexpected)?;
                        segments.truncate(group.segments);
                        global = group.global;
                        state = UseState::Start;
                    }
                    "}" => {
                        groups.pop().ok_or(unexpected)?;
                    }
                    _ if groups.is_empty() => return Ok((token.span.end, at)),
                    _ => return Err(unexpected),
                }
            }
            _ => return Err(unexpected),
        }
    }
}

/// A function found by [`items`]: free, associated, nested in another
/// function's body, declared in a trait or an `extern` block, or written out
/// inside a macro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function<'a> {
    /// The name as written (`r#try` stays `r#try`).
    pub name: &'a str,
    /// The outer attributes and outer doc comments directly before the
    /// function, in the order written, each from `#` to `]` or the comment
    /// as a whole.
    pub attributes: Vec<Span>,
    /// The whole function: from its first attribute or doc comment, else
    /// its first qualifier (`pub`, `const`, `async`, `unsafe`, `safe`,
    /// `extern`, `default`), else `fn`, to the closing brace of the body or
    /// the `;` of a declaration without one.
    pub span: Span,
    /// The body, from `{` to `}` inclusive; `None` for a declaration that
    /// ends in `;`.
    pub body: Option<Span>,
    /// Whether one of the attributes is exactly `#[test]`.
    pub test: bool,
    /// Whether one of the attributes is exactly `#[cfg(test)]`, or the
    /// function stands, at any depth, in a module that [`Module::cfg_test`]
    /// marks.
    pub cfg_test: bool,
    /// The innermost inline module the function stands in, as an index into
    /// [`Items::modules`]; `None` at the top of the text.
    pub module: Option<usize>,
}

impl Function<'_> {
    /// Recognize empty bodies and simple constant assertions. Unknown forms
    /// (including calls to project-specific assertion helpers) need execution.
    pub fn placeholder(&self, source: &str) -> bool {
        let Some(body) = self.body.and_then(|span| span.text(source)) else {
            return false;
        };
        tokens(body).iter().all(|token| {
            let text = token.span.text(body).unwrap_or_default();
            token.kind.is_trivia()
                || matches!(token.kind, TokenKind::Literal(_))
                || matches!(
                    text,
                    "{" | "}"
                        | "("
                        | ")"
                        | ";"
                        | ","
                        | "!"
                        | "true"
                        | "false"
                        | "assert"
                        | "assert_eq"
                        | "assert_ne"
                        | "debug_assert"
                        | "debug_assert_eq"
                        | "debug_assert_ne"
                        | "=="
                        | "!="
                        | "<"
                        | ">"
                        | "<="
                        | ">="
                )
        })
    }
}

/// A module with a body in the text, `mod name { .. }`. `mod name;` is not
/// listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module<'a> {
    /// The name as written.
    pub name: &'a str,
    /// The outer attributes and outer doc comments, as for a function.
    pub attributes: Vec<Span>,
    /// The whole module, from its first attribute, doc comment or qualifier
    /// to the closing brace.
    pub span: Span,
    /// The body, from `{` to `}` inclusive.
    pub body: Span,
    /// Whether one of the attributes is exactly `#[cfg(test)]`, or an
    /// enclosing module is so marked.
    pub cfg_test: bool,
    /// The module this one stands in, as an index into [`Items::modules`].
    pub parent: Option<usize>,
}

/// What [`items`] finds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Items<'a> {
    /// The functions, in the order in which their bodies open (a function
    /// declared inside the signature of another comes first).
    pub functions: Vec<Function<'a>>,
    /// The inline modules, in the order in which they begin.
    pub modules: Vec<Module<'a>>,
}

/// Delimiters that do not match, which leaves no body to be found by
/// matching braces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemError {
    /// A `)`, `]` or `}` (the span) while nothing is open.
    UnexpectedClose(Span),
    /// A delimiter closed by one of another kind.
    Mismatched {
        /// The delimiter that is open.
        open: Span,
        /// The one that does not close it.
        close: Span,
    },
    /// The text ends while the delimiter at the span, the last one opened,
    /// is open.
    Unclosed(Span),
}

impl fmt::Display for ItemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ItemError::UnexpectedClose(close) => write!(
                f,
                "closing delimiter at byte {} without an opening one",
                close.start
            ),
            ItemError::Mismatched { open, close } => write!(
                f,
                "delimiter opened at byte {} is closed by another kind at byte {}",
                open.start, close.start
            ),
            ItemError::Unclosed(open) => {
                write!(f, "delimiter opened at byte {} is never closed", open.start)
            }
        }
    }
}

impl std::error::Error for ItemError {}

/// The functions and inline modules of `text`, found on the tokens alone:
/// a function is `fn` followed by a name, and its body is the first `{`
/// after that which stands outside every parenthesis, bracket and brace of
/// the signature and outside its angle brackets, up to the brace that
/// matches it. Phase plan E0, 2.2: "functions with their attributes and
/// bodies by brace matching".
///
/// What it decides, and what it does not see:
///
/// - **Tests.** [`Function::test`] is the attribute `#[test]` and nothing
///   else: `#[tokio::test]`, `#[cfg_attr(x, test)]` and a path such as
///   `#[core::prelude::v1::test]` are not recognised. Likewise
///   [`Function::cfg_test`] and [`Module::cfg_test`] are `#[cfg(test)]`
///   exactly, not `#[cfg(all(test, unix))]`. Whitespace and comments between
///   the tokens of an attribute do not matter.
/// - **Inner attributes** (`#![cfg(test)]` at the head of a file or module)
///   and inner doc comments mark nothing and are in no list.
/// - **Macros.** A function written out inside a macro definition or
///   invocation is found as if it stood there; one that a macro generates is
///   not in the text. `fn name` that reaches the end of its group without a
///   body or a `;`, as in `m!(fn x)`, is no function.
/// - **Angle brackets** of the signature are counted from `<`, `<<`, `<-`,
///   `>` and `>>`, so that the braces of a const generic argument,
///   `-> A<{ N + 1 }>`, are not taken for the body. A comparison written
///   bare in a signature's `where` clause or return type would mislead the
///   count; the language wants braces around it there. A `;` outside the
///   signature's parentheses, brackets and braces ends a declaration
///   whatever the count.
/// - **Invalid tokens** are passed over like any other token; a caller that
///   needs to know looks at [`tokens`].
///
/// Nothing recurses: the open delimiters are kept on a heap-allocated
/// stack, and the work is linear in the length of the text.
///
/// # Errors
///
/// Parentheses, brackets and braces that do not match, as tokens. Nothing is
/// returned then, since every body after the mismatch would be a guess.
pub fn items(text: &str) -> Result<Items<'_>, ItemError> {
    let code = Code::new(text);
    let mut reader = ItemReader {
        code: &code,
        found: Items::default(),
        open: Vec::new(),
        quiet: 0,
        prelude: None,
        pending: Vec::new(),
        module: None,
    };
    let mut at = 0;
    while let Some(token) = code.tokens.get(at) {
        at = reader.token(at, token)?;
    }
    match reader.open.last() {
        Some(delimiter) => Err(ItemError::Unclosed(delimiter.span)),
        None => Ok(reader.found),
    }
}

/// What an open delimiter is to [`items`].
enum Role {
    /// Nothing in particular.
    Plain,
    /// The brackets of an attribute whose `#` is the token at `first`.
    /// Nothing inside is looked at; an `inner` one (`#![..]`) is dropped.
    Attribute { first: usize, inner: bool },
    /// The parentheses of `pub(..)`. Nothing inside is looked at.
    Visibility,
    /// The body of the function at this index of `Items::functions`.
    Body(usize),
    /// The body of the module at this index of `Items::modules`.
    ModuleBody(usize),
}

/// A delimiter that is open.
struct Delimiter {
    span: Span,
    closer: &'static str,
    role: Role,
}

/// What stands directly before a possible `fn` or `mod`: attributes, doc
/// comments and qualifiers. Any other token discards it.
#[derive(Default)]
struct Prelude {
    start: Option<usize>,
    attributes: Vec<Span>,
    test: bool,
    cfg_test: bool,
}

/// A function whose `fn` and name have been read and whose body or `;` has
/// not.
struct PendingFunction<'a> {
    /// How many delimiters were open at its `fn`.
    depth: usize,
    /// The angle brackets open in the signature at that depth.
    angles: usize,
    name: &'a str,
    start: usize,
    prelude: Prelude,
    module: Option<usize>,
}

/// The state of [`items`] between two tokens.
struct ItemReader<'c, 'a> {
    code: &'c Code<'a>,
    found: Items<'a>,
    /// The open delimiters, innermost last. This is the stack that takes
    /// the place of recursion.
    open: Vec<Delimiter>,
    /// How many of `open` are attributes or visibilities.
    quiet: usize,
    prelude: Option<Prelude>,
    /// Functions waiting for their body, innermost last.
    pending: Vec<PendingFunction<'a>>,
    /// The module whose body is being read.
    module: Option<usize>,
}

/// The tokens of `#[test]` and `#[cfg(test)]`.
const TEST_ATTRIBUTE: [&str; 4] = ["#", "[", "test", "]"];
const CFG_TEST_ATTRIBUTE: [&str; 7] = ["#", "[", "cfg", "(", "test", ")", "]"];

impl<'a> ItemReader<'_, 'a> {
    /// Takes the token at index `at` and returns the index to go on from.
    fn token(&mut self, at: usize, token: &Token) -> Result<usize, ItemError> {
        let word = self.code.text(token);
        match token.kind {
            TokenKind::Punct => match word {
                "(" | "[" | "{" => self.opens(at, token.span, word),
                ")" | "]" | "}" => self.closes(token.span, word)?,
                _ if self.quiet > 0 => {}
                "#" => return Ok(self.attribute(at)),
                _ => self.punctuation(token.span, word),
            },
            _ if self.quiet > 0 => {}
            TokenKind::OuterLineDoc | TokenKind::OuterBlockDoc => {
                let prelude = self.prelude.get_or_insert_default();
                prelude.start.get_or_insert(token.span.start);
                prelude.attributes.push(token.span);
            }
            TokenKind::Ident => return Ok(self.word(at, token.span, word)),
            // The ABI of `extern "C" fn`.
            TokenKind::Literal(Literal::Str | Literal::RawStr) => {}
            _ => self.prelude = None,
        }
        Ok(at + 1)
    }

    /// The function that waits for its body right here: the innermost one,
    /// if no delimiter has been opened since its `fn`.
    fn waiting(&mut self) -> Option<&mut PendingFunction<'a>> {
        let depth = self.open.len();
        self.pending
            .last_mut()
            .filter(|function| function.depth == depth)
    }

    /// `(`, `[` or `{` at index `at`.
    fn opens(&mut self, at: usize, span: Span, word: &str) {
        let closer = match word {
            "(" => ")",
            "[" => "]",
            _ => "}",
        };
        let before = at
            .checked_sub(1)
            .and_then(|index| self.code.tokens.get(index));
        let after_pub = before
            .is_some_and(|token| token.kind == TokenKind::Ident && self.code.text(token) == "pub");
        let role = if self.quiet > 0 {
            Role::Plain
        } else if word == "(" && after_pub && self.prelude.is_some() {
            self.quiet += 1;
            Role::Visibility
        } else if word == "{" && self.waiting().is_some_and(|function| function.angles == 0) {
            self.prelude = None;
            match self.pending.pop() {
                Some(function) => Role::Body(self.function(function, span.start, Some(span))),
                None => Role::Plain,
            }
        } else {
            self.prelude = None;
            Role::Plain
        };
        self.open.push(Delimiter { span, closer, role });
    }

    /// `)`, `]` or `}`.
    fn closes(&mut self, span: Span, word: &str) -> Result<(), ItemError> {
        let delimiter = self.open.pop().ok_or(ItemError::UnexpectedClose(span))?;
        if delimiter.closer != word {
            return Err(ItemError::Mismatched {
                open: delimiter.span,
                close: span,
            });
        }
        // A `fn name` inside the group that closes found no body there.
        let depth = self.open.len();
        while self
            .pending
            .pop_if(|function| function.depth > depth)
            .is_some()
        {}
        match delimiter.role {
            Role::Plain => {
                if self.quiet == 0 {
                    self.prelude = None;
                }
            }
            Role::Attribute { first, inner } => {
                self.quiet -= 1;
                if !inner {
                    self.attribute_ends(first, span.end);
                }
            }
            Role::Visibility => self.quiet -= 1,
            Role::Body(index) => {
                self.prelude = None;
                if let Some(function) = self.found.functions.get_mut(index) {
                    function.span.end = span.end;
                    if let Some(body) = &mut function.body {
                        body.end = span.end;
                    }
                }
            }
            Role::ModuleBody(index) => {
                self.prelude = None;
                if let Some(module) = self.found.modules.get_mut(index) {
                    module.span.end = span.end;
                    module.body.end = span.end;
                    self.module = module.parent;
                }
            }
        }
        Ok(())
    }

    /// `#` at index `at`, outside attributes: `#[` and `#![` open an
    /// attribute `[attributes.syntax]`. Returns the index to go on from.
    fn attribute(&mut self, at: usize) -> usize {
        let inner = self.code.is_punct(at + 1, "!");
        let bracket = if inner { at + 2 } else { at + 1 };
        match self.code.tokens.get(bracket) {
            Some(token) if self.code.is_punct(bracket, "[") => {
                self.quiet += 1;
                self.open.push(Delimiter {
                    span: token.span,
                    closer: "]",
                    role: Role::Attribute { first: at, inner },
                });
                bracket + 1
            }
            _ => at + 1,
        }
    }

    /// An outer attribute from the token at `first` to its `]`, which ends at
    /// the offset `end`, joins the prelude. The comparison with the two
    /// attributes that matter needs no length: each ends in its only `]`
    /// outside parentheses, and that is where this attribute ends too.
    fn attribute_ends(&mut self, first: usize, end: usize) {
        let Some(start) = self.code.tokens.get(first).map(|token| token.span.start) else {
            return;
        };
        let is = |expected: &[&str]| {
            self.code
                .tokens
                .iter()
                .skip(first)
                .zip(expected)
                .all(|(token, word)| self.code.text(token) == *word)
        };
        let test = is(&TEST_ATTRIBUTE);
        let cfg_test = is(&CFG_TEST_ATTRIBUTE);
        let prelude = self.prelude.get_or_insert_default();
        prelude.start.get_or_insert(start);
        prelude.attributes.push(Span { start, end });
        prelude.test |= test;
        prelude.cfg_test |= cfg_test;
    }

    /// Punctuation other than delimiters and `#`, outside attributes.
    fn punctuation(&mut self, span: Span, word: &str) {
        self.prelude = None;
        let Some(function) = self.waiting() else {
            return;
        };
        match word {
            "<" | "<-" => function.angles += 1,
            "<<" => function.angles += 2,
            ">" => function.angles = function.angles.saturating_sub(1),
            ">>" => function.angles = function.angles.saturating_sub(2),
            ";" => {
                if let Some(function) = self.pending.pop() {
                    self.function(function, span.end, None);
                }
            }
            _ => {}
        }
    }

    /// An identifier at index `at`, outside attributes. Returns the index
    /// to go on from.
    fn word(&mut self, at: usize, span: Span, word: &str) -> usize {
        let name = self
            .code
            .tokens
            .get(at + 1)
            .filter(|token| matches!(token.kind, TokenKind::Ident | TokenKind::RawIdent));
        match (word, name) {
            ("pub" | "const" | "async" | "unsafe" | "safe" | "extern" | "default", _) => {
                let prelude = self.prelude.get_or_insert_default();
                prelude.start.get_or_insert(span.start);
                at + 1
            }
            ("fn", Some(name)) => {
                let prelude = self.prelude.take().unwrap_or_default();
                self.pending.push(PendingFunction {
                    depth: self.open.len(),
                    angles: 0,
                    name: self.code.text(name),
                    start: prelude.start.unwrap_or(span.start),
                    prelude,
                    module: self.module,
                });
                at + 2
            }
            ("mod", Some(name)) if self.code.is_punct(at + 2, "{") => {
                let prelude = self.prelude.take().unwrap_or_default();
                let brace = self
                    .code
                    .tokens
                    .get(at + 2)
                    .map_or(span, |token| token.span);
                let parent = self.module;
                let index = self.found.modules.len();
                self.found.modules.push(Module {
                    name: self.code.text(name),
                    attributes: prelude.attributes,
                    span: Span {
                        start: prelude.start.unwrap_or(span.start),
                        end: brace.end,
                    },
                    body: brace,
                    cfg_test: prelude.cfg_test || self.in_test_module(parent),
                    parent,
                });
                self.module = Some(index);
                self.open.push(Delimiter {
                    span: brace,
                    closer: "}",
                    role: Role::ModuleBody(index),
                });
                at + 3
            }
            _ => {
                self.prelude = None;
                at + 1
            }
        }
    }

    /// Whether the module at this index is marked `cfg_test`.
    fn in_test_module(&self, module: Option<usize>) -> bool {
        module
            .and_then(|index| self.found.modules.get(index))
            .is_some_and(|module| module.cfg_test)
    }

    /// Lists a function whose signature is complete; `end` is where it ends
    /// as far as is known. Returns its index.
    fn function(&mut self, function: PendingFunction<'a>, end: usize, body: Option<Span>) -> usize {
        let index = self.found.functions.len();
        self.found.functions.push(Function {
            name: function.name,
            attributes: function.prelude.attributes,
            span: Span {
                start: function.start,
                end,
            },
            body,
            test: function.prelude.test,
            cfg_test: function.prelude.cfg_test || self.in_test_module(function.module),
            module: function.module,
        });
        index
    }
}

#[cfg(test)]
mod tests {
    use super::Literal::*;
    use super::TokenKind::*;
    use super::*;

    /// Kind and text of every token.
    fn lex(text: &str) -> Vec<(TokenKind, &str)> {
        tokens(text)
            .iter()
            .map(|token| (token.kind, &text[token.span.start..token.span.end]))
            .collect()
    }

    /// Kind and text of every token that is not whitespace.
    fn lex_code(text: &str) -> Vec<(TokenKind, &str)> {
        let mut all = lex(text);
        all.retain(|(kind, _)| *kind != Whitespace);
        all
    }

    /// `text` is exactly one token of `kind`.
    fn assert_one(text: &str, kind: TokenKind) {
        assert_eq!(lex(text), [(kind, text)], "{text:?}");
    }

    const fn bad(error: LexError) -> TokenKind {
        Invalid(error)
    }

    // spec: none - phase plan E0, 2.2: "`tokens(&str)` with byte spans". The
    // offsets are counted by hand; `é` is two bytes.
    #[test]
    fn spans_are_byte_offsets() {
        let span = |start, end| Span { start, end };
        assert_eq!(
            tokens("a  é+"),
            [
                Token {
                    kind: Ident,
                    span: span(0, 1)
                },
                Token {
                    kind: Whitespace,
                    span: span(1, 3)
                },
                Token {
                    kind: Ident,
                    span: span(3, 5)
                },
                Token {
                    kind: Punct,
                    span: span(5, 6)
                },
            ]
        );
        assert_eq!(tokens(""), []);
    }

    // spec: none - phase plan E0, 2.2: byte spans; a span belongs to the text
    // it was made from.
    #[test]
    fn span_text_is_the_covered_text_or_nothing() {
        let span = Span { start: 3, end: 5 };
        assert_eq!(span.text("a  é+"), Some("é"));
        assert_eq!(span.text("abc"), None);
        // Not on a character boundary: `é` occupies bytes 1 and 2.
        assert_eq!(Span { start: 2, end: 3 }.text("aéb"), None);
    }

    // spec: none - Rust Reference [whitespace.syntax]: the eleven characters
    // of WHITESPACE; [input.crlf]: a carriage return is whitespace.
    #[test]
    fn whitespace_is_the_eleven_characters_of_the_reference() {
        assert_one(
            "\t\n\u{b}\u{c}\r \u{85}\u{200e}\u{200f}\u{2028}\u{2029}",
            Whitespace,
        );
        assert_eq!(
            lex("a\r\nb"),
            [(Ident, "a"), (Whitespace, "\r\n"), (Ident, "b")]
        );
        // U+00A0 is whitespace to `char::is_whitespace` and not to the
        // Reference; it begins no token.
        assert_one("\u{a0}", bad(LexError::UnknownChar));
    }

    // spec: none - Rust Reference [comments.syntax], LINE_COMMENT, and the
    // examples under [comments.doc]: "//// - Only a comment", "empty line
    // comment".
    #[test]
    fn line_comments_end_before_the_line_break() {
        assert_eq!(
            lex("// a\nx"),
            [(LineComment, "// a"), (Whitespace, "\n"), (Ident, "x")]
        );
        assert_one("//", LineComment);
        assert_one("//// - Only a comment", LineComment);
        assert_eq!(lex("//\n"), [(LineComment, "//"), (Whitespace, "\n")]);
        // [input.crlf]: CR LF is one line break.
        assert_eq!(
            lex("// a\r\nb"),
            [(LineComment, "// a"), (Whitespace, "\r\n"), (Ident, "b")]
        );
        // A carriage return alone is not a line break.
        assert_one("// a\rb", LineComment);
        assert_one("// a\r", LineComment);
    }

    // spec: none - Rust Reference [comments.syntax], INNER_LINE_DOC,
    // OUTER_LINE_DOC, INNER_BLOCK_DOC, OUTER_BLOCK_DOC, and the examples
    // under [comments.doc], each of which is one case here.
    #[test]
    fn doc_comments_are_told_from_comments_and_inner_from_outer() {
        let cases = [
            ("//!  - Inner line doc", InnerLineDoc),
            ("//!! - Still an inner line doc", InnerLineDoc),
            ("/*!  - Inner block doc */", InnerBlockDoc),
            ("/*!! - Still an inner block doc */", InnerBlockDoc),
            ("//   - Only a comment", LineComment),
            ("///  - Outer line doc (exactly 3 slashes)", OuterLineDoc),
            ("//// - Only a comment", LineComment),
            ("/*   - Only a comment */", BlockComment),
            (
                "/**  - Outer block doc (exactly) 2 asterisks */",
                OuterBlockDoc,
            ),
            ("/*** - Only a comment */", BlockComment),
            // "degenerate cases"
            ("//!", InnerLineDoc),
            ("/*!*/", InnerBlockDoc),
            ("//", LineComment),
            ("///", OuterLineDoc),
            ("/**/", BlockComment),
            ("/***/", BlockComment),
        ];
        for (text, kind) in cases {
            assert_one(text, kind);
        }
        assert_eq!(
            lex("/// a\n//! b\nfn"),
            [
                (OuterLineDoc, "/// a"),
                (Whitespace, "\n"),
                (InnerLineDoc, "//! b"),
                (Whitespace, "\n"),
                (Ident, "fn")
            ]
        );
    }

    // spec: none - Rust Reference [comments.syntax], BLOCK_COMMENT nests, and
    // the example "/* In Rust /* we can /* nest comments */ */ */"; "All
    // three types of block comments can contain or be nested inside any
    // other type".
    #[test]
    fn block_comments_nest() {
        assert_eq!(
            lex("/* In Rust /* we can /* nest comments */ */ */x"),
            [
                (
                    BlockComment,
                    "/* In Rust /* we can /* nest comments */ */ */"
                ),
                (Ident, "x")
            ]
        );
        assert_one("/*   /* */  /** */  /*! */  */", BlockComment);
        assert_one("/*!  /* */  /** */  /*! */  */", InnerBlockDoc);
        assert_one("/**  /* */  /** */  /*! */  */", OuterBlockDoc);
        assert_one("/*/**/*/", BlockComment);
        assert_eq!(
            lex("/* a */ b */"),
            [
                (BlockComment, "/* a */"),
                (Whitespace, " "),
                (Ident, "b"),
                (Whitespace, " "),
                (Punct, "*"),
                (Punct, "/")
            ]
        );
    }

    // spec: none - Rust Reference [comments.syntax]: a block comment ends
    // with `*/`; the task's requirement that malformed input becomes an
    // explicit token kind.
    #[test]
    fn unterminated_block_comment_is_one_invalid_token() {
        let unterminated = bad(LexError::UnterminatedBlockComment);
        assert_one("/* /* */ x", unterminated);
        assert_one("/*", unterminated);
        assert_one("/*/", unterminated);
        assert_one("/** doc", unterminated);
        assert_one("/*! doc", unterminated);
    }

    // spec: none - the task's requirement: no recursion on input depth. One
    // hundred thousand nested comments are one token.
    #[test]
    fn deeply_nested_block_comments_do_not_overflow_the_stack() {
        let text = "/*".repeat(100_000) + &"*/".repeat(100_000);
        assert_one(&text, BlockComment);
    }

    // spec: none - Rust Reference [ident.syntax] and the examples of
    // [ident.unicode]: "foo", "_identifier", "r#true", "Москва", "東京".
    #[test]
    fn identifiers_and_raw_identifiers() {
        assert_eq!(
            lex_code("foo _identifier r#true Москва 東京 _ a1 r"),
            [
                (Ident, "foo"),
                (Ident, "_identifier"),
                (RawIdent, "r#true"),
                (Ident, "Москва"),
                (Ident, "東京"),
                (Ident, "_"),
                (Ident, "a1"),
                (Ident, "r"),
            ]
        );
        assert_one("r#selfish", RawIdent);
        assert_one("r#_a", RawIdent);
        // [lex.token.reserved-prefix.edition2021], "accepted in all
        // editions": "r#let#foo // three tokens: r#let # foo".
        assert_eq!(
            lex("r#let#foo"),
            [(RawIdent, "r#let"), (Punct, "#"), (Ident, "foo")]
        );
        assert_eq!(
            lex("r #a"),
            [(Ident, "r"), (Whitespace, " "), (Punct, "#"), (Ident, "a")]
        );
        // `r#` before something that is no identifier: `r` is exempt from
        // the reserved prefixes (RESERVED_TOKEN_POUND).
        assert_eq!(
            lex("r#1"),
            [(Ident, "r"), (Punct, "#"), (Literal(Integer), "1")]
        );
    }

    // spec: none - Rust Reference [ident.syntax], RESERVED_RAW_IDENTIFIER:
    // "r# ( _ | crate | self | Self | super ) !XID_Continue".
    #[test]
    fn reserved_raw_identifiers_are_invalid() {
        for text in ["r#_", "r#crate", "r#self", "r#Self", "r#super"] {
            assert_one(text, bad(LexError::ReservedRawIdentifier));
        }
        assert_one("r#crates", RawIdent);
    }

    // spec: none - this module's stated rule for characters outside ASCII
    // (module documentation): no Unicode tables; anything outside ASCII that
    // is not whitespace, a control character, U+200C, U+200D or U+FEFF is an
    // identifier character. [ident.zero-width-chars] forbids the joiners.
    #[test]
    fn characters_outside_ascii_follow_the_stated_rule() {
        // U+0301 COMBINING ACUTE ACCENT is XID_Continue and not alphabetic.
        assert_one("e\u{301}", Ident);
        assert_eq!(
            lex("a\u{200d}b"),
            [
                (Ident, "a"),
                (bad(LexError::UnknownChar), "\u{200d}"),
                (Ident, "b")
            ]
        );
        assert_one("\u{200c}", bad(LexError::UnknownChar));
        // A byte order mark that is not first begins no token.
        assert_eq!(
            lex("a\u{feff}"),
            [(Ident, "a"), (bad(LexError::UnknownChar), "\u{feff}")]
        );
        // U+0080 is a control character, U+3000 whitespace to the standard
        // library only.
        assert_one("\u{80}", bad(LexError::UnknownChar));
        assert_one("\u{3000}", bad(LexError::UnknownChar));
        // The stated over-acceptance: not XID_Start, read as an identifier.
        assert_one("\u{1f980}", Ident);
    }

    // spec: none - Rust Reference [lex.token.literal.str-raw.syntax] and the
    // "Examples for string literals"; [lex.token.str-byte-raw.syntax];
    // [lex.token.str-c-raw.syntax] and their examples.
    #[test]
    fn raw_strings_end_at_the_quote_with_as_many_hashes() {
        assert_one(r###"r"foo""###, Literal(RawStr));
        assert_one(r###"r#""foo""#"###, Literal(RawStr));
        assert_one(r###"r##"foo #"# bar"##"###, Literal(RawStr));
        assert_one(r###"r"\x52""###, Literal(RawStr));
        assert_one("r\"a\nb\"", Literal(RawStr));
        assert_one(r###"br"foo""###, Literal(RawByteStr));
        assert_one(r###"br#""foo""#"###, Literal(RawByteStr));
        assert_one(r###"br##"foo #"# bar"##"###, Literal(RawByteStr));
        assert_one(r###"cr"foo""###, Literal(RawCStr));
        assert_one(r###"cr#""foo""#"###, Literal(RawCStr));
        assert_one(r###"cr##"foo #"# bar"##"###, Literal(RawCStr));
        // A backslash has no meaning: the string ends at the next quote.
        assert_eq!(
            lex(r###"r"\" x"###),
            [
                (Literal(RawStr), r###"r"\""###),
                (Whitespace, " "),
                (Ident, "x")
            ]
        );
        // The closing quote takes exactly as many `#` as the opening one.
        assert_eq!(
            lex(r###"r#"a"##"###),
            [(Literal(RawStr), r###"r#"a"#"###), (Punct, "#")]
        );
        // SUFFIX? after the closing delimiter.
        assert_one(r###"r"a"suffix"###, Literal(RawStr));
        assert_one(r###"r#"a"#x"###, Literal(RawStr));
    }

    // spec: none - Rust Reference [lex.token.literal.str-raw.body]:
    // "terminated only by another U+0022 (double-quote) character, followed
    // by the same number of U+0023 (#) characters".
    #[test]
    fn unterminated_raw_strings_are_invalid_to_the_end() {
        let unterminated = bad(LexError::UnterminatedString);
        assert_one(r###"r#"abc" x"###, unterminated);
        assert_one(r###"r##"a"# "###, unterminated);
        assert_one(r###"r""###, unterminated);
        assert_one(r###"br#"a"###, unterminated);
        assert_one(r###"cr"a"###, unterminated);
    }

    // spec: none - Rust Reference [lex.token.literal.str-raw.intro]:
    // "followed by fewer than 256 of the character U+0023 (#)"; the module's
    // stated choice of one invalid token for the whole literal.
    #[test]
    fn raw_string_takes_at_most_255_hashes() {
        let with = |hashes: usize| {
            let guard = "#".repeat(hashes);
            format!("r{guard}\"a\"{guard}")
        };
        assert_one(&with(255), Literal(RawStr));
        assert_one(&with(256), bad(LexError::TooManyHashes));
        assert_eq!(
            lex(&(with(256) + ";")),
            [
                (bad(LexError::TooManyHashes), with(256).as_str()),
                (Punct, ";")
            ]
        );
    }

    // spec: none - Rust Reference [lex.token.literal.str.syntax] and the
    // "Examples for string literals"; [lex.token.literal.suffix.validity]:
    // `"string"suffix` is one token.
    #[test]
    fn strings_end_at_the_first_unescaped_quote() {
        assert_one(r#""foo""#, Literal(Str));
        assert_one(r#""""#, Literal(Str));
        assert_one(r#""\"foo\"""#, Literal(Str));
        assert_one(r##""foo #\"# bar""##, Literal(Str));
        assert_one(r#""\x52""#, Literal(Str));
        assert_one(r#""\\x52""#, Literal(Str));
        assert_one("\"a\nb\"", Literal(Str));
        // STRING_CONTINUE: backslash, line feed, then whitespace.
        assert_one("\"a\\\n   b\"", Literal(Str));
        assert_one(r#""string"suffix"#, Literal(Str));
        // An escaped backslash does not escape the quote after it.
        assert_eq!(
            lex(r#""a\\" x"#),
            [(Literal(Str), r#""a\\""#), (Whitespace, " "), (Ident, "x")]
        );
        assert_eq!(
            lex(r#""a""b""#),
            [(Literal(Str), r#""a""#), (Literal(Str), r#""b""#)]
        );
        // The module's stated leniency: a lone `_` is no suffix.
        assert_eq!(lex(r#""a"_"#), [(Literal(Str), r#""a""#), (Ident, "_")]);
        assert_one(r#""a"_x"#, Literal(Str));
    }

    // spec: none - Rust Reference [lex.token.str-byte.syntax],
    // [lex.token.str-c.syntax] and their examples.
    #[test]
    fn byte_strings_and_c_strings() {
        assert_one(r#"b"foo""#, Literal(ByteStr));
        assert_one(r#"b"\"foo\"""#, Literal(ByteStr));
        assert_one(r##"b"foo #\"# bar""##, Literal(ByteStr));
        assert_one(r#"b"\x52""#, Literal(ByteStr));
        assert_one(r#"b"\\x52""#, Literal(ByteStr));
        assert_one(r#"b"a"u8"#, Literal(ByteStr));
        assert_one(r#"c"foo""#, Literal(CStr));
        assert_one(r#"c"\"foo\"""#, Literal(CStr));
        assert_one(r#"c"æ""#, Literal(CStr));
        assert_one(r#"c"\u{00E6}""#, Literal(CStr));
        assert_one(r#"c"\xC3\xA6""#, Literal(CStr));
        assert_eq!(
            lex(r#"b"a" c"b""#),
            [
                (Literal(ByteStr), r#"b"a""#),
                (Whitespace, " "),
                (Literal(CStr), r#"c"b""#)
            ]
        );
    }

    // spec: none - Rust Reference [lex.token.literal.str.intro]: a string is
    // "enclosed within two U+0022 (double-quote) characters".
    #[test]
    fn unterminated_strings_are_invalid_to_the_end() {
        let unterminated = bad(LexError::UnterminatedString);
        assert_one(r#""abc"#, unterminated);
        assert_one(r#""abc\""#, unterminated);
        assert_one("\"abc\n x y", unterminated);
        assert_one(r#"b"abc"#, unterminated);
        assert_one(r#"c"abc"#, unterminated);
        assert_one("\"\\", unterminated);
    }

    // spec: none - Rust Reference [lex.token.literal.char.syntax] with
    // QUOTE_ESCAPE, ASCII_ESCAPE and UNICODE_ESCAPE, and the table of
    // examples in [lex.token.literal.intro].
    #[test]
    fn character_literals() {
        for text in [
            "'H'",
            r"'\''",
            r#"'\"'"#,
            r"'\\'",
            r"'\n'",
            r"'\r'",
            r"'\t'",
            r"'\0'",
            r"'\x41'",
            r"'\u{7FFF}'",
            r"'\u{10_FFFF}'",
            "'\"'",
            "' '",
            "'é'",
            "'1'",
            "'a'",
            "'r'",
            "'_'",
            "'{'",
            "'}'",
            "'H'suffix",
        ] {
            assert_one(text, Literal(Char));
        }
        assert_eq!(
            lex("'a' 'b'"),
            [
                (Literal(Char), "'a'"),
                (Whitespace, " "),
                (Literal(Char), "'b'")
            ]
        );
    }

    // spec: none - Rust Reference [lex.token.life.syntax]: "' IDENTIFIER_OR_
    // KEYWORD !'" and RAW_LIFETIME; a lifetime is told from a character
    // literal by the quote that does not follow.
    #[test]
    fn lifetimes_against_character_literals() {
        assert_eq!(
            lex("&'a str"),
            [
                (Punct, "&"),
                (Lifetime, "'a"),
                (Whitespace, " "),
                (Ident, "str")
            ]
        );
        assert_eq!(
            lex_code("x: &'a u8 = 'a';"),
            [
                (Ident, "x"),
                (Punct, ":"),
                (Punct, "&"),
                (Lifetime, "'a"),
                (Ident, "u8"),
                (Punct, "="),
                (Literal(Char), "'a'"),
                (Punct, ";"),
            ]
        );
        assert_eq!(
            lex("<'a,'b>"),
            [
                (Punct, "<"),
                (Lifetime, "'a"),
                (Punct, ","),
                (Lifetime, "'b"),
                (Punct, ">")
            ]
        );
        assert_one("'static", Lifetime);
        assert_one("'_", Lifetime);
        assert_one("'r", Lifetime);
        assert_one("'東京", Lifetime);
        assert_eq!(
            lex_code("'outer: loop { break 'outer; }"),
            [
                (Lifetime, "'outer"),
                (Punct, ":"),
                (Ident, "loop"),
                (Punct, "{"),
                (Ident, "break"),
                (Lifetime, "'outer"),
                (Punct, ";"),
                (Punct, "}"),
            ]
        );
        // RAW_LIFETIME, and RESERVED_RAW_LIFETIME.
        assert_one("'r#fn", Lifetime);
        assert_one("'r#self", bad(LexError::ReservedRawIdentifier));
        assert_eq!(
            lex("'r#1"),
            [(Lifetime, "'r"), (Punct, "#"), (Literal(Integer), "1")]
        );
        // A character literal of one letter next to a lifetime of one letter.
        assert_eq!(
            lex("'a 'a'"),
            [(Lifetime, "'a"), (Whitespace, " "), (Literal(Char), "'a'")]
        );
    }

    // spec: none - Rust Reference [lex.token.literal.char.syntax]: one
    // character other than "' \ LF CR TAB", or one escape, between the
    // quotes; [lex.token.life.syntax]: a lifetime is "!'". What matches
    // neither is invalid.
    #[test]
    fn malformed_quotes_are_invalid() {
        let lone = bad(LexError::UnterminatedChar);
        assert_one("'ab'", bad(LexError::MalformedChar));
        assert_one("'r#fn'", bad(LexError::MalformedChar));
        assert_one("'", lone);
        assert_eq!(lex("''"), [(lone, "'"), (lone, "'")]);
        assert_eq!(lex("'''"), [(lone, "'"), (lone, "'"), (lone, "'")]);
        // TAB and LF may not stand unescaped in a character literal.
        assert_eq!(lex("'\t'"), [(lone, "'"), (Whitespace, "\t"), (lone, "'")]);
        assert_eq!(lex("'\n'"), [(lone, "'"), (Whitespace, "\n"), (lone, "'")]);
        assert_eq!(lex("'1"), [(lone, "'"), (Literal(Integer), "1")]);
        // An escape that no quote closes: the token is the escape.
        assert_eq!(
            lex(r"'\u{41 x"),
            [(lone, r"'\u{41"), (Whitespace, " "), (Ident, "x")]
        );
        assert_eq!(lex("'\\"), [(lone, "'\\")]);
        assert_eq!(lex("'\\n;"), [(lone, "'\\n"), (Punct, ";")]);
    }

    // spec: none - Rust Reference [lex.token.byte.syntax]: "b' ^ (
    // ASCII_FOR_CHAR | BYTE_ESCAPE ) ' SUFFIX?".
    #[test]
    fn byte_literals() {
        for text in ["b'H'", r"b'\''", r"b'\x7F'", r"b'\\'", r"b'\n'", "b'H'u8"] {
            assert_one(text, Literal(Byte));
        }
        let lone = bad(LexError::UnterminatedChar);
        assert_one("b'", lone);
        // No lifetime begins with `b'`.
        assert_eq!(
            lex("b'ab'"),
            [
                (lone, "b'"),
                (bad(LexError::ReservedPrefix), "ab"),
                (lone, "'")
            ]
        );
        assert_eq!(lex("b'a"), [(lone, "b'"), (Ident, "a")]);
    }

    // spec: none - Rust Reference [lex.token.literal.int.syntax] and the
    // "Examples of integer literals", both the accepted ones and those "not
    // accepted as literal expressions", which are tokens all the same
    // ([lex.token.literal.suffix.validity]).
    #[test]
    fn integer_literals() {
        for text in [
            "123",
            "123i32",
            "123u32",
            "123_u32",
            "0xff",
            "0xff_u8",
            "0x01_f32",
            "0x01_e3",
            "0o70",
            "0o70_i16",
            "0b1111_1111_1001_0000",
            "0b1111_1111_1001_0000i64",
            "0b________1",
            "0usize",
            "128_i8",
            "256_u8",
            "5f32",
            "0invalidSuffix",
            "123AFB43",
            "0xAB_CD_EF_GH",
            "0b1111_f32",
            "0",
            "0_",
            "0B1",
            "0X1",
            "0O1",
            "0xE",
        ] {
            assert_one(text, Literal(Integer));
        }
        // "-1i8, for example, is analyzed as two tokens".
        assert_eq!(lex("-1i8"), [(Punct, "-"), (Literal(Integer), "1i8")]);
    }

    // spec: none - Rust Reference [lex.token.literal.float.syntax] and the
    // "Examples of floating-point literals"; footnote 2: "1_234.0E+18f64".
    #[test]
    fn float_literals() {
        for text in [
            "123.0f64",
            "0.1f64",
            "0.1f32",
            "12E+99_f64",
            "1_234.0E+18f64",
            "1e5",
            "1E5",
            "1.5e-3",
            "1e_5",
            "1_e5",
            "2.",
            "2.0",
            "2.0_",
        ] {
            assert_one(text, Literal(Float));
        }
        // "let x: f64 = 2.;"
        assert_eq!(lex("2.;"), [(Literal(Float), "2."), (Punct, ";")]);
        assert_eq!(lex("2. "), [(Literal(Float), "2."), (Whitespace, " ")]);
        assert_eq!(
            lex("(2.)"),
            [(Punct, "("), (Literal(Float), "2."), (Punct, ")")]
        );
    }

    // spec: none - Rust Reference [lex.token.literal.float.syntax]: "DEC_
    // LITERAL . !( . | _ | XID_Start )"; [lex.token.literal.float.suffix]:
    // "2.f64 would attempt to call a method named f64 on 2".
    #[test]
    fn a_period_after_an_integer_is_not_always_a_float() {
        assert_eq!(
            lex("1..2"),
            [
                (Literal(Integer), "1"),
                (Punct, ".."),
                (Literal(Integer), "2")
            ]
        );
        assert_eq!(
            lex("2.f64"),
            [(Literal(Integer), "2"), (Punct, "."), (Ident, "f64")]
        );
        assert_eq!(
            lex("1._x"),
            [(Literal(Integer), "1"), (Punct, "."), (Ident, "_x")]
        );
        assert_eq!(
            lex("1.é"),
            [(Literal(Integer), "1"), (Punct, "."), (Ident, "é")]
        );
        assert_eq!(
            lex("0x80.foo"),
            [(Literal(Integer), "0x80"), (Punct, "."), (Ident, "foo")]
        );
        assert_eq!(
            lex("0x1..2"),
            [
                (Literal(Integer), "0x1"),
                (Punct, ".."),
                (Literal(Integer), "2")
            ]
        );
        // The stated limit: a tuple index after a tuple index is a float.
        assert_eq!(
            lex("x.0.1"),
            [(Ident, "x"), (Punct, "."), (Literal(Float), "0.1")]
        );
    }

    // spec: none - Rust Reference [lex.token.literal.int.invalid.intro]:
    // "the tokenizer rejects them rather than splitting them into separate
    // tokens", with its eight examples; [lex.token.literal.float.
    // invalid-exponent] with its two.
    #[test]
    fn invalid_numbers_are_one_token() {
        for text in [
            "0b0102", "0o1279", "0x80.0", "0b101e", "0b", "0b_", "2em", "2.0em", "2e", "2.0e",
            "0o", "0x", "0x_", "0o8", "0b2", "0o7E", "0b1E", "0x80.", "0b1.", "0o7.5", "2e+",
            "2e-_", "0xg",
        ] {
            assert_eq!(
                lex(&format!("{text};")),
                [(bad(LexError::InvalidNumber), text), (Punct, ";")],
                "{text}"
            );
        }
        // Binary and octal digits out of range, at the boundary of the range.
        assert_one("0b1", Literal(Integer));
        assert_one("0o7", Literal(Integer));
        assert_one("0b9", bad(LexError::InvalidNumber));
        assert_one("0o9", bad(LexError::InvalidNumber));
        // RESERVED_FLOAT stands after a complete literal; where the digits
        // are missing, the period is no part of the invalid token.
        assert_eq!(
            lex("0x."),
            [(bad(LexError::InvalidNumber), "0x"), (Punct, ".")]
        );
    }

    // spec: none - Rust Reference [lex.token.punct.syntax]: the 52 entries
    // of PUNCTUATION, copied from the page in its order.
    #[test]
    fn every_punctuation_token_is_one_token() {
        let all = [
            "...", "..=", "<<=", ">>=", "!=", "%=", "&&", "&=", "*=", "+=", "-=", "->", "..", "/=",
            "::", "<-", "<<", "<=", "==", "=>", ">=", ">>", "^=", "|=", "||", "!", "#", "$", "%",
            "&", "(", ")", "*", "+", ",", "-", ".", "/", ":", ";", "<", "=", ">", "?", "@", "[",
            "]", "^", "{", "|", "}", "~",
        ];
        assert_eq!(all.len(), 52);
        for text in all {
            assert_one(text, Punct);
        }
    }

    // spec: none - Rust Reference [lex.token.punct.syntax]: the alternatives
    // are ordered longest first, so the longest entry that matches is taken.
    #[test]
    fn punctuation_takes_the_longest_match() {
        let puncts = |text| -> Vec<&str> {
            let lexed = lex(text);
            assert!(lexed.iter().all(|(kind, _)| *kind == Punct), "{lexed:?}");
            lexed.iter().map(|(_, text)| *text).collect()
        };
        assert_eq!(puncts("...."), ["...", "."]);
        assert_eq!(puncts("..=="), ["..=", "="]);
        assert_eq!(puncts("&&&"), ["&&", "&"]);
        assert_eq!(puncts("|||"), ["||", "|"]);
        assert_eq!(puncts("==>"), ["==", ">"]);
        assert_eq!(puncts("!=="), ["!=", "="]);
        assert_eq!(puncts(">>>="), [">>", ">="]);
        assert_eq!(puncts("<<<="), ["<<", "<="]);
        assert_eq!(puncts(":::"), ["::", ":"]);
        assert_eq!(puncts("->>"), ["->", ">"]);
        assert_eq!(puncts("#!["), ["#", "!", "["]);
        assert_eq!(lex("a::b"), [(Ident, "a"), (Punct, "::"), (Ident, "b")]);
    }

    // spec: none - Rust Reference [lex.token.syntax]: a character that
    // begins none of the alternatives of Token is no token.
    #[test]
    fn characters_that_begin_no_token_are_invalid_one_by_one() {
        let unknown = bad(LexError::UnknownChar);
        assert_eq!(lex("\\`"), [(unknown, "\\"), (unknown, "`")]);
        assert_one("\0", unknown);
        assert_one("\u{7f}", unknown);
    }

    // spec: none - Rust Reference [lex.token.reserved-prefix.syntax] and its
    // examples "accepted before the 2021 edition but rejected later":
    // "a#foo", "continue'foo", "match\"...\" {}", "'prefix#lt"; and those
    // "accepted in all editions". The token is the prefix (module
    // documentation).
    #[test]
    fn reserved_prefixes_are_invalid() {
        let reserved = bad(LexError::ReservedPrefix);
        assert_eq!(
            lex("a#foo"),
            [(reserved, "a"), (Punct, "#"), (Ident, "foo")]
        );
        assert_eq!(
            lex("continue'foo"),
            [(reserved, "continue"), (Lifetime, "'foo")]
        );
        assert_eq!(
            lex(r#"match"..." {}"#),
            [
                (reserved, "match"),
                (Literal(Str), r#""...""#),
                (Whitespace, " "),
                (Punct, "{"),
                (Punct, "}")
            ]
        );
        assert_eq!(
            lex("'prefix#lt"),
            [(reserved, "'prefix"), (Punct, "#"), (Ident, "lt")]
        );
        // `r#` opens a raw identifier only with one `#`: with two, `r` is an
        // identifier before a reserved guard.
        assert_eq!(
            lex("r##a"),
            [
                (Ident, "r"),
                (bad(LexError::ReservedGuard), "##"),
                (Ident, "a")
            ]
        );
        // Accepted in all editions.
        assert_eq!(
            lex_code("a #foo"),
            [(Ident, "a"), (Punct, "#"), (Ident, "foo")]
        );
        assert_eq!(
            lex_code("continue 'foo"),
            [(Ident, "continue"), (Lifetime, "'foo")]
        );
        assert_eq!(
            lex_code("'prefix #lt"),
            [(Lifetime, "'prefix"), (Punct, "#"), (Ident, "lt")]
        );
        // Only `b`, `c`, `r`, `br`, `cr` may stand before a double quote,
        // only `b` before a single one, only `r`, `br`, `cr` before `#`.
        assert_eq!(
            lex(r#"rb"x""#),
            [(reserved, "rb"), (Literal(Str), r#""x""#)]
        );
        assert_eq!(lex("c'x'"), [(reserved, "c"), (Literal(Char), "'x'")]);
        assert_eq!(lex("r'x'"), [(reserved, "r"), (Literal(Char), "'x'")]);
        assert_eq!(lex("b#x"), [(reserved, "b"), (Punct, "#"), (Ident, "x")]);
        assert_eq!(lex("c#x"), [(reserved, "c"), (Punct, "#"), (Ident, "x")]);
        assert_eq!(lex("br#x"), [(Ident, "br"), (Punct, "#"), (Ident, "x")]);
        assert_eq!(lex("cr#x"), [(Ident, "cr"), (Punct, "#"), (Ident, "x")]);
    }

    // spec: none - Rust Reference [lex.token.reserved-guards.syntax]:
    // "RESERVED_GUARDED_STRING_LITERAL → #+ STRING_LITERAL", "RESERVED_POUNDS
    // → #2.."; the token is the run of `#` (module documentation).
    #[test]
    fn reserved_guards_are_invalid() {
        let guard = bad(LexError::ReservedGuard);
        assert_one("##", guard);
        assert_one("####", guard);
        assert_eq!(
            lex(r##"#"foo"#"##),
            [(guard, "#"), (Literal(Str), r#""foo""#), (Punct, "#")]
        );
        assert_eq!(
            lex(r####"###"x""####),
            [(guard, "###"), (Literal(Str), r#""x""#)]
        );
        // An attribute is not a guard.
        assert_eq!(
            lex("#[a]"),
            [(Punct, "#"), (Punct, "["), (Ident, "a"), (Punct, "]")]
        );
        assert_eq!(lex("#a"), [(Punct, "#"), (Ident, "a")]);
    }

    // spec: none - Rust Reference [input.byte-order-mark]: "If the first
    // character in the sequence is U+FEFF (BYTE ORDER MARK), it is removed."
    #[test]
    fn byte_order_mark_is_a_token_only_at_the_start() {
        assert_eq!(
            lex("\u{feff}fn"),
            [(ByteOrderMark, "\u{feff}"), (Ident, "fn")]
        );
        assert_one("\u{feff}", ByteOrderMark);
        assert_eq!(
            lex("\u{feff}\u{feff}"),
            [
                (ByteOrderMark, "\u{feff}"),
                (bad(LexError::UnknownChar), "\u{feff}")
            ]
        );
    }

    // spec: none - Rust Reference [shebang.syntax]: "#! !( ( WHITESPACE |
    // LINE_COMMENT | SHEBANG_BLOCK_COMMENT )* [ ) ~LF* ( LF | EOF )", and
    // the example "#!/usr/bin/env rustx"; [input.shebang.removal] follows
    // the removal of the byte order mark.
    #[test]
    fn shebang_line_is_one_token_and_an_inner_attribute_is_not_one() {
        assert_eq!(
            lex("#!/usr/bin/env rustx\nfn"),
            [
                (Shebang, "#!/usr/bin/env rustx"),
                (Whitespace, "\n"),
                (Ident, "fn")
            ]
        );
        assert_eq!(
            lex("#!/bin/x\r\nfn"),
            [(Shebang, "#!/bin/x"), (Whitespace, "\r\n"), (Ident, "fn")]
        );
        assert_one("#!", Shebang);
        assert_one("#!a [b]", Shebang);
        assert_eq!(
            lex("\u{feff}#!/bin/x"),
            [(ByteOrderMark, "\u{feff}"), (Shebang, "#!/bin/x")]
        );
        // An inner attribute, also with whitespace and comments before `[`.
        assert_eq!(
            lex("#![a]"),
            [
                (Punct, "#"),
                (Punct, "!"),
                (Punct, "["),
                (Ident, "a"),
                (Punct, "]")
            ]
        );
        assert_eq!(
            lex("#! \n/*c*/ //d\n[a]"),
            [
                (Punct, "#"),
                (Punct, "!"),
                (Whitespace, " \n"),
                (BlockComment, "/*c*/"),
                (Whitespace, " "),
                (LineComment, "//d"),
                (Whitespace, "\n"),
                (Punct, "["),
                (Ident, "a"),
                (Punct, "]")
            ]
        );
        // A doc comment is not skipped when looking for the `[`.
        assert_one("#!/** d */[a]", Shebang);
        assert_eq!(
            lex("#!/// d\n[a]"),
            [
                (Shebang, "#!/// d"),
                (Whitespace, "\n"),
                (Punct, "["),
                (Ident, "a"),
                (Punct, "]")
            ]
        );
        assert_one("#!/* never closed [a]", Shebang);
        // Only the first line can be one.
        assert_eq!(
            lex("\n#!/x"),
            [
                (Whitespace, "\n"),
                (Punct, "#"),
                (Punct, "!"),
                (Punct, "/"),
                (Ident, "x")
            ]
        );
    }

    // spec: none - the module's own definition of trivia (documentation of
    // `TokenKind::is_trivia`): doc comments are attributes
    // ([comments.doc.attributes]) and are therefore not trivia.
    #[test]
    fn trivia_is_whitespace_and_comments_but_not_doc_comments() {
        let text =
            "\u{feff}#!/x\n// c\n/* c */ /// d\n//! d\n/** d */ /*! d */ a 'a 1 \"s\" + ` r#a";
        let code: Vec<(TokenKind, &str)> = lex(text)
            .into_iter()
            .filter(|(kind, _)| !kind.is_trivia())
            .collect();
        assert_eq!(
            code,
            [
                (OuterLineDoc, "/// d"),
                (InnerLineDoc, "//! d"),
                (OuterBlockDoc, "/** d */"),
                (InnerBlockDoc, "/*! d */"),
                (Ident, "a"),
                (Lifetime, "'a"),
                (Literal(Integer), "1"),
                (Literal(Str), "\"s\""),
                (Punct, "+"),
                (bad(LexError::UnknownChar), "`"),
                (RawIdent, "r#a"),
            ]
        );
    }

    // spec: none - house style: every error type prints a message a person
    // can act on; the texts are this module's own.
    #[test]
    fn lex_errors_print_what_is_wrong() {
        let texts = [
            (
                LexError::UnterminatedBlockComment,
                "block comment without `*/`",
            ),
            (LexError::UnterminatedString, "string without closing quote"),
            (
                LexError::UnterminatedChar,
                "quote that opens neither a character nor a lifetime",
            ),
            (
                LexError::MalformedChar,
                "lifetime directly followed by a quote",
            ),
            (LexError::InvalidNumber, "invalid number"),
            (LexError::TooManyHashes, "raw string with more than 255 `#`"),
            (LexError::ReservedPrefix, "reserved prefix"),
            (LexError::ReservedRawIdentifier, "reserved raw identifier"),
            (LexError::ReservedGuard, "reserved guard"),
            (LexError::UnknownChar, "character that begins no token"),
        ];
        for (error, text) in texts {
            assert_eq!(error.to_string(), text);
        }
    }

    /// The invariant of `tokens`: the spans tile the text.
    fn assert_tiles(text: &str, what: &str) {
        let mut at = 0;
        let mut joined = String::new();
        for token in tokens(text) {
            assert_eq!(token.span.start, at, "{what}: gap or overlap at {at}");
            assert!(token.span.end > at, "{what}: empty token at {at}");
            let part = text
                .get(token.span.start..token.span.end)
                .unwrap_or_else(|| panic!("{what}: span {:?} splits a character", token.span));
            joined.push_str(part);
            at = token.span.end;
        }
        assert_eq!(at, text.len(), "{what}: the tokens stop at {at}");
        assert_eq!(joined, text, "{what}");
    }

    /// Text with every kind of token, well-formed and not.
    const SAMPLE: &str = concat!(
        "\u{feff}#!/usr/bin/env x\r\n",
        "//! inner\n/// outer\n/* a /* b */ c */ /** d */ /*! e */\n",
        "#[test]\npub(crate) fn f<'a, T: 'a>(x: &'a T) -> u8 { 'l: loop { break 'l; } }\n",
        "use a::{b, c as d, e::*};\n",
        "let s = (\"a\\\"b\", r#\"c\"d\"#, b\"e\", br##\"f\"#g\"##, c\"h\", cr\"i\", 'j', b'k', '\\'', '\\u{41}');\n",
        "let n = [1, 0x1f, 0o17, 0b11, 1.5, 2., 1e9, 1_000u64, 0b12, 2em, 0x1.0, x.0.1, 1..2];\n",
        "r#try Москва 東京 e\u{301} \u{1f980} _ a#b c'd' e\"f\" ## #\"g\"# 'ab' 'r#self r#crate\n",
        "<<= >>= ... ..= -> => :: <- \\ ` \u{a0} \u{200d} \u{0}\t\u{2028}\n",
        "'\\u{41 '\\ b' ' '' \"\\",
    );

    // spec: none - phase plan E0, 4.1: "span round trip", and 4.3: "`rustlex`
    // spans tile the input". The property harness does not exist before step
    // A5, so the inputs are written out: the sample, every prefix of it (so
    // that every construct is also seen cut off), and every suffix.
    #[test]
    fn spans_tile_hand_written_text() {
        assert_tiles("", "empty");
        assert_tiles(SAMPLE, "sample");
        for (at, _) in SAMPLE.char_indices() {
            assert_tiles(&SAMPLE[..at], &format!("prefix {at}"));
            assert_tiles(&SAMPLE[at..], &format!("suffix {at}"));
        }
        for text in [
            "/*",
            "/**",
            "/*!",
            "r",
            "r#",
            "r##",
            "r#\"",
            "br",
            "br#",
            "b'",
            "b\"",
            "c\"",
            "cr#\"",
            "'",
            "'\\",
            "\"",
            "\"\\",
            "0x",
            "0b",
            "1e",
            "1e+",
            "1.",
            "#",
            "#!",
            "#![",
            "\u{feff}",
            "\r",
            "\r\n",
            "//\r",
            "é",
            "'é",
            "'é'",
            "\u{1f980}'",
        ] {
            assert_tiles(text, text);
        }
    }

    /// Every `.rs` file below `dir`, sorted.
    fn rust_files(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("{}: {error}", dir.display()))
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                rust_files(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
    }

    /// The workspace's own sources: everything under `tools/`.
    fn workspace_sources() -> Vec<(String, String)> {
        let tools = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let mut files = Vec::new();
        rust_files(&tools, &mut files);
        files
            .into_iter()
            .map(|path| {
                let text = std::fs::read_to_string(&path).unwrap();
                (path.display().to_string(), text)
            })
            .collect()
    }

    // spec: none - phase plan E0, 4.1: "span round trip", on the workspace's
    // own sources. They compile, so they also hold no invalid token; that is
    // a fact about the files, known from the compiler, not from this code.
    #[test]
    fn spans_tile_the_workspace_sources_and_none_has_an_invalid_token() {
        let sources = workspace_sources();
        // This file and the other testkit modules at the least.
        assert!(sources.len() >= 6, "{} files", sources.len());
        assert!(sources.iter().any(|(path, _)| path.ends_with("rustlex.rs")));
        for (path, text) in &sources {
            assert_tiles(text, path);
            for token in tokens(text) {
                assert!(
                    !matches!(token.kind, Invalid(_)),
                    "{path}: {:?} {:?}",
                    token.kind,
                    token.span.text(text)
                );
            }
        }
    }

    // spec: none - the task's requirement: run time linear in the input.
    // Each text is 200,000 repetitions of something a careless scanner
    // rereads; a quadratic scanner would need 4 * 10^10 steps and not finish.
    // The assertions are on the result, not on time.
    #[test]
    fn pathological_repetitions_are_read_in_one_pass() {
        let n = 200_000;
        assert_eq!(tokens(&"'".repeat(n)).len(), n);
        assert_eq!(tokens(&"\\".repeat(n)).len(), n);
        // `r` then a run of `#` with no quote: an identifier and one guard.
        assert_eq!(tokens(&format!("r{}", "#".repeat(n))).len(), 2);
        // An unterminated raw string full of quotes with too few `#`.
        assert_eq!(tokens(&format!("r##\"{}", "\"#".repeat(n))).len(), 1);
        assert_eq!(tokens(&"/*".repeat(n)).len(), 1);
        // `r#r`, `#`, `r#r`, `#`, ...
        assert_eq!(tokens(&"r#".repeat(n)).len(), n);
        assert_eq!(tokens(&"0x".repeat(n)).len(), 1);
        // `1.1`, `.`, `1.1`, `.`, ...
        assert_eq!(tokens(&"1.".repeat(n)).len(), n);
        assert_eq!(tokens(&"#!".repeat(n)).len(), 1);
        // `'a'a`, a character literal with the suffix `a`, over and over.
        assert_eq!(tokens(&"'a".repeat(n)).len(), n / 2);
    }

    /// The paths of `text`, each written out as `::a::b::* as c`.
    fn flat(text: &str) -> Vec<String> {
        let paths = use_paths(text).unwrap_or_else(|error| panic!("{text:?}: {error}"));
        paths
            .iter()
            .map(|path| {
                let mut written = String::new();
                if path.global {
                    written.push_str("::");
                }
                written.push_str(&path.segments.join("::"));
                if path.glob {
                    if !path.segments.is_empty() {
                        written.push_str("::");
                    }
                    written.push('*');
                }
                if let Some(alias) = path.alias {
                    written.push_str(" as ");
                    written.push_str(alias);
                }
                written
            })
            .collect()
    }

    /// The error of `text`: its kind and the span.
    fn use_error(text: &str) -> (UseErrorKind, usize, usize) {
        match use_paths(text) {
            Ok(paths) => panic!("{text:?}: no error, but {paths:?}"),
            Err(error) => (error.kind, error.span.start, error.span.end),
        }
    }

    // spec: none - The Rust Reference 1.100.1, [items.use.syntax]: `UseTree`
    // is a `SimplePath`. Flattening case 1.
    #[test]
    fn use_of_a_simple_path() {
        assert_eq!(flat("use a;"), ["a"]);
        assert_eq!(flat("use a::b::c;"), ["a::b::c"]);
    }

    // spec: none - Reference, [items.use.forms-multiple]: "Simultaneously
    // binding a list of paths with a common prefix, using the brace syntax".
    // Flattening case 2.
    #[test]
    fn use_group_gives_one_path_for_each_member() {
        assert_eq!(flat("use a::{b, c};"), ["a::b", "a::c"]);
    }

    // spec: none - Reference, [items.use.forms-nesting]: "Nesting groups and
    // globs". Flattening case 3.
    #[test]
    fn use_groups_nest() {
        assert_eq!(
            flat("use a::{b::{c, d}, e};"),
            ["a::b::c", "a::b::d", "a::e"]
        );
    }

    // spec: none - Reference, [items.use.self.intro]: `self` in a group
    // binds "the common parent module". Flattening case 4.
    #[test]
    fn use_self_in_a_group_names_the_parent() {
        assert_eq!(flat("use a::{self, b};"), ["a", "a::b"]);
        assert_eq!(
            flat("use std::collections::hash_map::{self, HashMap};"),
            [
                "std::collections::hash_map",
                "std::collections::hash_map::HashMap"
            ]
        );
    }

    // spec: none - Reference, [items.use.self.trailing]: a path ending in
    // `::self` is the same as the path with `::{self}`. Flattening case 5.
    #[test]
    fn use_trailing_self_names_the_segment_before_it() {
        assert_eq!(flat("use a::b::self;"), ["a::b"]);
    }

    // spec: none - Reference, [items.use.forms-glob]. Flattening case 6.
    #[test]
    fn use_glob() {
        assert_eq!(flat("use a::*;"), ["a::*"]);
        assert_eq!(flat("use a::{b::*, c};"), ["a::b::*", "a::c"]);
    }

    // spec: none - Reference, [items.use.forms-as] and [items.use.as]
    // (underscore imports). Flattening case 7.
    #[test]
    fn use_alias() {
        assert_eq!(flat("use a::b as c;"), ["a::b as c"]);
        assert_eq!(flat("use a::B as _;"), ["a::B as _"]);
    }

    // spec: none - Reference, [items.use.syntax]: each member of a group is
    // a `UseTree` of its own. Flattening case 8.
    #[test]
    fn use_group_with_alias_glob_and_renamed_self() {
        assert_eq!(
            flat("use a::{b as c, d::*, self as e};"),
            ["a::b as c", "a::d::*", "a as e"]
        );
    }

    // spec: none - Reference, [items.use.syntax]: `SimplePath` may begin
    // with `::`, and so may a group. Flattening case 9.
    #[test]
    fn use_with_leading_colons() {
        assert_eq!(flat("use ::a::b;"), ["::a::b"]);
        assert_eq!(flat("use ::{a, b::c};"), ["::a", "::b::c"]);
    }

    // spec: none - Reference, [items.use.path.intro]: paths may begin with
    // `crate`, `self`, `super`. Flattening case 10.
    #[test]
    fn use_of_crate_super_and_self_paths() {
        assert_eq!(flat("use crate::a::b;"), ["crate::a::b"]);
        assert_eq!(flat("use super::super::a;"), ["super::super::a"]);
        assert_eq!(flat("use self::a;"), ["self::a"]);
        // `self` alone is the first segment, not a name for one before it.
        assert_eq!(flat("use self as a;"), ["self as a"]);
        assert_eq!(flat("use super::*;"), ["super::*"]);
    }

    // spec: none - Reference, [items.use.visibility.intro]: `pub use`. The
    // path inside `pub(in ...)` is not an import. Flattening case 11.
    #[test]
    fn use_after_a_visibility() {
        assert_eq!(
            flat("pub use a::b; pub(crate) use c::d; pub(in crate::x) use e;"),
            ["a::b", "c::d", "e"]
        );
    }

    // spec: none - Reference, [items.use.syntax]: a group may end in a
    // comma; [items.use.multiple-syntax.empty]: "An empty brace does not
    // import anything". Flattening case 12.
    #[test]
    fn use_trailing_comma_and_empty_group() {
        assert_eq!(flat("use a::{b, c,};"), ["a::b", "a::c"]);
        assert_eq!(flat("use a::{};"), [""; 0]);
        assert_eq!(flat("use a::{b::{}, c};"), ["a::c"]);
        assert_eq!(flat("use {};"), [""; 0]);
    }

    // spec: none - Reference, [items.use.syntax]: a group needs no path
    // before it. A `::` on one member does not pass to the next.
    // Flattening case 13.
    #[test]
    fn use_group_without_a_prefix() {
        assert_eq!(flat("use {a, b::c};"), ["a", "b::c"]);
        assert_eq!(flat("use {::a, b};"), ["::a", "b"]);
    }

    // spec: none - Reference, [items.use.syntax]: `( SimplePath? :: )? *`.
    // Flattening case 14.
    #[test]
    fn use_of_a_glob_alone() {
        assert_eq!(flat("use *;"), ["*"]);
        assert_eq!(flat("use ::*;"), ["::*"]);
    }

    // spec: none - Reference, [ident.raw.intro]: a raw identifier is an
    // identifier; the segment is reported as written. Flattening case 15.
    #[test]
    fn use_with_raw_identifiers() {
        assert_eq!(flat("use r#try::a as r#fn;"), ["r#try::a as r#fn"]);
    }

    // spec: none - Reference, [lex.token.intro] with [whitespace] and
    // [comments]: whitespace and comments stand between any two tokens.
    // Flattening case 16.
    #[test]
    fn use_with_comments_and_line_breaks_inside() {
        assert_eq!(
            flat("use a :: /* x */ {\n    b, // y\n    c\n} ;"),
            ["a::b", "a::c"]
        );
    }

    // spec: none - Reference, [items.use.intro]: use declarations appear in
    // modules and blocks. Flattening case 17.
    #[test]
    fn use_declarations_are_found_wherever_they_stand() {
        assert_eq!(
            flat("use a; fn f() { use b::c; } mod m { use super::d; } m! { use e; }"),
            ["a", "b::c", "super::d", "e"]
        );
    }

    // spec: none - Reference, [items.use.syntax]: a member of a group may
    // itself be a group without a path. Flattening case 18.
    #[test]
    fn use_group_directly_inside_a_group() {
        assert_eq!(flat("use a::{{b, c}, d};"), ["a::b", "a::c", "a::d"]);
    }

    // spec: none - Reference, [bound.use]: `use<..>` is a bound, not a
    // declaration; [lex.token]: text in literals and comments is no token;
    // `r#use` is a raw identifier, not the keyword.
    #[test]
    fn use_that_is_no_declaration_gives_no_path() {
        assert_eq!(flat("fn f<'a, T>() -> impl Sized + use<'a, T> {}"), [""; 0]);
        assert_eq!(flat("let s = \"use a;\"; // use b;\n/* use c; */"), [""; 0]);
        assert_eq!(flat("let r#use = 1;"), [""; 0]);
        assert_eq!(flat(""), [""; 0]);
    }

    // spec: none - Reference, [macro.decl.hygiene.crate]: `$crate` begins a
    // path in a macro's body; this module keeps it as one segment.
    #[test]
    fn use_with_a_macro_variable() {
        assert_eq!(flat("use $crate::a;"), ["$crate::a"]);
    }

    // spec: none - phase plan E0, 2.2: byte spans. Offsets counted by hand
    // in `pub use a::{b, c as d};` (23 bytes): `use` at 4, `b` at 12,
    // `c as d` at 15..21.
    #[test]
    fn use_paths_carry_the_spans_of_declaration_and_leaf() {
        let span = |start, end| Span { start, end };
        assert_eq!(
            use_paths("pub use a::{b, c as d};"),
            Ok(vec![
                UsePath {
                    global: false,
                    segments: vec!["a", "b"],
                    glob: false,
                    alias: None,
                    decl: span(4, 23),
                    leaf: span(12, 13),
                },
                UsePath {
                    global: false,
                    segments: vec!["a", "c"],
                    glob: false,
                    alias: Some("d"),
                    decl: span(4, 23),
                    leaf: span(15, 21),
                },
            ])
        );
        // `self` left out of the segments is still the leaf; `*` is one too.
        let paths = use_paths("use ::a::{self, *};").unwrap();
        assert_eq!(
            paths,
            [
                UsePath {
                    global: true,
                    segments: vec!["a"],
                    glob: false,
                    alias: None,
                    decl: span(0, 19),
                    leaf: span(10, 14),
                },
                UsePath {
                    global: true,
                    segments: vec!["a"],
                    glob: true,
                    alias: None,
                    decl: span(0, 19),
                    leaf: span(16, 17),
                },
            ]
        );
    }

    // spec: none - Reference, [items.use.syntax], read the other way: what
    // the grammar does not derive is an error. Offsets counted by hand.
    #[test]
    fn use_declarations_outside_the_grammar_are_errors() {
        use UseErrorKind::*;
        assert_eq!(use_error("use a"), (UnexpectedEnd, 0, 3));
        assert_eq!(use_error("use"), (UnexpectedEnd, 0, 3));
        assert_eq!(use_error("x; use a::{b"), (UnexpectedEnd, 3, 6));
        assert_eq!(use_error("use a b;"), (UnexpectedToken, 6, 7));
        assert_eq!(use_error("use a::;"), (UnexpectedToken, 7, 8));
        assert_eq!(use_error("use a::{b;"), (UnexpectedToken, 9, 10));
        assert_eq!(use_error("use a};"), (UnexpectedToken, 5, 6));
        assert_eq!(use_error("use a as;"), (UnexpectedToken, 8, 9));
        assert_eq!(use_error("use a::{,};"), (UnexpectedToken, 8, 9));
        assert_eq!(use_error("use a::{b}c;"), (UnexpectedToken, 10, 11));
        assert_eq!(use_error("use \"a\";"), (UnexpectedToken, 4, 7));
        assert_eq!(use_error("use a::{::b};"), (UnexpectedToken, 8, 10));
        assert_eq!(use_error("use ::::a;"), (UnexpectedToken, 6, 8));
        assert_eq!(use_error("use ::{::a};"), (UnexpectedToken, 7, 9));
        assert_eq!(use_error("use $ crate::a;"), (UnexpectedToken, 4, 5));
        assert_eq!(use_error("use ;"), (UnexpectedToken, 4, 5));
        assert_eq!(use_error("use a,b;"), (UnexpectedToken, 5, 6));
        assert_eq!(use_error("use * as a;"), (UnexpectedToken, 6, 8));
        assert_eq!(use_error("use a as b::c;"), (UnexpectedToken, 10, 12));
        assert_eq!(use_error("use $;"), (UnexpectedToken, 4, 5));
        // A doc comment is not trivia and has no place in a declaration.
        assert_eq!(use_error("use a::{/// d\nb};"), (UnexpectedToken, 8, 13));
        // The first error ends the reading, also after good declarations.
        assert_eq!(
            use_error("use a; use b c; use d;"),
            (UnexpectedToken, 13, 14)
        );
    }

    // spec: none - house style: every error type prints a message a person
    // can act on; the texts are this module's own.
    #[test]
    fn use_errors_print_what_is_wrong_and_where() {
        let print = |text| {
            use_paths(text)
                .map(|_| ())
                .map_err(|error| error.to_string())
        };
        assert_eq!(
            print("use a b;"),
            Err("unexpected token in a `use` declaration at byte 6".to_string())
        );
        assert_eq!(
            print("  use a"),
            Err("`use` declaration without `;` at byte 2".to_string())
        );
        assert_eq!(
            print(&format!("use a{};", "::a".repeat(64))),
            Err("`use` path of more than 64 segments at byte 196".to_string())
        );
    }

    // spec: none - this module's limit MAX_USE_SEGMENTS = 64, at the
    // boundary: 64 segments pass, the 65th is refused, whether written in a
    // row or through groups. In `use a::a::...`, segment k (from 1) begins
    // at byte 4 + 3 * (k - 1), so the 65th at 196; in `use a::{a::{...`
    // segment k begins at 4 + 4 * (k - 1), so the 65th at 260.
    #[test]
    fn use_path_takes_at_most_64_segments() {
        assert_eq!(MAX_USE_SEGMENTS, 64);
        let row = |n: usize| format!("use a{};", "::a".repeat(n - 1));
        assert_eq!(flat(&row(64)), [["a"; 64].join("::")]);
        assert_eq!(use_error(&row(65)), (UseErrorKind::PathTooLong, 196, 197));
        let nested = |n: usize| format!("use {}a{};", "a::{".repeat(n - 1), "}".repeat(n - 1));
        assert_eq!(flat(&nested(64)), [["a"; 64].join("::")]);
        assert_eq!(
            use_error(&nested(65)),
            (UseErrorKind::PathTooLong, 260, 261)
        );
    }

    // spec: none - the task's requirements: no recursion on input depth,
    // and linear time. 100,000 nested groups would overflow the stack of a
    // recursive reader; 100,000 members under a prefix of 64 segments would
    // take a reader that rereads the prefix 6.4 million steps, which is
    // fine, and one that rereads the list 10^10, which is not.
    #[test]
    fn use_groups_nest_deeply_and_lists_are_long() {
        let n = 100_000;
        let deep = format!("use {}a{};", "{".repeat(n), "}".repeat(n));
        assert_eq!(flat(&deep), ["a"]);
        let long = format!("use a::{{{}}};", "b, ".repeat(n));
        let paths = use_paths(&long).unwrap();
        assert_eq!(paths.len(), n);
        assert!(paths.iter().all(|path| path.segments == ["a", "b"]));
        // Unclosed, deep: an error, not a hang.
        let open = format!("use {}", "{".repeat(n));
        assert_eq!(use_error(&open), (UseErrorKind::UnexpectedEnd, 0, 3));
    }

    /// The items of `text`.
    fn read(text: &str) -> Items<'_> {
        items(text).unwrap_or_else(|error| panic!("{text:?}: {error}"))
    }

    /// Name, whole text and body text of every function.
    fn functions(text: &str) -> Vec<(&str, &str, Option<&str>)> {
        read(text)
            .functions
            .iter()
            .map(|function| {
                (
                    function.name,
                    function.span.text(text).unwrap(),
                    function.body.map(|body| body.text(text).unwrap()),
                )
            })
            .collect()
    }

    /// The text of each attribute of the function called `name`.
    fn attributes<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
        let found = read(text);
        let function = found
            .functions
            .iter()
            .find(|function| function.name == name)
            .unwrap_or_else(|| panic!("no function {name}"));
        function
            .attributes
            .iter()
            .map(|span| span.text(text).unwrap())
            .collect()
    }

    // spec: none - phase plan E0, 2.2: "functions with their attributes and
    // bodies by brace matching". Offsets counted by hand: `fn a() {}` is
    // bytes 0..9 with `{` at 7; `fn b(x: u8) -> u8 { x }` is 23 bytes from
    // 10, with `{` its 19th.
    #[test]
    fn functions_have_a_span_and_a_body() {
        let text = "fn a() {}\nfn b(x: u8) -> u8 { x }\n";
        let span = |start, end| Span { start, end };
        assert_eq!(
            items(text),
            Ok(Items {
                functions: vec![
                    Function {
                        name: "a",
                        attributes: vec![],
                        span: span(0, 9),
                        body: Some(span(7, 9)),
                        test: false,
                        cfg_test: false,
                        module: None,
                    },
                    Function {
                        name: "b",
                        attributes: vec![],
                        span: span(10, 33),
                        body: Some(span(28, 33)),
                        test: false,
                        cfg_test: false,
                        module: None,
                    },
                ],
                modules: vec![],
            })
        );
        assert_eq!(items(""), Ok(Items::default()));
        assert_eq!(items("\"fn f() {}\" // fn g() {}"), Ok(Items::default()));
    }

    // spec: none - The Rust Reference 1.100.1, [attributes.outer] and
    // [comments.doc]: outer attributes and outer doc comments before an item
    // belong to it; phase plan E0, 2.2: "functions with their attributes".
    #[test]
    fn function_carries_its_attributes_and_doc_comments() {
        let text = "/// Doc.\n#[inline]\n/** More. */\n#[must_use]\npub fn f() -> u8 { 1 }";
        assert_eq!(functions(text), [("f", text, Some("{ 1 }"))]);
        assert_eq!(
            attributes(text, "f"),
            ["/// Doc.", "#[inline]", "/** More. */", "#[must_use]"]
        );
        // Comments between them are no part of the list, and nested
        // brackets end where they match.
        let text = "#[a(b[c], \"]\")] // why\n#[d]\nfn g() {}";
        assert_eq!(attributes(text, "g"), ["#[a(b[c], \"]\")]", "#[d]"]);
        assert_eq!(functions(text), [("g", text, Some("{}"))]);
    }

    // spec: none - Reference, [items.fn.syntax]: `FunctionQualifiers` are
    // `const`, `async`, `safe`/`unsafe` and `extern` with an ABI;
    // [vis.syntax]: `pub` with a parenthesised scope. The function begins at
    // the first of them.
    #[test]
    fn function_begins_at_its_first_qualifier() {
        assert_eq!(
            functions("struct S; pub(crate) const unsafe extern \"C\" fn g() {}"),
            [(
                "g",
                "pub(crate) const unsafe extern \"C\" fn g() {}",
                Some("{}")
            )]
        );
        assert_eq!(
            functions("x!(); pub(in crate::a) async fn h() {} default fn i() {}"),
            [
                ("h", "pub(in crate::a) async fn h() {}", Some("{}")),
                ("i", "default fn i() {}", Some("{}")),
            ]
        );
        assert_eq!(
            functions("unsafe extern r\"C\" fn j() {}"),
            [("j", "unsafe extern r\"C\" fn j() {}", Some("{}"))]
        );
    }

    // spec: none - Reference, [attributes.outer]: an attribute applies to
    // the thing that follows it, so one before another item is not the
    // function's.
    #[test]
    fn attributes_of_other_items_are_not_the_functions() {
        let text = "#[derive(Debug)] struct S; fn h() {}";
        assert_eq!(functions(text), [("h", "fn h() {}", Some("{}"))]);
        assert_eq!(attributes(text, "h"), [""; 0]);
        let text = "/// X\n#[a] pub const X: u8 = 1; fn k() {}";
        assert_eq!(functions(text), [("k", "fn k() {}", Some("{}"))]);
        assert_eq!(attributes(text, "k"), [""; 0]);
        // An inner attribute is the enclosing item's.
        let text = "#![allow(x)] fn m() {}";
        assert_eq!(functions(text), [("m", "fn m() {}", Some("{}"))]);
        assert_eq!(attributes(text, "m"), [""; 0]);
    }

    // spec: none - phase plan E0, 2.2: "bodies by brace matching", on
    // tokens: a brace in a string, a character, a raw string or a comment
    // is no brace.
    #[test]
    fn braces_in_literals_and_comments_do_not_count() {
        let body = "{ let s = \"}\"; let c = '}'; /* } */ // }\n let r = r#\"}\"#; let l: &'static str = \"{\"; }";
        let text = format!("fn f() {body}\nfn g() {{}}");
        assert_eq!(
            functions(&text),
            [
                ("f", format!("fn f() {body}").as_str(), Some(body)),
                ("g", "fn g() {}", Some("{}")),
            ]
        );
    }

    // spec: none - phase plan E0, 4.1: "test-function discovery"; 6.3: the
    // tag scanner looks at "each function with `#[test]`", and the mutation
    // supplement (6.10) at what stands "outside tests". Reference,
    // [attributes.testing.test] and [cfg.test].
    #[test]
    fn test_functions_and_test_modules_are_marked() {
        let text = "\
#[test]
fn a() {}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn b() {}
    fn helper() {}
    mod inner { fn deep() {} }
}
fn c() {}
#[cfg(test)]
fn d() {}
mod plain { #[test] fn e() {} }
";
        let found = read(text);
        let marks: Vec<_> = found
            .functions
            .iter()
            .map(|f| {
                let module = f.module.map(|index| found.modules[index].name);
                (f.name, f.test, f.cfg_test, module)
            })
            .collect();
        assert_eq!(
            marks,
            [
                ("a", true, false, None),
                ("b", true, true, Some("tests")),
                ("helper", false, true, Some("tests")),
                ("deep", false, true, Some("inner")),
                ("c", false, false, None),
                ("d", false, true, None),
                ("e", true, false, Some("plain")),
            ]
        );
        let modules: Vec<_> = found
            .modules
            .iter()
            .map(|m| (m.name, m.cfg_test, m.parent))
            .collect();
        assert_eq!(
            modules,
            [
                ("tests", true, None),
                ("inner", true, Some(0)),
                ("plain", false, None)
            ]
        );
    }

    // spec: none - this module's decision, stated on `items`: a test is
    // `#[test]` exactly and test-only code `#[cfg(test)]` exactly, as
    // tokens.
    #[test]
    fn only_the_exact_attributes_mark_a_test() {
        let marks = |text| {
            let found = read(text);
            let f = found.functions.first().expect("one function");
            (f.test, f.cfg_test)
        };
        assert_eq!(marks("#[test] fn f() {}"), (true, false));
        assert_eq!(marks("# [ /* c */ test ]\nfn f() {}"), (true, false));
        assert_eq!(marks("#[test] #[ignore] fn f() {}"), (true, false));
        assert_eq!(marks("#[ignore] #[test] fn f() {}"), (true, false));
        assert_eq!(marks("#[test] #[cfg(test)] fn f() {}"), (true, true));
        assert_eq!(marks("#[cfg(test)] #[inline] fn f() {}"), (false, true));
        assert_eq!(marks("#[cfg ( test )] fn f() {}"), (false, true));
        assert_eq!(marks("fn f() {}"), (false, false));
        assert_eq!(marks("#[tokio::test] fn f() {}"), (false, false));
        assert_eq!(marks("#[test = \"x\"] fn f() {}"), (false, false));
        assert_eq!(marks("#[tests] fn f() {}"), (false, false));
        assert_eq!(marks("#[cfg_attr(x, test)] fn f() {}"), (false, false));
        assert_eq!(marks("#[cfg(not(test))] fn f() {}"), (false, false));
        assert_eq!(marks("#[cfg(all(test, unix))] fn f() {}"), (false, false));
        assert_eq!(marks("#[cfg(test, x)] fn f() {}"), (false, false));
        assert_eq!(marks("#[cfg(tests)] fn f() {}"), (false, false));
        assert_eq!(marks("#[cfg[test]] fn f() {}"), (false, false));
        assert_eq!(marks("#![cfg(test)] fn f() {}"), (false, false));
        assert_eq!(marks("#![test] fn f() {}"), (false, false));
        // The attribute of the item before is not this function's.
        assert_eq!(marks("#[test] struct S; fn f() {}"), (false, false));
        assert_eq!(marks("#[cfg(test)] mod m; fn f() {}"), (false, false));
    }

    // spec: none - Reference, [items.fn.syntax]: a function ends in a block
    // or in `;`; [items.traits] and [items.extern]: declarations without a
    // body.
    #[test]
    fn declarations_without_a_body_end_at_the_semicolon() {
        assert_eq!(
            functions(
                "trait T { fn a(&self); #[x] fn b(&self) -> u8 { 1 } }\n\
                 unsafe extern \"C\" { pub safe fn c(x: u8); }\n\
                 fn d() where [u8; 4]: Sized;"
            ),
            [
                ("a", "fn a(&self);", None),
                ("b", "#[x] fn b(&self) -> u8 { 1 }", Some("{ 1 }")),
                ("c", "pub safe fn c(x: u8);", None),
                ("d", "fn d() where [u8; 4]: Sized;", None),
            ]
        );
    }

    // spec: none - Reference, [type.fn-pointer.syntax]: `fn` in a type has
    // no name after it (a parameter name stands inside the parentheses);
    // [expr.closure]: closures have no `fn`.
    #[test]
    fn function_pointer_types_and_closures_are_no_functions() {
        let text = "type F = fn(u8) -> u8; \
                    fn f(g: fn() -> u8, h: impl Fn(u8), i: unsafe extern \"C\" fn(x: u8)) \
                    { let k: fn(u8) = |x| { x }; }";
        assert_eq!(
            functions(text),
            [(
                "f",
                "fn f(g: fn() -> u8, h: impl Fn(u8), i: unsafe extern \"C\" fn(x: u8)) \
                 { let k: fn(u8) = |x| { x }; }",
                Some("{ let k: fn(u8) = |x| { x }; }")
            )]
        );
    }

    // spec: none - Reference, [items.generics.const.argument]: a const
    // argument that is an expression stands in braces; [lex.token.punct]:
    // `>>` is one token. The body is the first brace outside the signature's
    // brackets of every kind.
    #[test]
    fn braces_inside_the_signature_are_not_the_body() {
        assert_eq!(
            functions("fn f() -> A<{ 1 + 2 }> { 3 }"),
            [("f", "fn f() -> A<{ 1 + 2 }> { 3 }", Some("{ 3 }"))]
        );
        assert_eq!(
            functions("fn g<T: Into<Vec<u8>>>(t: T) -> Option<Vec<T>> where T: Copy, { }"),
            [(
                "g",
                "fn g<T: Into<Vec<u8>>>(t: T) -> Option<Vec<T>> where T: Copy, { }",
                Some("{ }")
            )]
        );
        assert_eq!(
            functions("fn h(x: [u8; { 2 }]) -> [u8; { 2 }] { x }"),
            [(
                "h",
                "fn h(x: [u8; { 2 }]) -> [u8; { 2 }] { x }",
                Some("{ x }")
            )]
        );
        assert_eq!(
            functions("fn i<const N: usize = { 1 }>() -> A<B<{ N }>> { a < b }"),
            [(
                "i",
                "fn i<const N: usize = { 1 }>() -> A<B<{ N }>> { a < b }",
                Some("{ a < b }")
            )]
        );
        assert_eq!(
            functions("fn j() -> A<-1, { 2 }> { 0 } fn k() -> impl Fn() -> u8 { || 1 }"),
            [
                ("j", "fn j() -> A<-1, { 2 }> { 0 }", Some("{ 0 }")),
                ("k", "fn k() -> impl Fn() -> u8 { || 1 }", Some("{ || 1 }")),
            ]
        );
    }

    // spec: none - this module's rule for the body, on tokens that are no
    // Rust: `<<` opens two angle brackets, so one `>` leaves one open and
    // the brace after it is not the body. (In Rust, `<<` begins a qualified
    // path in a qualified path, `<<T as A>::B as C>::D`.)
    #[test]
    fn double_angle_bracket_counts_twice() {
        assert_eq!(
            functions("fn l() -> <<A>{ 1 }> { 2 }"),
            [("l", "fn l() -> <<A>{ 1 }> { 2 }", Some("{ 2 }"))]
        );
    }

    // spec: none - Reference, [attributes.outer]: an attribute applies to
    // the thing that follows it. Whatever token stands between an attribute
    // and `fn`, other than a qualifier, the attribute is not the
    // function's: a closing delimiter of each role, punctuation, an
    // identifier, a literal, a lifetime, a raw identifier.
    #[test]
    fn any_token_between_attribute_and_function_parts_them() {
        for text in [
            "m!(#[a]) fn f() {}",
            "fn x() { #[a] } fn f() {}",
            "mod m { #[a] } fn f() {}",
            "#[a] ; fn f() {}",
            "#[a] x fn f() {}",
            "#[a] 1 fn f() {}",
            "#[a] 'l fn f() {}",
            "#[a] r#x fn f() {}",
            "#[a] //! d\n fn f() {}",
        ] {
            assert_eq!(attributes(text, "f"), [""; 0], "{text}");
            let found = read(text);
            let f = found.functions.last().expect(text);
            assert_eq!(f.span.text(text), Some("fn f() {}"), "{text}");
        }
    }

    // spec: none - Reference, [items.fn] with [statement.item]: an item may
    // stand in a block; [items.associated.fn]: and in an `impl`.
    #[test]
    fn nested_and_associated_functions_are_found() {
        assert_eq!(
            functions("fn outer() { fn inner() {} inner(); }"),
            [
                (
                    "outer",
                    "fn outer() { fn inner() {} inner(); }",
                    Some("{ fn inner() {} inner(); }")
                ),
                ("inner", "fn inner() {}", Some("{}")),
            ]
        );
        let text = "impl S { #[must_use] pub const fn new() -> Self { S } fn r#try(&self) {} }";
        assert_eq!(
            functions(text),
            [
                (
                    "new",
                    "#[must_use] pub const fn new() -> Self { S }",
                    Some("{ S }")
                ),
                ("r#try", "fn r#try(&self) {}", Some("{}")),
            ]
        );
        assert_eq!(attributes(text, "new"), ["#[must_use]"]);
    }

    // spec: none - Reference, [items.mod.syntax]: `mod name;` or `mod name
    // { .. }`; this module lists the second form.
    #[test]
    fn inline_modules_have_a_span_and_a_body() {
        let text =
            "mod a; /// B\n#[cfg(test)] pub(crate) mod b { fn f() {} } fn g() {} let r#mod = 1;";
        let found = read(text);
        assert_eq!(found.modules.len(), 1);
        let module = &found.modules[0];
        assert_eq!(module.name, "b");
        assert_eq!(
            module.span.text(text),
            Some("/// B\n#[cfg(test)] pub(crate) mod b { fn f() {} }")
        );
        assert_eq!(module.body.text(text), Some("{ fn f() {} }"));
        let texts: Vec<_> = module.attributes.iter().map(|a| a.text(text)).collect();
        assert_eq!(texts, [Some("/// B"), Some("#[cfg(test)]")]);
        assert_eq!((module.cfg_test, module.parent), (true, None));
        let places: Vec<_> = found.functions.iter().map(|f| (f.name, f.module)).collect();
        assert_eq!(places, [("f", Some(0)), ("g", None)]);
        // After the module closes, the parent is current again.
        let found = read("mod a { mod b { fn x() {} } fn y() {} } fn z() {}");
        let places: Vec<_> = found.functions.iter().map(|f| (f.name, f.module)).collect();
        assert_eq!(places, [("x", Some(1)), ("y", Some(0)), ("z", None)]);
    }

    // spec: none - this module's stated limit (phase plan E0, 6.2: "code
    // produced by macros is invisible"): what is written is found, what is
    // only named is not.
    #[test]
    fn functions_written_inside_macros_are_found() {
        assert_eq!(
            functions("macro_rules! m { () => { fn made() {} }; } m!(fn x); m![fn y]; fn z() {}"),
            [
                ("made", "fn made() {}", Some("{}")),
                ("z", "fn z() {}", Some("{}")),
            ]
        );
        // The `fn x` that ended with its group does not wait for a brace or
        // a `;` in the next group either.
        assert!(functions("m!(fn x); n!({ 1 }); o!(2;);").is_empty());
    }

    // spec: none - the task's requirement that malformed input is an error,
    // not a guess: delimiters that do not match. Offsets counted by hand.
    #[test]
    fn delimiters_that_do_not_match_are_errors() {
        let span = |start, end| Span { start, end };
        assert_eq!(
            items("fn f() { )"),
            Err(ItemError::Mismatched {
                open: span(7, 8),
                close: span(9, 10)
            })
        );
        assert_eq!(
            items("#[a(] fn f() {}"),
            Err(ItemError::Mismatched {
                open: span(3, 4),
                close: span(4, 5)
            })
        );
        assert_eq!(items("}"), Err(ItemError::UnexpectedClose(span(0, 1))));
        assert_eq!(items("f(); ]"), Err(ItemError::UnexpectedClose(span(5, 6))));
        assert_eq!(items("fn f() { ("), Err(ItemError::Unclosed(span(9, 10))));
        assert_eq!(items("mod m {"), Err(ItemError::Unclosed(span(6, 7))));
        assert_eq!(items("#[a"), Err(ItemError::Unclosed(span(1, 2))));
        // A delimiter in a string is none.
        assert_eq!(items("f(\")\")").map(|found| found.functions.len()), Ok(0));
    }

    // spec: none - house style: every error type prints a message a person
    // can act on; the texts are this module's own.
    #[test]
    fn item_errors_print_what_is_wrong_and_where() {
        let print = |text| items(text).map(|_| ()).map_err(|error| error.to_string());
        assert_eq!(
            print(" }"),
            Err("closing delimiter at byte 1 without an opening one".to_string())
        );
        assert_eq!(
            print("fn f() { )"),
            Err("delimiter opened at byte 7 is closed by another kind at byte 9".to_string())
        );
        assert_eq!(
            print("fn f() {"),
            Err("delimiter opened at byte 7 is never closed".to_string())
        );
    }

    // spec: none - the task's requirements: no recursion on input depth,
    // and linear time. `fn f() ` is 7 bytes, so the body of 100,000 nested
    // blocks is 7..200007.
    #[test]
    fn blocks_nest_deeply_and_functions_are_many() {
        let n = 100_000;
        let deep = format!("fn f() {}{}", "{".repeat(n), "}".repeat(n));
        let found = read(&deep);
        assert_eq!(found.functions.len(), 1);
        assert_eq!(
            found.functions[0].body,
            Some(Span {
                start: 7,
                end: 200_007
            })
        );
        let many = "#[test] fn f() {} ".repeat(n);
        let found = read(&many);
        assert_eq!(found.functions.len(), n);
        assert!(
            found
                .functions
                .iter()
                .all(|f| f.test && f.attributes.len() == 1)
        );
        let nested = format!("{}{}", "mod m { fn f() {".repeat(n), "} }".repeat(n));
        let found = read(&nested);
        assert_eq!((found.functions.len(), found.modules.len()), (n, n));
        assert_eq!(found.modules[n - 1].parent, Some(n - 2));
        let open = "(".repeat(n);
        assert_eq!(
            items(&open),
            Err(ItemError::Unclosed(Span {
                start: n - 1,
                end: n
            }))
        );
    }

    // spec: none - phase plan E0, 4.1: "span round trip", for the readers
    // above the tokeniser, on the workspace's own sources: each reads, a
    // body is a brace pair inside its function, and this file's own first
    // test is found as a test in the module `tests`.
    #[test]
    fn workspace_sources_read_as_items_and_use_paths() {
        let sources = workspace_sources();
        assert!(!sources.is_empty());
        for (name, text) in &sources {
            let found = items(text).unwrap_or_else(|error| panic!("{name}: {error}"));
            for function in &found.functions {
                let whole = function.span.text(text).expect(name);
                assert!(whole.contains(function.name), "{name}");
                if let Some(body) = function.body {
                    let body_text = body.text(text).expect(name);
                    assert!(
                        body_text.starts_with('{') && body_text.ends_with('}'),
                        "{name}"
                    );
                    assert!(function.span.start <= body.start && body.end == function.span.end);
                }
            }
            if let Err(error) = use_paths(text) {
                panic!("{name}: {error}");
            }
        }
        let (_, this) = sources
            .iter()
            .find(|(name, _)| name.ends_with("rustlex.rs"))
            .expect("this file");
        let found = items(this).unwrap();
        let first = found
            .functions
            .iter()
            .find(|f| f.name == "spans_are_byte_offsets")
            .expect("the first test of this file");
        assert!(first.test && first.cfg_test);
        assert_eq!(
            first.module.map(|index| found.modules[index].name),
            Some("tests")
        );
        let tokens_fn = found
            .functions
            .iter()
            .find(|f| f.name == "tokens")
            .expect("tokens");
        assert!(!tokens_fn.test && !tokens_fn.cfg_test && tokens_fn.module.is_none());
        assert!(tokens_fn.attributes.len() >= 3, "its doc comment lines");
    }

    /// The invariant of `tokens` as a result: the spans tile the text.
    /// (`assert_tiles` says the same with assertions.)
    fn tiles(text: &str) -> Result<(), String> {
        let mut at = 0;
        for token in tokens(text) {
            let Span { start, end } = token.span;
            if start != at {
                return Err(format!("gap or overlap at {at}: {token:?}"));
            }
            if end <= start {
                return Err(format!("empty token at {at}: {token:?}"));
            }
            if text.get(start..end).is_none() {
                return Err(format!("a span splits a character: {token:?}"));
            }
            at = end;
        }
        if at != text.len() {
            return Err(format!("the tokens stop at {at} of {}", text.len()));
        }
        Ok(())
    }

    // spec: none - phase plan E0, 2.2: "`tokens(&str) -> Vec<Token>`, total,
    // with byte spans that tile the text", and 4.6: "`rustlex` spans tile
    // the input". The text is up to 16 generated pieces, each the beginning,
    // the end or the inside of some token, so that most texts are not Rust:
    // quotes that do not close, comments that do not end, prefixes without
    // their literal, characters of one to four bytes.
    #[test]
    fn spans_tile_generated_text() {
        const PIECES: [&str; 44] = [
            "a",
            " ",
            "\n",
            "\"",
            "'",
            "\\",
            "/",
            "*",
            "#",
            "!",
            "[",
            "r",
            "b",
            "c",
            "0",
            "x",
            ".",
            "e",
            "_",
            "+",
            "<",
            "=",
            ":",
            "é",
            "\u{1f980}",
            "\u{feff}",
            "\r",
            "\u{2028}",
            "\u{0}",
            "\u{301}",
            "//",
            "/*",
            "*/",
            "r#\"",
            "\"#",
            "'a",
            "b'",
            "1e",
            "0b",
            "..",
            "#!",
            "///",
            "/**",
            "u8",
        ];
        crate::prop::check(
            "rustlex_spans_tile",
            crate::prop::cases(),
            |source| {
                source
                    .list(16, |s| s.pick(&PIECES).copied().unwrap_or("a"))
                    .concat()
            },
            |text| tiles(text),
        );
    }
    // ----- Small cases, cheap enough to run for every mutant -----------

    // spec: none - The Rust Reference 1.100.1, [shebang.syntax]: `#!` is a
    // shebang unless what follows, after whitespace and comments that are
    // not doc comments, is `[`. A doc comment ends the skipping where it
    // begins, so the `[` after `/** x */` does not count.
    #[test]
    fn a_shebang_is_told_from_an_inner_attribute_after_whitespace_and_doc_comments() {
        assert_eq!(lex("#!x")[0], (Shebang, "#!x"));
        assert_eq!(lex("#! [")[0], (Punct, "#"));
        assert_eq!(lex("#!/** x */[")[0], (Shebang, "#!/** x */["));
    }

    // spec: none - Reference, [lex.token.literal.char.syntax] and
    // [lex.token.literal.suffix]: a character literal, also one with an
    // escape, may carry a suffix, and the suffix is part of the token.
    #[test]
    fn an_escaped_character_keeps_its_suffix() {
        assert_one(r"'\n'suffix", Literal(Char));
    }

    // spec: none - Reference, [lex.token.life.syntax]: RAW_LIFETIME is
    // `'r#` and an identifier; the identifier starts right after the `#`.
    #[test]
    fn a_raw_lifetime_is_one_token() {
        assert_eq!(lex("'r#a"), [(Lifetime, "'r#a")]);
    }

    // spec: none - Reference, [items.use.syntax]: after `use` comes one
    // use tree up to `;`; a later `use` in a path is a segment, not a new
    // declaration.
    #[test]
    fn a_segment_called_use_starts_no_declaration() {
        assert_eq!(flat("use a::use;"), ["a::use"]);
    }

    // spec: none - Reference, [items.use.syntax]: `self` is dropped only
    // as the last of several segments (`a::{self}` is `a`); alone it is the
    // path.
    #[test]
    fn self_alone_is_kept() {
        assert_eq!(flat("use self;"), ["self"]);
    }

    // spec: none - Reference, [items.use.syntax]: a `::` stands between
    // segments, so in `{::}` the `}` after it is an unexpected token. The
    // span is that of `}`, bytes 7..8.
    #[test]
    fn a_separator_must_be_followed_by_a_segment() {
        assert_eq!(
            use_error("use {::};"),
            (UseErrorKind::UnexpectedToken, 7, 8)
        );
    }

    // spec: none - Reference, [vis.syntax]: only `pub` takes a `(..)`
    // restriction, and that is the only group that is skipped; after any
    // other word, and for `[` or `{` after `pub`, a group is looked into.
    #[test]
    fn only_a_parenthesis_after_pub_is_a_visibility() {
        assert_eq!(
            functions("const (fn f() {})"),
            [("f", "fn f() {}", Some("{}"))]
        );
        assert_eq!(
            functions("pub [fn f() {}]"),
            [("f", "fn f() {}", Some("{}"))]
        );
    }

    // spec: none - Reference, [attributes.outer]: an attribute applies to
    // the thing that follows it; one that stands before a function's body
    // is not that of a function inside the body.
    #[test]
    fn an_attribute_before_a_body_is_not_that_of_a_function_inside() {
        assert_eq!(attributes("fn f() #[a] { fn g() {} }", "g"), [""; 0]);
    }

    // spec: none - Reference, [attributes.syntax]: `#![..]` is an inner
    // attribute, `#` without `[` is none, and inside an attribute nothing
    // is looked at; `#[]` ends at its `]`.
    #[test]
    fn attributes_are_found_by_their_brackets() {
        assert_eq!(
            functions("#![a(fn x() {})] fn m() {}"),
            [("m", "fn m() {}", Some("{}"))]
        );
        assert_eq!(functions("# fn g() {}"), [("g", "fn g() {}", Some("{}"))]);
        assert_eq!(attributes("#[] fn f() {}", "f"), ["#[]"]);
    }

    // spec: none - this module's decision, stated on `Function`: `test` and
    // `cfg_test` say whether one of the attributes is the exact one, which
    // a second copy does not undo.
    #[test]
    fn a_repeated_test_attribute_still_marks_a_test() {
        let found = read("#[test] #[test] #[cfg(test)] #[cfg(test)] fn f() {}");
        let f = found.functions.first().expect("one function");
        assert_eq!((f.test, f.cfg_test), (true, true));
    }

    // spec: none - Reference, [items.generics.syntax]: `>>` closes two
    // angle brackets, so the `{ 1 }` of a const argument at depth one is no
    // body.
    #[test]
    fn a_double_closing_angle_closes_two() {
        let text = "fn f() -> A<B<C<D>>, { 1 }> {}";
        assert_eq!(functions(text), [("f", text, Some("{}"))]);
    }

    // spec: none - Reference, [items.fn.syntax]: the token after `fn` is
    // the function's name and is not read again as a word.
    #[test]
    fn the_name_of_a_function_is_not_read_as_a_word() {
        let found = read("fn mod m {}");
        let names: Vec<_> = found.functions.iter().map(|f| f.name).collect();
        assert_eq!((names, found.modules.len()), (vec!["mod"], 0));
    }

    // spec: none - doc of `Module::cfg_test`: a module in a module marked
    // `#[cfg(test)]` is marked too.
    #[test]
    fn a_module_inside_a_test_module_is_a_test_module() {
        let found = read("#[cfg(test)] mod a { mod b {} }");
        let marks: Vec<_> = found.modules.iter().map(|m| (m.name, m.cfg_test)).collect();
        assert_eq!(marks, [("a", true), ("b", true)]);
    }

    /// Whether each function was found with a `#[test]` attribute.
    fn tests(text: &str) -> Vec<(&str, bool)> {
        read(text)
            .functions
            .iter()
            .map(|f| (f.name, f.test))
            .collect()
    }

    // spec: none - Reference, [attributes]: an outer attribute applies to
    // the item that follows it. One that stands inside a group that closes
    // before the item applies to no item there.
    #[test]
    fn an_attribute_inside_parentheses_marks_no_later_function() {
        assert_eq!(tests("(#[test]) fn g() {}"), [("g", false)]);
    }

    // spec: none - Reference, [attributes]: an attribute at the end of a
    // function body applies to no item; the body's `}` ends it.
    #[test]
    fn an_attribute_at_the_end_of_a_body_marks_no_later_function() {
        assert_eq!(
            tests("fn f() { #[test] } fn g() {}"),
            [("f", false), ("g", false)]
        );
    }

    // spec: none - Reference, [attributes]: an attribute is followed by
    // its item; punctuation in between means it belongs to no `fn`.
    #[test]
    fn punctuation_after_an_attribute_ends_it() {
        assert_eq!(tests("#[test] ; fn g() {}"), [("g", false)]);
    }

    // spec: none - Reference, [attributes]: a word that is no item
    // keyword or qualifier after an attribute means it belongs to no `fn`.
    #[test]
    fn a_plain_word_after_an_attribute_ends_it() {
        assert_eq!(tests("#[test] x fn g() {}"), [("g", false)]);
    }
}
