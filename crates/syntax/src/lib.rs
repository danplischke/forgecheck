#![forbid(unsafe_code)]
//! Shared manifest, Rust expression and source file rules for Forgecheck.
pub mod expr;
pub mod files;
pub mod toml;
use testkit::rustlex::{self, Token, TokenKind};

/// The tokens of `text` that the parser of expressions reads: no trivia
/// and no doc comments.
pub fn code(text: &str) -> Vec<Token> {
    rustlex::tokens(text)
        .into_iter()
        .filter(|token| {
            !token.kind.is_trivia()
                && !matches!(
                    token.kind,
                    TokenKind::OuterLineDoc
                        | TokenKind::InnerLineDoc
                        | TokenKind::OuterBlockDoc
                        | TokenKind::InnerBlockDoc
                )
        })
        .collect()
}

/// The replacements of a binary operator (plan 6.10, "Replacements of
/// `binary` and `assign`").
pub fn replacements(op: &str) -> &'static [&'static str] {
    match op {
        "==" => &["!="],
        "!=" => &["=="],
        "<" => &["<=", ">", "=="],
        "<=" => &["<", ">=", "==", ">"],
        ">" => &[">=", "<", "=="],
        ">=" => &[">", "<=", "==", "<"],
        "&&" => &["||"],
        "||" => &["&&"],
        "+" => &["-", "*"],
        "-" => &["+", "/"],
        "*" => &["+", "/"],
        "/" => &["*", "%"],
        "%" => &["/", "+"],
        "&" => &["|", "^"],
        "|" => &["&", "^"],
        "^" => &["&", "|"],
        "<<" => &[">>"],
        ">>" => &["<<"],
        _ => &[],
    }
}
