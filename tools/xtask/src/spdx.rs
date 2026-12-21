//! Licence expressions and the permissive list (CLAUDE.md, rule 6; phase
//! plan E0, 2.1, `DP006`).
//!
// source: SPDX specification 2.3, Annex D "SPDX license expressions":
// identifiers, the operators `AND`, `OR` and `WITH`, the `+` suffix and
// parentheses; `AND` binds tighter than `OR`. Cargo also accepts `/` for
// `OR` in old manifests (The Cargo Book, "The license and license-file
// fields").
//!
//! An expression is accepted when it can be satisfied with licences of the
//! list alone: one side of an `OR`, both sides of an `AND`. An exception
//! (`WITH`) and "or later" (`+`) are never on the list.

/// The licences a package may carry. CLAUDE.md, rule 6, names "MIT,
/// Apache-2.0, BSD, Zlib, Unicode"; the families are spelled out as the
/// identifiers that are permissive: the two- and three-clause BSD licences
/// and the two Unicode licences.
pub const PERMISSIVE: [&str; 7] = [
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "Zlib",
    "Unicode-DFS-2016",
    "Unicode-3.0",
];

/// The deepest nesting of parentheses that is read.
pub const MAX_DEPTH: usize = 16;

/// Whether `expression` can be satisfied with licences of [`PERMISSIVE`].
///
/// # Errors
///
/// One line that says why not: the licences that are not on the list, or
/// that the text is no licence expression.
pub fn permissive(expression: &str) -> Result<(), String> {
    let malformed = || format!("{expression:?} is not a licence expression");
    let tokens = tokens(expression).ok_or_else(malformed)?;
    let mut reader = Reader {
        tokens: &tokens,
        at: 0,
    };
    let mut missing = reader.choice(0).ok_or_else(malformed)?;
    if reader.at != tokens.len() {
        return Err(malformed());
    }
    let mut seen: Vec<String> = Vec::new();
    missing.retain(|name| {
        let new = !seen.contains(name);
        if new {
            seen.push(name.clone());
        }
        new
    });
    match missing.as_slice() {
        [] => Ok(()),
        [one] => Err(format!("`{one}` is not on the permissive list")),
        many => Err(format!(
            "`{}` are not on the permissive list",
            many.join("`, `")
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Open,
    Close,
    Or,
    And,
    With,
    Name(String),
}

/// The tokens of an expression, or `None` for a character no expression
/// holds.
fn tokens(expression: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let flush = |word: &mut String, tokens: &mut Vec<Token>| {
        if !word.is_empty() {
            let word = std::mem::take(word);
            tokens.push(match word.as_str() {
                "OR" => Token::Or,
                "AND" => Token::And,
                "WITH" => Token::With,
                _ => Token::Name(word),
            });
        }
    };
    for character in expression.chars() {
        match character {
            ' ' | '\t' => flush(&mut word, &mut tokens),
            '(' | ')' | '/' => {
                flush(&mut word, &mut tokens);
                tokens.push(match character {
                    '(' => Token::Open,
                    ')' => Token::Close,
                    _ => Token::Or,
                });
            }
            _ if character.is_ascii_alphanumeric()
                || matches!(character, '.' | '-' | '+' | ':') =>
            {
                word.push(character);
            }
            _ => return None,
        }
    }
    flush(&mut word, &mut tokens);
    Some(tokens)
}

struct Reader<'a> {
    tokens: &'a [Token],
    at: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    /// `a OR b`: the licences that stand in the way, none when one side is
    /// satisfied.
    fn choice(&mut self, depth: usize) -> Option<Vec<String>> {
        let mut missing = self.all(depth)?;
        while self.peek() == Some(&Token::Or) {
            self.at += 1;
            let other = self.all(depth)?;
            if other.is_empty() {
                missing.clear();
            } else if !missing.is_empty() {
                missing.extend(other);
            }
        }
        Some(missing)
    }

    /// `a AND b`: what stands in the way of either side.
    fn all(&mut self, depth: usize) -> Option<Vec<String>> {
        let mut missing = self.one(depth)?;
        while self.peek() == Some(&Token::And) {
            self.at += 1;
            missing.extend(self.one(depth)?);
        }
        Some(missing)
    }

    /// A licence, with its exception if it has one, or a group.
    fn one(&mut self, depth: usize) -> Option<Vec<String>> {
        match self.peek()?.clone() {
            Token::Open if depth < MAX_DEPTH => {
                self.at += 1;
                let missing = self.choice(depth + 1)?;
                (self.peek() == Some(&Token::Close)).then(|| {
                    self.at += 1;
                    missing
                })
            }
            Token::Name(name) if is_name(&name) => {
                self.at += 1;
                if self.peek() != Some(&Token::With) {
                    let listed = PERMISSIVE.contains(&name.as_str());
                    return Some(if listed { Vec::new() } else { vec![name] });
                }
                self.at += 1;
                match self.peek()?.clone() {
                    Token::Name(exception) if is_name(&exception) => {
                        self.at += 1;
                        Some(vec![format!("{name} WITH {exception}")])
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// Whether a word is a licence identifier: at most one `+`, at its end, and
/// something before it.
fn is_name(word: &str) -> bool {
    let stem = word.strip_suffix('+').unwrap_or(word);
    !stem.is_empty() && !stem.contains('+')
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    // spec: rules:never-broken:4
    // CLAUDE.md, rule 6: dependencies "are admitted are permissive only
    // (MIT, Apache-2.0, BSD, Zlib, Unicode), with" no C or C++.
    #[test]
    fn each_licence_of_the_list_is_accepted_alone() {
        for licence in [
            "MIT",
            "Apache-2.0",
            "BSD-2-Clause",
            "BSD-3-Clause",
            "Zlib",
            "Unicode-DFS-2016",
            "Unicode-3.0",
        ] {
            assert_eq!(permissive(licence), Ok(()), "{licence}");
        }
        assert_eq!(PERMISSIVE.len(), 7);
    }

    // spec: rules:never-broken:4 rules:dependencies:4
    // CLAUDE.md, "Dependencies": `cargo xtask deps` rejects "any
    // non-permissive licence and any duplicate version; from the first"
    // approved external crate on `cargo-deny` checks the same.
    #[test]
    fn a_licence_outside_the_list_is_rejected_by_name() {
        for (licence, reason) in [
            (
                "GPL-3.0-only",
                "`GPL-3.0-only` is not on the permissive list",
            ),
            ("MPL-2.0", "`MPL-2.0` is not on the permissive list"),
            (
                "BSD-4-Clause",
                "`BSD-4-Clause` is not on the permissive list",
            ),
            ("BSD", "`BSD` is not on the permissive list"),
            ("mit", "`mit` is not on the permissive list"),
            ("Apache-2.0+", "`Apache-2.0+` is not on the permissive list"),
            (
                "Apache-2.0 WITH LLVM-exception",
                "`Apache-2.0 WITH LLVM-exception` is not on the permissive list",
            ),
            (
                "MIT AND GPL-2.0-only",
                "`GPL-2.0-only` is not on the permissive list",
            ),
            (
                "GPL-2.0-only OR LGPL-2.1-only",
                "`GPL-2.0-only`, `LGPL-2.1-only` are not on the permissive list",
            ),
            (
                "GPL-3.0-only AND (GPL-3.0-only OR GPL-3.0-only)",
                "`GPL-3.0-only` is not on the permissive list",
            ),
            (
                "(MIT OR Apache-2.0) AND (GPL-3.0-only OR AGPL-3.0-only)",
                "`GPL-3.0-only`, `AGPL-3.0-only` are not on the permissive list",
            ),
        ] {
            assert_eq!(permissive(licence), Err(reason.to_string()), "{licence}");
        }
    }

    // spec: none - SPDX 2.3, Annex D.4: `OR` is a choice, `AND` demands
    // both, `AND` binds tighter than `OR`, parentheses group; The Cargo
    // Book: `/` is an old spelling of `OR`.
    #[test]
    fn operators_are_evaluated_by_their_meaning() {
        for licence in [
            "MIT OR Apache-2.0",
            "MIT/Apache-2.0",
            "MIT AND Zlib",
            "GPL-3.0-only OR MIT",
            "MIT OR GPL-3.0-only AND AGPL-3.0-only",
            "GPL-3.0-only AND AGPL-3.0-only OR MIT",
            "(MIT OR GPL-3.0-only) AND (Apache-2.0 OR MPL-2.0)",
            "((MIT))",
            "  MIT  OR\tApache-2.0 ",
            "(Apache-2.0 WITH LLVM-exception) OR MIT",
        ] {
            assert_eq!(permissive(licence), Ok(()), "{licence}");
        }
        assert_eq!(
            permissive("MIT AND GPL-3.0-only OR MPL-2.0 AND Zlib"),
            Err("`GPL-3.0-only`, `MPL-2.0` are not on the permissive list".to_string())
        );
        assert_eq!(
            permissive("(MIT OR GPL-3.0-only) AND MPL-2.0"),
            Err("`MPL-2.0` is not on the permissive list".to_string())
        );
    }

    // spec: none - a text that is no expression of SPDX 2.3, Annex D, is
    // rejected as such, never read as a licence.
    #[test]
    fn a_text_that_is_no_expression_is_rejected() {
        let no = |text: &str| Err(format!("{text:?} is not a licence expression"));
        for text in [
            "",
            " ",
            "MIT OR",
            "OR MIT",
            "MIT Apache-2.0",
            "MIT AND AND Zlib",
            "(MIT",
            "MIT)",
            "()",
            "MIT WITH",
            "MIT WITH (x)",
            "WITH x",
            "MIT, Apache-2.0",
            "MIT or Apache-2.0",
            "MIT//Zlib",
            "+",
            "MIT WITH a WITH b",
            "MIT,",
            "MIT WITH x++",
        ] {
            assert_eq!(permissive(text), no(text), "{text:?}");
        }
        let nested = |depth: usize| format!("{}MIT{}", "(".repeat(depth), ")".repeat(depth));
        assert_eq!(permissive(&nested(MAX_DEPTH)), Ok(()));
        assert_eq!(
            permissive(&nested(MAX_DEPTH + 1)),
            no(&nested(MAX_DEPTH + 1))
        );
        assert_eq!(permissive(&"(".repeat(100_000)), no(&"(".repeat(100_000)));
    }
}
