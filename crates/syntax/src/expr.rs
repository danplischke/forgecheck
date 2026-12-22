//! The expressions of a function body, read to find the places of
//! mutants. Phase plan E0, 6.10, "Where nothing is mutated": "Telling an
//! operator from these needs a parser of expressions; it is written over
//! the tokens of `testkit::rustlex` (precedence climbing over the
//! Reference's chapter "Expressions", with its precedence table, its rule
//! that a struct literal is not allowed in the condition of `if`, `while`
//! and `match`, its `let` chains, and its rule that a block-like expression
//! statement ends at its `}`), and it parses function bodies only."
//!
//! The grammar is that of the Rust Reference: `[expr.precedence]` for the
//! binary operators, `[expr.if]` and `[expr.if.chains]` for conditions,
//! `[expr.struct]` for the restriction on struct expressions,
//! `[stmt.expr]` for statements. Patterns, types, attributes, macro
//! invocations and nested items are skipped as balanced token runs; what
//! they hold is never mutated. Nothing here is derived from another
//! mutation tool or from a compiler's source.

use testkit::rustlex::{Literal, Span, Token, TokenKind};

/// What a place of mutants is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// `lhs op rhs` with one of the operators of the table "Mutators".
    Binary {
        /// The operator.
        op: Span,
        /// The left operand.
        lhs: Span,
        /// The right operand.
        rhs: Span,
    },
    /// `lhs op= rhs`.
    Assign {
        /// The operator.
        op: Span,
        /// The place assigned to.
        lhs: Span,
        /// The value.
        rhs: Span,
    },
    /// `!operand` or `-operand`.
    Unary {
        /// The operator.
        op: Span,
        /// The operand.
        operand: Span,
    },
    /// An integer literal, with its minus when it is negated directly.
    Literal {
        /// The value without the minus.
        value: u128,
        /// Whether a minus stands directly before the literal.
        negative: bool,
        /// The type suffix as written, or empty.
        suffix: String,
    },
    /// An expression statement that is a call, a method call or an
    /// assignment, with its `;`.
    Delete,
    /// The guard of a `match` arm.
    Guard,
    /// A `match` arm of a `match` that has a `_ =>` arm: the span is its
    /// guard, or empty at the end of its pattern when it has none.
    Arm,
    /// A path expression of identifiers only, a possible use of a `const`
    /// or `static` item (genre `constant`); the span takes in a `&`
    /// directly before it.
    Path {
        /// The segments, `self`, `Self`, `super` and `crate` included.
        segments: Vec<String>,
        /// Whether a `&` (not `&mut`) stands directly before the path.
        borrowed: bool,
        /// Whether the path is indexed, `NAME[k]`.
        indexed: bool,
    },
}

/// One place of mutants in a function body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    /// The text the place replaces; empty for an insertion.
    pub span: Span,
    /// The byte by whose line and column the place is named.
    pub at: usize,
    /// What the place is.
    pub kind: Kind,
}

/// What [`body`] finds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Body {
    /// The places of mutants, in the order found.
    pub sites: Vec<Site>,
    /// Each outer attribute on a statement, an expression, a `match` arm or
    /// a field, from `#` to `]`, with the code it applies to.
    pub attributes: Vec<(Span, Span)>,
}

/// Why a body could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// The byte where reading stopped.
    pub at: usize,
    /// What was expected there.
    pub message: String,
}

/// The deepest nesting of expressions read before giving up, so that no
/// input can exhaust the stack.
const MAX_DEPTH: usize = 256;

/// The least precedence an operator needs to be read into an expression:
/// that of assignment, the loosest of [`precedence`], so every operator is.
const LOOSEST: u8 = 1;

/// The least precedence of an operator inside the end of a range: one
/// above that of `..` and `..=` in [`precedence`].
// mutant-equivalent: (3 → 2) a range read into the end of another range
// rather than beside it yields no place of mutants either way, and the
// statement's form is `Other` in both.
const RANGE_END: u8 = 3;

/// Rust Reference, `[lex.token.literal.int.syntax]`: the value and the
/// suffix of an integer literal; `None` for a value no `u128` holds.
pub fn integer(text: &str) -> Option<(u128, &str)> {
    let (radix, rest) = match text.get(..2) {
        Some("0x") => (16, text.get(2..)?),
        Some("0o") => (8, text.get(2..)?),
        Some("0b") => (2, text.get(2..)?),
        _ => (10, text),
    };
    let end = rest
        .find(|c: char| c != '_' && !c.is_digit(radix))
        .unwrap_or(rest.len());
    let (digits, suffix) = rest.split_at_checked(end)?;
    let digits: String = digits.chars().filter(|c| *c != '_').collect();
    Some((u128::from_str_radix(&digits, radix).ok()?, suffix))
}

/// Whether `word` is a keyword that never names a path segment (Rust
/// Reference, `[lex.keywords]`, strict keywords other than `self`, `Self`,
/// `super`, `crate`, `true` and `false`).
pub fn keyword(word: &str) -> bool {
    matches!(
        word,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "static"
            | "struct"
            | "trait"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
            | "yield"
    )
}

/// The places of mutants in the block that opens at `tokens[open]`, and
/// the attributes in it. `tokens` are the tokens of `text` without trivia
/// and doc comments.
///
/// # Errors
///
/// Where the body stops following the grammar.
pub fn body(text: &str, tokens: &[Token], open: usize) -> Result<Body, Error> {
    let mut parser = Parser {
        text,
        tokens,
        at: open,
        found: Body::default(),
        mute: 0,
        late: Vec::new(),
        depth: 0,
    };
    parser.block()?;
    Ok(parser.found)
}

/// What an expression is, as far as its statement cares.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Form {
    /// A call or a method call.
    Call,
    /// `=` (with the name assigned to when it is one identifier) or `op=`.
    Assign(Option<String>),
    /// One integer literal token.
    Literal,
    /// One identifier.
    Name,
    /// A macro invocation with braces, which ends a statement without `;`.
    BraceMacro,
    /// Anything else.
    Other,
}

#[derive(Debug, Clone)]
struct Expr {
    span: Span,
    form: Form,
}

struct Parser<'t> {
    text: &'t str,
    tokens: &'t [Token],
    at: usize,
    found: Body,
    /// Above 0 inside `unsafe` and `const` blocks and array lengths, where
    /// nothing is recorded.
    mute: u32,
    /// The names declared by `let x;` without an initialiser.
    late: Vec<String>,
    depth: usize,
}

impl<'t> Parser<'t> {
    fn word(&self, ahead: usize) -> &'t str {
        self.word_at(self.at + ahead)
    }

    fn kind(&self, ahead: usize) -> Option<TokenKind> {
        self.tokens.get(self.at + ahead).map(|token| token.kind)
    }

    fn ident(&self, ahead: usize) -> bool {
        matches!(
            self.kind(ahead),
            Some(TokenKind::Ident | TokenKind::RawIdent)
        )
    }

    fn start(&self) -> usize {
        self.tokens
            .get(self.at)
            .map_or(self.text.len(), |token| token.span.start)
    }

    fn span(&self, at: usize) -> Span {
        self.tokens.get(at).map_or(
            Span {
                start: self.text.len(),
                end: self.text.len(),
            },
            |token| token.span,
        )
    }

    fn end(&self) -> usize {
        self.at
            .checked_sub(1)
            .and_then(|before| self.tokens.get(before))
            // mutant-equivalent: (0 → 1) `end` runs only after the opening
            // `{` of the body was read, so a token always stands before.
            .map_or(0, |token| token.span.end)
    }

    fn bump(&mut self) {
        self.at += 1;
    }

    fn eat(&mut self, word: &str) -> bool {
        let found = self.word(0) == word;
        if found {
            self.bump();
        }
        found
    }

    fn fail<T>(&self, message: &str) -> Result<T, Error> {
        let found = self.word(0);
        Err(Error {
            at: self.start(),
            message: if found.is_empty() {
                format!("{message}, found the end of the text")
            } else {
                format!("{message}, found `{found}`")
            },
        })
    }

    fn expect(&mut self, word: &str) -> Result<(), Error> {
        if self.eat(word) {
            Ok(())
        } else {
            self.fail(&format!("expected `{word}`"))
        }
    }

    fn push(&mut self, span: Span, at: usize, kind: Kind) {
        if self.mute == 0 {
            self.found.sites.push(Site { span, at, kind });
        }
    }

    /// Records that `attributes` apply to the code from `start` to the
    /// last token read.
    fn applies(&mut self, attributes: Vec<Span>, start: usize) {
        let target = Span {
            start,
            end: self.end(),
        };
        self.found
            .attributes
            .extend(attributes.into_iter().map(|attribute| (attribute, target)));
    }

    /// Skips the group that opens at the current token, its closer
    /// included.
    fn group(&mut self) -> Result<(), Error> {
        let mut depth = 0usize;
        loop {
            match self.word(0) {
                "" => return self.fail("expected the end of a group"),
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        self.bump();
                        return Ok(());
                    }
                }
                _ => {}
            }
            self.bump();
        }
    }

    /// Skips tokens up to one of `stops` outside every group.
    fn until(&mut self, stops: &[&str]) -> Result<(), Error> {
        loop {
            let word = self.word(0);
            if stops.contains(&word) {
                return Ok(());
            }
            match word {
                "" | ")" | "]" | "}" => {
                    return self.fail(&format!("expected one of {stops:?}"));
                }
                "(" | "[" | "{" => self.group()?,
                _ => self.bump(),
            }
        }
    }

    /// Whether generic arguments open here: at `<`, or at `<<` when the
    /// first argument is itself a qualified path `<T as Tr>::A`.
    fn opens_generic(&self) -> bool {
        matches!(self.word(0), "<" | "<<")
    }

    /// Skips the generic arguments or parameters that open at `<` or `<<`.
    fn generic(&mut self) -> Result<(), Error> {
        let mut depth = 0i32;
        loop {
            match self.word(0) {
                "" => return self.fail("expected `>`"),
                "<" => depth += 1,
                "<<" => depth += 2,
                ">" | ">=" => depth -= 1,
                ">>" | ">>=" => depth -= 2,
                "(" | "[" | "{" => {
                    self.group()?;
                    continue;
                }
                ")" | "]" | "}" | ";" => return self.fail("expected `>`"),
                _ => {}
            }
            self.bump();
            if depth <= 0 {
                return Ok(());
            }
        }
    }

    fn outer_attributes(&mut self) -> Result<Vec<Span>, Error> {
        let mut found = Vec::new();
        while self.word(0) == "#" && self.word(1) == "[" {
            let start = self.start();
            // mutant-equivalent: (delete) the group skips the `#` before its
            // opener as it skips any token outside a group.
            self.bump();
            self.group()?;
            found.push(Span {
                start,
                end: self.end(),
            });
        }
        Ok(found)
    }

    fn inner_attributes(&mut self) -> Result<(), Error> {
        while self.word(0) == "#" && self.word(1) == "!" && self.word(2) == "[" {
            // mutant-equivalent: (delete, 2 → 0, 2 → 1) the group skips the
            // `#` and `!` before its opener as it skips any token outside a
            // group.
            self.at += 2;
            self.group()?;
        }
        Ok(())
    }

    // ---- types -------------------------------------------------------

    /// Skips a type (Rust Reference, `[type.syntax]`); `bounds` allows `+`
    /// between bounds, which `TypeNoBounds` (after `as`, after `&`) does
    /// not.
    fn ty(&mut self, bounds: bool) -> Result<(), Error> {
        match self.word(0) {
            "&" | "&&" => {
                self.bump();
                if self.kind(0) == Some(TokenKind::Lifetime) {
                    self.bump();
                }
                self.eat("mut");
                return self.ty(false);
            }
            "*" => {
                self.bump();
                self.bump();
                return self.ty(false);
            }
            "(" | "[" => self.group()?,
            "!" | "_" => self.bump(),
            "<" | "<<" => {
                self.generic()?;
                self.path_rest()?;
                self.type_rest()?;
            }
            "fn" | "unsafe" | "extern" => {
                self.eat("unsafe");
                if self.eat("extern") && matches!(self.kind(0), Some(TokenKind::Literal(_))) {
                    self.bump();
                }
                self.expect("fn")?;
                if self.word(0) != "(" {
                    return self.fail("expected `(`");
                }
                self.group()?;
                if self.eat("->") {
                    self.ty(false)?;
                }
            }
            "impl" | "dyn" => {
                self.bump();
                self.bounds()?;
                return Ok(());
            }
            "for" => {
                self.bump();
                self.generic()?;
                return self.ty(bounds);
            }
            _ => self.path_type()?,
        }
        if bounds {
            while self.eat("+") {
                self.bound()?;
            }
        }
        Ok(())
    }

    fn path_type(&mut self) -> Result<(), Error> {
        self.eat("::");
        if !self.ident(0) {
            return self.fail("expected a type");
        }
        self.bump();
        self.type_rest()
    }

    /// What follows a segment of a path in a type, where generic arguments
    /// need no `::` before them.
    fn type_rest(&mut self) -> Result<(), Error> {
        loop {
            match self.word(0) {
                "<" | "<<" => self.generic()?,
                "::" if matches!(self.word(1), "<" | "<<") => self.bump(),
                "::" if self.ident(1) => self.at += 2,
                // A macro invocation in type position ends the type.
                "!" if matches!(self.word(1), "(" | "[" | "{") => {
                    self.bump();
                    return self.group();
                }
                "(" => {
                    // `Fn(A) -> B`.
                    self.group()?;
                    if self.eat("->") {
                        self.ty(false)?;
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    /// The `::segment` and `::<..>` that follow the first segment of a path
    /// or a qualified path `<T as Tr>`.
    fn path_rest(&mut self) -> Result<(), Error> {
        while self.word(0) == "::" {
            self.bump();
            if self.opens_generic() {
                self.generic()?;
            } else if self.ident(0) {
                self.bump();
            } else {
                return self.fail("expected a path segment");
            }
        }
        Ok(())
    }

    fn bounds(&mut self) -> Result<(), Error> {
        self.bound()?;
        while self.eat("+") {
            self.bound()?;
        }
        Ok(())
    }

    fn bound(&mut self) -> Result<(), Error> {
        self.eat("?");
        if self.kind(0) == Some(TokenKind::Lifetime) {
            self.bump();
            return Ok(());
        }
        if self.word(0) == "(" {
            return self.group();
        }
        if self.eat("for") {
            self.generic()?;
        }
        self.path_type()
    }

    // ---- statements --------------------------------------------------

    fn block(&mut self) -> Result<(), Error> {
        self.expect("{")?;
        self.inner_attributes()?;
        while self.word(0) != "}" {
            self.statement()?;
        }
        self.bump();
        Ok(())
    }

    fn statement(&mut self) -> Result<(), Error> {
        let attributes = self.outer_attributes()?;
        let start = self.start();
        self.statement_after_attributes()?;
        self.applies(attributes, start);
        Ok(())
    }

    fn statement_after_attributes(&mut self) -> Result<(), Error> {
        if self.eat(";") {
            return Ok(());
        }
        if self.word(0) == "let" {
            return self.let_statement();
        }
        if let Some(semi) = self.item() {
            return self.skip_item(semi);
        }
        let start = self.start();
        let expr = if self.block_like() {
            let expr = self.primary(false)?;
            if !matches!(self.word(0), "." | "?") {
                self.eat(";");
                return Ok(());
            }
            let expr = self.postfix(expr)?;
            self.binary(expr, LOOSEST, false)?
        } else {
            self.expr(LOOSEST, false)?
        };
        if self.eat(";") {
            let deletable = match &expr.form {
                Form::Call => true,
                Form::Assign(target) => {
                    target.as_ref().is_none_or(|name| !self.late.contains(name))
                }
                _ => false,
            };
            if deletable {
                self.push(
                    Span {
                        start,
                        end: self.end(),
                    },
                    start,
                    Kind::Delete,
                );
            }
            Ok(())
        } else if self.word(0) == "}" || expr.form == Form::BraceMacro {
            Ok(())
        } else {
            self.fail("expected `;` or `}`")
        }
    }

    fn let_statement(&mut self) -> Result<(), Error> {
        self.bump();
        let first = self.at;
        self.until(&[":", "=", ";"])?;
        let late = match self.at - first {
            // A name binds where the pattern is one token, perhaps after
            // `mut`. In valid Rust a lone token that is no identifier is a
            // literal, which is never the name an assignment targets.
            1 => Some(self.word_at(first)),
            2 if self.word_at(first) == "mut" => Some(self.word_at(first + 1)),
            _ => None,
        };
        if self.eat(":") {
            self.ty(true)?;
        }
        if self.eat("=") {
            self.expr(LOOSEST, false)?;
            if self.eat("else") {
                self.block()?;
            }
        } else if let Some(name) = late {
            self.late.push(name.to_string());
        }
        self.expect(";")
    }

    fn word_at(&self, at: usize) -> &'t str {
        self.tokens
            .get(at)
            .and_then(|token| token.span.text(self.text))
            .unwrap_or("")
    }

    /// Whether an item begins here (Rust Reference, `[item.syntax]`), and
    /// if so whether it ends at its `;` (`true`) or at its first `{..}`
    /// group or `;` (`false`).
    fn item(&self) -> Option<bool> {
        let mut ahead = 0;
        loop {
            match self.word(ahead) {
                "pub" => {
                    ahead += 1;
                    if self.word(ahead) == "(" {
                        // `pub(crate)` and the like: skip to the `)`.
                        while !matches!(self.word(ahead), ")" | "") {
                            ahead += 1;
                        }
                        ahead += 1;
                    }
                }
                "unsafe" | "async" | "default" | "safe" => ahead += 1,
                "extern" => {
                    ahead += 1;
                    if self.word(ahead) == "crate" {
                        return Some(true);
                    }
                    if matches!(self.kind(ahead), Some(TokenKind::Literal(_))) {
                        ahead += 1;
                    }
                    if self.word(ahead) == "{" {
                        return Some(false);
                    }
                }
                "const" => {
                    // `const {` is a const block: no identifier follows.
                    return match self.word(ahead + 1) {
                        "fn" | "unsafe" | "async" | "extern" => Some(false),
                        _ if ahead == 0 && !self.ident(1) => None,
                        _ => Some(true),
                    };
                }
                "use" | "type" | "static" => {
                    // `static ||` is a closure, not an item; `mut` is an
                    // identifier token.
                    return self.ident(ahead + 1).then_some(true);
                }
                "fn" | "struct" | "enum" | "trait" | "impl" | "mod" => {
                    return Some(false);
                }
                "union" if self.ident(ahead + 1) => return Some(false),
                "macro_rules" if self.word(ahead + 1) == "!" => return Some(false),
                _ => return None,
            }
        }
    }

    fn skip_item(&mut self, semi: bool) -> Result<(), Error> {
        loop {
            match self.word(0) {
                "" | ")" | "]" | "}" => return self.fail("expected the end of an item"),
                ";" => {
                    self.bump();
                    return Ok(());
                }
                "{" if !semi => {
                    self.group()?;
                    self.eat(";");
                    return Ok(());
                }
                "(" | "[" | "{" => self.group()?,
                _ => self.bump(),
            }
        }
    }

    /// Whether a block-like expression begins here, one that ends an
    /// expression statement at its `}` (Rust Reference, `[stmt.expr]`).
    fn block_like(&self) -> bool {
        match self.word(0) {
            "{" | "if" | "match" | "loop" | "while" | "for" => true,
            "unsafe" | "const" => self.word(1) == "{",
            _ => self.kind(0) == Some(TokenKind::Lifetime) && self.word(1) == ":",
        }
    }

    // ---- expressions -------------------------------------------------

    fn can_start(&self, no_struct: bool) -> bool {
        match self.kind(0) {
            Some(TokenKind::Literal(_) | TokenKind::Lifetime) => true,
            Some(TokenKind::Ident | TokenKind::RawIdent) => {
                !matches!(self.word(0), "as" | "else" | "in" | "where")
            }
            Some(TokenKind::Punct) => match self.word(0) {
                "{" => !no_struct,
                word => matches!(
                    word,
                    "(" | "["
                        | "-"
                        | "!"
                        | "*"
                        | "&"
                        | "&&"
                        | "|"
                        | "||"
                        | ".."
                        | "..="
                        | "<"
                        | "::"
                        | "#"
                ),
            },
            _ => false,
        }
    }

    fn expr(&mut self, min: u8, no_struct: bool) -> Result<Expr, Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.fail("expressions nested too deeply");
        }
        let start = self.start();
        let lhs = if matches!(self.word(0), ".." | "..=") {
            self.bump();
            if self.can_start(no_struct) {
                self.expr(RANGE_END, no_struct)?;
            }
            Expr {
                span: Span {
                    start,
                    end: self.end(),
                },
                form: Form::Other,
            }
        } else {
            self.unary(no_struct)?
        };
        let result = self.binary(lhs, min, no_struct);
        self.depth -= 1;
        result
    }

    /// Precedence climbing over Rust Reference, `[expr.precedence]`.
    fn binary(&mut self, mut lhs: Expr, min: u8, no_struct: bool) -> Result<Expr, Error> {
        loop {
            let word = self.word(0);
            let Some(precedence) = precedence(word) else {
                return Ok(lhs);
            };
            if precedence < min {
                return Ok(lhs);
            }
            let op = self.span(self.at);
            self.bump();
            let start = lhs.span.start;
            let form = match word {
                "as" => {
                    self.ty(false)?;
                    Form::Other
                }
                ".." | "..=" => {
                    if self.can_start(no_struct) {
                        self.expr(RANGE_END, no_struct)?;
                    }
                    Form::Other
                }
                "=" => {
                    self.expr(LOOSEST, no_struct)?;
                    Form::Assign(
                        (lhs.form == Form::Name)
                            .then(|| lhs.span.text(self.text).unwrap_or_default().to_string()),
                    )
                }
                _ if precedence == LOOSEST => {
                    let rhs = self.expr(LOOSEST, no_struct)?;
                    self.push(
                        Span {
                            start,
                            end: rhs.span.end,
                        },
                        op.start,
                        Kind::Assign {
                            op,
                            lhs: lhs.span,
                            rhs: rhs.span,
                        },
                    );
                    Form::Assign(None)
                }
                _ => {
                    let rhs = self.expr(precedence + 1, no_struct)?;
                    self.push(
                        Span {
                            start,
                            end: rhs.span.end,
                        },
                        op.start,
                        Kind::Binary {
                            op,
                            lhs: lhs.span,
                            rhs: rhs.span,
                        },
                    );
                    Form::Other
                }
            };
            lhs = Expr {
                span: Span {
                    start,
                    end: self.end(),
                },
                form,
            };
        }
    }

    fn unary(&mut self, no_struct: bool) -> Result<Expr, Error> {
        let attributes = self.outer_attributes()?;
        let start = self.start();
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.fail("expressions nested too deeply");
        }
        let expr = self.unary_after_attributes(no_struct);
        self.depth -= 1;
        self.applies(attributes, start);
        expr
    }

    fn unary_after_attributes(&mut self, no_struct: bool) -> Result<Expr, Error> {
        let start = self.start();
        match self.word(0) {
            "-" | "!" => {
                let op = self.span(self.at);
                self.bump();
                let mark = self.found.sites.len();
                let operand = self.unary(no_struct)?;
                if op.text(self.text) == Some("-")
                    && operand.form == Form::Literal
                    && let Some(site) =
                        self.found.sites.get_mut(mark..).and_then(|sites| {
                            sites.iter_mut().find(|site| site.span == operand.span)
                        })
                    && let Kind::Literal { negative, .. } = &mut site.kind
                {
                    *negative = true;
                    site.span.start = start;
                    site.at = start;
                }
                let span = Span {
                    start,
                    end: operand.span.end,
                };
                self.push(
                    span,
                    start,
                    Kind::Unary {
                        op,
                        operand: operand.span,
                    },
                );
                Ok(Expr {
                    span,
                    form: Form::Other,
                })
            }
            "*" | "&" | "&&" => {
                let shared = self.word(0) == "&";
                self.bump();
                let mut plain = true;
                if self.word(0) == "raw" && matches!(self.word(1), "const" | "mut") {
                    self.at += 2;
                    plain = false;
                } else if self.eat("mut") {
                    plain = false;
                }
                let mark = self.found.sites.len();
                let operand = self.unary(no_struct)?;
                if shared
                    && plain
                    && let Some(site) = self.path_site(mark, operand.span)
                    && let Kind::Path { borrowed, .. } = &mut site.kind
                {
                    *borrowed = true;
                    site.span.start = start;
                }
                Ok(Expr {
                    span: Span {
                        start,
                        end: operand.span.end,
                    },
                    form: Form::Other,
                })
            }
            _ => {
                let expr = self.primary(no_struct)?;
                self.postfix(expr)
            }
        }
    }

    fn postfix(&mut self, mut expr: Expr) -> Result<Expr, Error> {
        loop {
            match self.word(0) {
                "?" => {
                    self.bump();
                    expr.form = Form::Other;
                }
                "." => {
                    self.bump();
                    match self.kind(0) {
                        Some(TokenKind::Ident | TokenKind::RawIdent) => {
                            self.bump();
                            if self.word(0) == "::" {
                                self.bump();
                                self.generic()?;
                            }
                            if self.word(0) == "(" {
                                self.arguments()?;
                                expr.form = Form::Call;
                            } else {
                                expr.form = Form::Other;
                            }
                        }
                        Some(TokenKind::Literal(Literal::Integer | Literal::Float)) => {
                            // A tuple index is a field name, not a number.
                            self.bump();
                            expr.form = Form::Other;
                        }
                        _ => return self.fail("expected a field or method"),
                    }
                }
                "(" => {
                    self.arguments()?;
                    expr.form = Form::Call;
                }
                "[" => {
                    if let Some(site) = self.path_site(0, expr.span)
                        && let Kind::Path { indexed, .. } = &mut site.kind
                    {
                        *indexed = true;
                    }
                    self.bump();
                    self.expr(LOOSEST, false)?;
                    self.expect("]")?;
                    expr.form = Form::Other;
                }
                _ => return Ok(expr),
            }
            expr.span.end = self.end();
        }
    }

    /// The path site from `sites[mark]` on whose span is `span`.
    fn path_site(&mut self, mark: usize, span: Span) -> Option<&mut Site> {
        self.found
            .sites
            .get_mut(mark..)?
            .iter_mut()
            .rev()
            .find(|site| site.span == span && matches!(site.kind, Kind::Path { .. }))
    }

    fn arguments(&mut self) -> Result<(), Error> {
        self.expect("(")?;
        while self.word(0) != ")" {
            self.expr(LOOSEST, false)?;
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")")
    }

    fn primary(&mut self, no_struct: bool) -> Result<Expr, Error> {
        let start = self.start();
        let word = self.word(0);
        let mut form = Form::Other;
        match self.kind(0) {
            None => return self.fail("expected an expression"),
            Some(TokenKind::Literal(Literal::Integer)) => {
                let span = self.span(self.at);
                self.bump();
                if let Some((value, suffix)) = integer(word)
                    // `1f32` is a float written without a point.
                    && !matches!(suffix, "f32" | "f64")
                {
                    let suffix = suffix.to_string();
                    self.push(
                        span,
                        span.start,
                        Kind::Literal {
                            value,
                            negative: false,
                            suffix,
                        },
                    );
                    form = Form::Literal;
                }
            }
            Some(TokenKind::Literal(_)) => self.bump(),
            Some(TokenKind::Lifetime) => {
                // A label: `'a: loop`, `'a: {`.
                self.bump();
                self.expect(":")?;
                return self.primary(no_struct);
            }
            Some(TokenKind::Punct) => match word {
                "(" => self.arguments()?,
                "[" => {
                    self.bump();
                    if self.word(0) != "]" {
                        self.expr(LOOSEST, false)?;
                        if self.eat(";") {
                            // An array length is a const context.
                            self.mute += 1;
                            let length = self.expr(LOOSEST, false);
                            self.mute -= 1;
                            length?;
                        } else {
                            while self.eat(",") && self.word(0) != "]" {
                                self.expr(LOOSEST, false)?;
                            }
                        }
                    }
                    self.expect("]")?;
                }
                "{" => {
                    self.block()?;
                }
                "|" | "||" => self.closure(no_struct)?,
                "<" | "<<" | "::" => return self.path(no_struct),
                _ => return self.fail("expected an expression"),
            },
            Some(TokenKind::Ident | TokenKind::RawIdent) => match word {
                "if" => self.conditional()?,
                "match" => self.matching()?,
                "loop" => {
                    self.bump();
                    self.block()?;
                }
                "while" => {
                    self.bump();
                    self.condition()?;
                    self.block()?;
                }
                "for" => {
                    // `for` and the pattern, which is no expression.
                    self.until(&["in"])?;
                    self.bump();
                    self.expr(LOOSEST, true)?;
                    self.block()?;
                }
                "unsafe" | "const" => {
                    // No mutant in `unsafe` code (plan 6.10) nor in a const
                    // context.
                    self.bump();
                    self.mute += 1;
                    let block = self.block();
                    self.mute -= 1;
                    block?;
                }
                "async" => {
                    self.bump();
                    self.eat("move");
                    if matches!(self.word(0), "|" | "||") {
                        self.closure(no_struct)?;
                    } else {
                        self.block()?;
                    }
                }
                "move" => {
                    self.bump();
                    self.closure(no_struct)?;
                }
                "return" | "yield" | "become" => {
                    self.bump();
                    if self.can_start(no_struct) {
                        self.expr(LOOSEST, no_struct)?;
                    }
                }
                "break" | "continue" => {
                    self.bump();
                    if self.kind(0) == Some(TokenKind::Lifetime) {
                        self.bump();
                    }
                    if word == "break" && self.can_start(no_struct) {
                        self.expr(LOOSEST, no_struct)?;
                    }
                }
                _ if keyword(word) => return self.fail("expected an expression"),
                _ => return self.path(no_struct),
            },
            Some(_) => return self.fail("expected an expression"),
        }
        Ok(Expr {
            span: Span {
                start,
                end: self.end(),
            },
            form,
        })
    }

    /// A path expression, a macro invocation or a struct expression.
    fn path(&mut self, no_struct: bool) -> Result<Expr, Error> {
        let start = self.start();
        let first = self.at;
        if self.opens_generic() {
            self.generic()?;
        } else {
            self.eat("::");
            if !self.ident(0) {
                return self.fail("expected a path");
            }
            self.bump();
        }
        self.path_rest()?;
        // A plain path has no leading `::` and no generic arguments, each of
        // which opens at `<` or `<<`.
        let plain = self.word_at(first) != "::"
            && !(first..self.at).any(|at| matches!(self.word_at(at), "<" | "<<"));
        let mut form = Form::Other;
        if self.word(0) == "!" && matches!(self.word(1), "(" | "[" | "{") {
            // The tokens of a macro invocation are not parsed; the group
            // skips the `!` before its opener.
            if self.word(1) == "{" {
                form = Form::BraceMacro;
            }
            self.group()?;
        } else if self.word(0) == "{" && !no_struct {
            self.fields()?;
        } else if plain {
            if self.at == first + 1 {
                form = Form::Name;
            }
            let segments = (first..self.at)
                .filter_map(|at| self.tokens.get(at))
                .filter(|token| matches!(token.kind, TokenKind::Ident | TokenKind::RawIdent))
                .filter_map(|token| token.span.text(self.text))
                .map(str::to_string)
                .collect();
            let span = Span {
                start,
                end: self.end(),
            };
            self.push(
                span,
                start,
                Kind::Path {
                    segments,
                    borrowed: false,
                    indexed: false,
                },
            );
        }
        Ok(Expr {
            span: Span {
                start,
                end: self.end(),
            },
            form,
        })
    }

    /// The fields of a struct expression.
    fn fields(&mut self) -> Result<(), Error> {
        self.expect("{")?;
        while self.word(0) != "}" {
            let attributes = self.outer_attributes()?;
            let start = self.start();
            if self.eat("..") {
                if self.word(0) != "}" {
                    self.expr(LOOSEST, false)?;
                }
                continue;
            }
            // A field name, or a tuple field's number, which is no literal.
            self.bump();
            if self.eat(":") {
                self.expr(LOOSEST, false)?;
            }
            self.applies(attributes, start);
            if !self.eat(",") {
                break;
            }
        }
        self.expect("}")
    }

    fn closure(&mut self, no_struct: bool) -> Result<(), Error> {
        if !self.eat("||") {
            self.expect("|")?;
            // Parameters are patterns: nothing in them is an operator.
            self.until(&["|"])?;
            self.bump();
        }
        if self.eat("->") {
            self.ty(false)?;
            self.block()?;
        } else {
            self.expr(LOOSEST, no_struct)?;
        }
        Ok(())
    }

    fn conditional(&mut self) -> Result<(), Error> {
        self.expect("if")?;
        self.condition()?;
        self.block()?;
        if self.eat("else") {
            if self.word(0) == "if" {
                self.conditional()?;
            } else {
                self.block()?;
            }
        }
        Ok(())
    }

    /// The condition of `if` or `while`: no struct expression, and a `let`
    /// chain when a `let` stands at its top (Rust Reference,
    /// `[expr.if.chains]`): then the `&&` between its operands are no
    /// operators, and each operand binds tighter than `&&`.
    fn condition(&mut self) -> Result<(), Error> {
        if !self.chain() {
            self.expr(LOOSEST, true)?;
            return Ok(());
        }
        loop {
            if self.eat("let") {
                self.until(&["="])?;
                self.bump();
            }
            self.expr(5, true)?;
            if !self.eat("&&") {
                return Ok(());
            }
        }
    }

    /// Whether a `let` stands at the top of the condition that begins here.
    fn chain(&self) -> bool {
        let mut depth = 0usize;
        let mut ahead = 0;
        loop {
            match self.word(ahead) {
                "" => return false,
                "let" if depth == 0 => return true,
                "{" if depth == 0 => return false,
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => match depth.checked_sub(1) {
                    Some(less) => depth = less,
                    None => return false,
                },
                _ => {}
            }
            ahead += 1;
        }
    }

    fn matching(&mut self) -> Result<(), Error> {
        self.expect("match")?;
        self.expr(LOOSEST, true)?;
        self.expect("{")?;
        self.inner_attributes()?;
        let mut arms = Vec::new();
        let mut wildcard = false;
        while self.word(0) != "}" {
            let attributes = self.outer_attributes()?;
            let first = self.at;
            let pattern = self.start();
            self.until(&["=>", "if"])?;
            let end = self.end();
            let lone = self.at == first + 1 && self.word_at(first) == "_";
            let mut guard = None;
            if self.eat("if") {
                let condition = self.expr(LOOSEST, false)?;
                self.push(condition.span, condition.span.start, Kind::Guard);
                guard = Some(condition.span);
            }
            self.expect("=>")?;
            if lone && guard.is_none() {
                wildcard = true;
            } else if self.mute == 0 {
                arms.push(Site {
                    span: guard.unwrap_or(Span { start: end, end }),
                    at: pattern,
                    kind: Kind::Arm,
                });
            }
            if self.block_like() {
                let expr = self.primary(false)?;
                if matches!(self.word(0), "." | "?") {
                    let expr = self.postfix(expr)?;
                    self.binary(expr, LOOSEST, false)?;
                }
                self.eat(",");
            } else {
                self.expr(LOOSEST, false)?;
                if !self.eat(",") && self.word(0) != "}" {
                    return self.fail("expected `,` or `}`");
                }
            }
            self.applies(attributes, pattern);
        }
        self.bump();
        if wildcard {
            self.found.sites.extend(arms);
        }
        Ok(())
    }
}

/// The precedence of a binary operator, from 1 (assignment) to 12 (`as`),
/// after Rust Reference, `[expr.precedence]`.
pub fn precedence(word: &str) -> Option<u8> {
    Some(match word {
        "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=" => 1,
        // mutant-equivalent: (2 → 1, 2 → 3) operators are read at a least
        // precedence of 1, of `RANGE_END` or of one above a binary operator
        // of at least 3, so a range is read at 1 to 3 alike; at 3 it is read
        // into the end of a range, which `RANGE_END` notes is equivalent.
        ".." | "..=" => 2,
        "||" => 3,
        "&&" => 4,
        "==" | "!=" | "<" | ">" | "<=" | ">=" => 5,
        "|" => 6,
        "^" => 7,
        "&" => 8,
        "<<" | ">>" => 9,
        "+" | "-" => 10,
        "*" | "/" | "%" => 11,
        // mutant-equivalent: (12 → 13) no least precedence exceeds 12, one
        // above that of a product, so `as` is read at 12 and 13 alike.
        "as" => 12,
        _ => return None,
    })
}
