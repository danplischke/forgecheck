//! Raw tokens of C and of Rust text, in one shape, so that everything after
//! the two readers is written once. Phase plan E0, 6.11: "tokenise C and
//! Rust into a shared alphabet".
//!
//! Source: the C reader is written from the lexical grammar of ISO/IEC
//! 9899:2011, 6.4 "Lexical elements" (keywords, identifiers, constants,
//! string literals, punctuators, comments) and 5.1.1.2 (line splicing), as
//! far as the scan needs it; that document is not in `specs/`, so nothing
//! here is a requirement row. The Rust reader is `testkit::rustlex`. No
//! code of an existing lexer was used.
//!
//! Both readers are total: any text gives tokens, nothing panics, and the
//! work is linear in the length of the text. The C reader does no
//! preprocessing: a directive's words are tokens like any other, a
//! backslash before a line break is white space, and text under `#if 0` is
//! read. That is the stricter choice for a tripwire: nothing is hidden from
//! the scan by a macro or a condition.

use testkit::rustlex::{self, Literal, TokenKind};

/// The language of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    /// C, and what of C++ reads the same way.
    C,
    /// Rust.
    Rust,
}

/// The value of a numeric literal, the same for every way of writing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Number {
    /// An integer, or a floating-point literal whose value is a whole
    /// number below 2^53. Saturates at `u128::MAX`.
    Int(u128),
    /// Any other decimal floating-point value, as the bits of the `f64`.
    Float(u64),
    /// What the reader does not evaluate (a hexadecimal float, `08` in C):
    /// a hash of the text in lower case without digit separators.
    Odd(u64),
}

/// What a raw token is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawKind {
    /// An identifier or keyword.
    Ident,
    /// A numeric literal with its value.
    Number(Number),
    /// A string literal of any kind.
    Str,
    /// A character literal of any kind.
    Char,
    /// A Rust lifetime.
    Lifetime,
    /// A punctuator, the longest that matches.
    Punct,
    /// A comment, with its delimiters.
    Comment,
}

/// A raw token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Raw<'a> {
    /// What it is.
    pub kind: RawKind,
    /// Its text.
    pub text: &'a str,
    /// The offset of its first byte.
    pub start: usize,
    /// The 1-based line of its first byte.
    pub line: u32,
}

/// FNV-1a, 64 bits (Fowler, Noll, Vo; the parameters are those of the
/// Internet-Draft draft-eastlake-fnv, section 2: offset basis
/// 0xcbf29ce484222325, prime 0x100000001b3). `domain` is hashed first, so
/// that hashes of different kinds of thing never meet.
pub fn fnv(domain: u8, bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in std::iter::once(&domain).chain(bytes) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The value of the numeric literal `text` in `lang`. Digit separators
/// (`_`, and `'` of C++) are ignored, and so is a suffix. `017` is 15 in C
/// and 17 in Rust.
pub fn number(text: &str, lang: Lang) -> Number {
    let lower: String = text
        .chars()
        .filter(|c| *c != '_' && *c != '\'')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let odd = || Number::Odd(fnv(b'o', lower.as_bytes()));
    let prefixed = [("0x", 16), ("0b", 2), ("0o", 8)]
        .into_iter()
        .filter(|(prefix, _)| lang == Lang::Rust || *prefix != "0o")
        .find_map(|(prefix, radix)| lower.strip_prefix(prefix).map(|rest| (rest, radix)));
    if let Some((rest, radix)) = prefixed {
        let (digits, suffix) = split_digits(rest, radix);
        if digits.is_empty() || (radix == 16 && suffix.starts_with(['.', 'p'])) {
            return odd();
        }
        return Number::Int(u128::from_str_radix(digits, radix).unwrap_or(u128::MAX));
    }
    let (digits, suffix) = split_digits(&lower, 10);
    if suffix.starts_with(['.', 'e', 'f']) {
        return match mantissa(&lower).parse::<f64>() {
            Ok(value)
                if value.fract() == 0.0 && (0.0..9_007_199_254_740_992.0).contains(&value) =>
            {
                // Checked above: a whole number in 0..2^53.
                Number::Int(format!("{value:.0}").parse().unwrap_or(u128::MAX))
            }
            Ok(value) => Number::Float(value.to_bits()),
            Err(_) => odd(),
        };
    }
    if digits.is_empty() {
        return odd();
    }
    // mutant-equivalent: `> 0` and `>= 1` add only the text `0`, which is
    // 0 in base 8 and in base 10.
    if lang == Lang::C && digits.len() > 1 && digits.starts_with('0') {
        return match u128::from_str_radix(digits, 8) {
            Ok(value) => Number::Int(value),
            Err(_) if digits.bytes().all(|b| (b'0'..b'8').contains(&b)) => Number::Int(u128::MAX),
            Err(_) => odd(),
        };
    }
    Number::Int(digits.parse().unwrap_or(u128::MAX))
}

/// `text` split after its leading digits of `radix`.
fn split_digits(text: &str, radix: u32) -> (&str, &str) {
    let end = text
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(text.len());
    text.split_at_checked(end).unwrap_or((text, ""))
}

/// The leading part of a decimal floating-point literal that `f64` reads:
/// digits, a point, digits, and an exponent when it has a digit.
fn mantissa(text: &str) -> &str {
    let bytes = text.as_bytes();
    let digits = |at: usize| at + run(bytes, at, |byte| byte.is_ascii_digit());
    let mut end = digits(0);
    if bytes.get(end) == Some(&b'.') {
        end = digits(end + 1);
    }
    if bytes.get(end) == Some(&b'e') {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let after = digits(end + 1 + sign);
        if after > end + 1 + sign {
            end = after;
        }
    }
    text.get(..end).unwrap_or("")
}

/// The punctuators of C that are longer than one character (ISO/IEC
/// 9899:2011, 6.4.6), longest first.
const C_PUNCT: [&str; 22] = [
    "<<=", ">>=", "...", "->", "++", "--", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+=",
    "-=", "*=", "/=", "%=", "&=", "^=", "|=",
];

/// The raw tokens of the C text `text`, in order. White space, line
/// splices and bytes that begin no token are passed over.
pub fn c_tokens(text: &str) -> Vec<Raw<'_>> {
    let bytes = text.as_bytes();
    // mutant-equivalent: `unwrap_or(1)`: the byte past the end only has to
    // begin no token and equal none of the bytes asked for, and 1 does
    // that as well as 0.
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
    let mut found = Vec::new();
    let mut line: u32 = 1;
    forward(bytes.len(), |start| {
        let mut pos = start;
        let first = at(pos);
        let kind = if first == b'/' && at(pos + 1) == b'*' {
            pos = match text.get(pos + 2..).and_then(|rest| rest.find("*/")) {
                Some(end) => pos + 2 + end + 2,
                None => bytes.len(),
            };
            Some(RawKind::Comment)
        } else if first == b'/' && at(pos + 1) == b'/' {
            // A line comment ends before its line break; a spliced line
            // continues it (5.1.1.2, phase 2 before phase 3). Each turn
            // passes over at least one byte, so there are no more turns
            // than bytes left.
            let turns = bytes.len().saturating_sub(pos);
            for _ in 0..turns {
                // mutant-equivalent: (`>=` to `==` only) `pos` never passes
                // the end: a turn moves by 2 only when the byte after `pos`
                // is a line break, which exists, so `pos` reaches the end
                // and is never beyond it.
                if pos >= bytes.len() || at(pos) == b'\n' {
                    break;
                }
                pos += if at(pos) == b'\\' && at(pos + 1) == b'\n' {
                    2
                } else {
                    1
                };
            }
            Some(RawKind::Comment)
        } else if is_ident(first) && !first.is_ascii_digit() {
            pos += run(bytes, pos, is_ident);
            let word = text.get(start..pos).unwrap_or("");
            match at(pos) {
                quote @ (b'"' | b'\'') if matches!(word, "L" | "u" | "U" | "u8") => {
                    pos = quoted(bytes, pos, quote);
                    Some(if quote == b'"' {
                        RawKind::Str
                    } else {
                        RawKind::Char
                    })
                }
                _ => Some(RawKind::Ident),
            }
        } else if first.is_ascii_digit() || (first == b'.' && at(pos + 1).is_ascii_digit()) {
            // A preprocessing number (6.4.8): digits, letters, points, and
            // a sign directly after an exponent letter.
            // mutant-equivalent: without this step, with a step of 0 or
            // with `*= 1`, the loop's first round reads the first byte
            // again and takes it: it is a digit or a point, both of which
            // the loop takes, and neither is a sign, so `pos - 1` is not
            // read at 0.
            pos += 1;
            // Each turn takes one byte or ends the loop, so there are no
            // more turns than bytes left; a number that ends the text takes
            // every one of them.
            let turns = bytes.len().saturating_sub(pos);
            for _ in 0..turns {
                let here = at(pos);
                if matches!(here, b'+' | b'-') && matches!(at(pos - 1), b'e' | b'E' | b'p' | b'P') {
                    // A sign belongs to the number after `e`; after a
                    // hexadecimal digit `e` it does not (`0xe+1` is a sum
                    // to a compiler's parser; to the standard it is one
                    // ill-formed number, and read so here).
                    pos += 1;
                } else if is_ident(here) || here == b'.' || (here == b'\'' && is_ident(at(pos + 1)))
                {
                    pos += 1;
                } else {
                    break;
                }
            }
            let word = text.get(start..pos).unwrap_or("");
            Some(RawKind::Number(number(word, Lang::C)))
        } else if first == b'"' {
            pos = quoted(bytes, pos, b'"');
            Some(RawKind::Str)
        } else if first == b'\'' {
            pos = quoted(bytes, pos, b'\'');
            Some(RawKind::Char)
        } else if first.is_ascii_punctuation() && first != b'\\' {
            let rest = text.get(pos..).unwrap_or("");
            pos += C_PUNCT
                .iter()
                .find(|p| rest.starts_with(**p))
                .map_or(1, |p| p.len());
            Some(RawKind::Punct)
        } else {
            pos += 1;
            None
        };
        let token = text.get(start..pos).unwrap_or("");
        if let Some(kind) = kind {
            found.push(Raw {
                kind,
                text: token,
                start,
                line,
            });
        }
        line = line.saturating_add(newlines(token));
        pos
    });
    found
}

/// Calls `step` with each position at which a token may begin, from 0
/// while it is below `len`; `step` returns where the next one begins. A
/// position that is not past the one given is moved on to the next byte,
/// so there are at most `len` steps whatever the steps return.
fn forward(len: usize, mut step: impl FnMut(usize) -> usize) {
    let mut pos = 0;
    while pos < len {
        pos = step(pos).max(pos + 1);
    }
}

/// How many bytes from `at` on are `wanted`; 0 when `at` is past the end.
fn run(bytes: &[u8], at: usize, wanted: impl Fn(u8) -> bool) -> usize {
    bytes
        .get(at..)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| wanted(**byte))
        .count()
}

/// Whether `byte` may stand in an identifier. Bytes outside ASCII count, so
/// that a token never ends inside a character.
fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// The offset after the literal that opens with `quote` at `open`: after
/// the closing quote, or before the line break or at the end of the text
/// when the quote is missing. A backslash takes the next byte with it.
fn quoted(bytes: &[u8], open: usize, quote: u8) -> usize {
    let mut pos = open + 1;
    // Each turn but the last takes at least one byte, so there are no more
    // turns than bytes from `open` on.
    for _ in open..bytes.len() {
        match bytes.get(pos) {
            None => break,
            Some(b'\n') => return pos,
            Some(b'\\') => pos += 2,
            Some(byte) if *byte == quote => return pos + 1,
            Some(_) => pos += 1,
        }
    }
    bytes.len()
}

fn newlines(text: &str) -> u32 {
    u32::try_from(text.bytes().filter(|b| *b == b'\n').count()).unwrap_or(u32::MAX)
}

/// The raw tokens of the Rust text `text`, in order: the tokens of
/// `testkit::rustlex` without white space; doc comments are comments.
/// Invalid tokens are passed over.
pub fn rust_tokens(text: &str) -> Vec<Raw<'_>> {
    let mut found = Vec::new();
    let mut line: u32 = 1;
    for token in rustlex::tokens(text) {
        let piece = token.span.text(text).unwrap_or("");
        let kind = match token.kind {
            TokenKind::Ident | TokenKind::RawIdent => Some(RawKind::Ident),
            TokenKind::Lifetime => Some(RawKind::Lifetime),
            TokenKind::Punct => Some(RawKind::Punct),
            TokenKind::LineComment
            | TokenKind::BlockComment
            | TokenKind::OuterLineDoc
            | TokenKind::InnerLineDoc
            | TokenKind::OuterBlockDoc
            | TokenKind::InnerBlockDoc => Some(RawKind::Comment),
            TokenKind::Literal(Literal::Integer | Literal::Float) => {
                Some(RawKind::Number(number(piece, Lang::Rust)))
            }
            TokenKind::Literal(Literal::Char | Literal::Byte) => Some(RawKind::Char),
            TokenKind::Literal(_) => Some(RawKind::Str),
            TokenKind::Whitespace
            | TokenKind::ByteOrderMark
            | TokenKind::Shebang
            | TokenKind::Invalid(_) => None,
        };
        if let Some(kind) = kind {
            found.push(Raw {
                kind,
                text: piece,
                start: token.span.start,
                line,
            });
        }
        line = line.saturating_add(newlines(piece));
    }
    found
}

/// The raw tokens of `text` in `lang`.
pub fn tokens(text: &str, lang: Lang) -> Vec<Raw<'_>> {
    match lang {
        Lang::C => c_tokens(text),
        Lang::Rust => rust_tokens(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The positions `forward` hands to a step that moves by `step`, from
    /// where it stands, over 4 bytes.
    fn visits(step: impl Fn(usize) -> usize) -> Vec<usize> {
        let mut seen = Vec::new();
        forward(4, |pos| {
            seen.push(pos);
            step(pos)
        });
        seen
    }

    // spec: none - phase plan E0, 6.11, as changed on 2026-12-10 (user's
    // decision): every step of the lexer moves at least one byte forward,
    // so a step that does not cannot make the scan hang.
    #[test]
    fn every_step_moves_at_least_one_byte_forward() {
        assert_eq!(visits(|pos| pos + 1), [0, 1, 2, 3]);
        assert_eq!(visits(|pos| pos), [0, 1, 2, 3]);
        assert_eq!(visits(|pos| pos.saturating_sub(1)), [0, 1, 2, 3]);
        assert_eq!(visits(|pos| pos + 2), [0, 2]);
        assert_eq!(visits(|pos| pos + 9), [0]);
        assert_eq!(visits(|_| 0), [0, 1, 2, 3]);
        let mut none = 0;
        forward(0, |pos| {
            none += 1;
            pos + 1
        });
        assert_eq!(none, 0);
    }

    /// Kind letter, text and line of each token: `i` identifier, `n`
    /// number, `s` string, `c` character, `l` lifetime, `p` punctuator, `/`
    /// comment.
    fn show(tokens: &[Raw<'_>]) -> Vec<String> {
        tokens
            .iter()
            .map(|t| {
                let letter = match t.kind {
                    RawKind::Ident => 'i',
                    RawKind::Number(_) => 'n',
                    RawKind::Str => 's',
                    RawKind::Char => 'c',
                    RawKind::Lifetime => 'l',
                    RawKind::Punct => 'p',
                    RawKind::Comment => '/',
                };
                format!("{letter}{}:{}", t.line, t.text)
            })
            .collect()
    }

    // spec: none - phase plan E0, 6.11, "Bounded loops": the loop of a
    // number has one turn for each byte left, and a number that ends the
    // text needs all of them; one turn fewer would drop its last byte.
    #[test]
    fn a_number_that_ends_the_text_keeps_its_last_byte() {
        assert_eq!(show(&c_tokens("12345")), ["n1:12345"]);
        assert_eq!(show(&c_tokens("x+1.5e+3")), ["i1:x", "p1:+", "n1:1.5e+3"]);
        assert_eq!(show(&c_tokens("7")), ["n1:7"]);
    }

    // spec: none - phase plan E0, 6.11: "tokenise C and Rust into a shared
    // alphabet ... literals by value class"; 4.1: "numeric-run detector
    // across line breaks and radices". The value of a literal does not
    // depend on its radix, its suffix or its digit separators. Each value
    // is computed by hand: 0x10 = 020 (C octal) = 0o20 = 0b10000 = 16.
    #[test]
    fn a_number_has_one_value_however_it_is_written() {
        let sixteen = Number::Int(16);
        for text in [
            "16", "0x10", "0X10", "020", "0b10000", "16u", "16UL", "0x10ull", "16.0", "16.",
            "1.6e1", "16.0f", "160e-1", "1'6",
        ] {
            assert_eq!(number(text, Lang::C), sixteen, "C {text}");
        }
        for text in [
            "16", "0x10", "0o20", "0b1_0000", "16u8", "16_usize", "1_6", "16.0", "16f32", "1.6e1",
            "16.0_f64", "0x10i64",
        ] {
            assert_eq!(number(text, Lang::Rust), sixteen, "Rust {text}");
        }
        // A leading zero is octal in C only.
        assert_eq!(number("020", Lang::Rust), Number::Int(20));
        assert_eq!(number("0", Lang::C), Number::Int(0));
        assert_eq!(number("00", Lang::C), Number::Int(0));
        // One digit is not octal: 8 and 9 are no octal digits and are
        // numbers all the same.
        assert_eq!(number("8", Lang::C), Number::Int(8));
        assert_eq!(number("9", Lang::C), Number::Int(9));
        // A suffix begins at the first character that is no decimal digit,
        // whatever it is, and is ignored.
        assert_eq!(number("1a", Lang::C), Number::Int(1));
        assert_eq!(number("0x1f32", Lang::Rust), Number::Int(0x1f32));
        assert_eq!(number("0xFFu", Lang::C), Number::Int(255));
        // 2^53 - 1 is the last float taken as a whole number.
        assert_eq!(
            number("9007199254740991.0", Lang::C),
            Number::Int(9_007_199_254_740_991)
        );
        assert_eq!(
            number("9007199254740992.0", Lang::C),
            Number::Float(9_007_199_254_740_992.0_f64.to_bits())
        );
    }

    // spec: none - phase plan E0, 6.11 ("literals by value class"): what is
    // not a whole number keeps its value as a float, and what the reader
    // does not evaluate is equal only to the same text. Rule 9: no text
    // panics.
    #[test]
    fn a_number_that_is_no_integer_is_a_float_or_odd() {
        assert_eq!(number("1.5", Lang::C), Number::Float(1.5_f64.to_bits()));
        assert_eq!(number("1.5f", Lang::C), number("15e-1", Lang::Rust));
        assert_eq!(number(".5", Lang::C), Number::Float(0.5_f64.to_bits()));
        assert_eq!(
            number("1e400", Lang::C),
            Number::Float(f64::INFINITY.to_bits())
        );
        // An exponent without a digit is not read as one: `1e` is 1.
        assert_eq!(number("1e", Lang::C), Number::Int(1));
        assert_eq!(number("1e+", Lang::C), Number::Int(1));
        let odd = |text, lang| matches!(number(text, lang), Number::Odd(_));
        assert!(odd("0x1p4", Lang::C));
        assert!(odd("0x1.8p1", Lang::C));
        assert!(odd("08", Lang::C));
        assert!(odd("0x", Lang::C));
        assert!(odd("0b", Lang::Rust));
        assert!(odd("", Lang::C));
        assert!(odd("x", Lang::Rust));
        assert_eq!(number("0X1P4", Lang::C), number("0x1p4", Lang::C));
        assert_ne!(number("0x1p4", Lang::C), number("0x1p5", Lang::C));
        assert_eq!(number("08", Lang::Rust), Number::Int(8));
        // Saturation, not overflow: 33 hexadecimal digits, 40 decimal
        // digits, 50 octal digits.
        let max = Number::Int(u128::MAX);
        assert_eq!(number("0x100000000000000000000000000000000", Lang::C), max);
        assert_eq!(
            number("1000000000000000000000000000000000000000", Lang::Rust),
            max
        );
        assert_eq!(
            number(
                "01000000000000000000000000000000000000000000000000",
                Lang::C
            ),
            max
        );
    }

    // spec: none - Internet-Draft draft-eastlake-fnv, section 2 and its
    // test vectors: FNV-1a 64 of the empty string is the offset basis
    // 0xcbf29ce484222325 and of "a" is 0xaf63dc4c8601ec8c. The domain byte
    // is hashed first, so `fnv(b'a', b"")` is the hash of "a".
    #[test]
    fn fnv_is_fnv_1a_64_with_the_domain_hashed_first() {
        assert_eq!(fnv(b'a', b""), 0xaf63_dc4c_8601_ec8c);
        // "foobar": 0x85944171f73967e8 in the same list of vectors.
        assert_eq!(fnv(b'f', b"oobar"), 0x8594_4171_f739_67e8);
    }

    // spec: none - ISO/IEC 9899:2011, 6.4 (not in specs/): identifiers,
    // constants, string literals, punctuators (the longest that matches,
    // 6.4 paragraph 4) and comments (6.4.9); lines are counted from 1.
    #[test]
    fn c_text_becomes_raw_tokens_with_lines() {
        let text =
            "int f(int a)\n{\n  /* two\n lines */ a <<= 0x2; // tail\n  return a->b + 1.5e+3;\n}\n";
        assert_eq!(
            show(&c_tokens(text)),
            [
                "i1:int",
                "i1:f",
                "p1:(",
                "i1:int",
                "i1:a",
                "p1:)",
                "p2:{",
                "/3:/* two\n lines */",
                "i4:a",
                "p4:<<=",
                "n4:0x2",
                "p4:;",
                "/4:// tail",
                "i5:return",
                "i5:a",
                "p5:->",
                "i5:b",
                "p5:+",
                "n5:1.5e+3",
                "p5:;",
                "p6:}",
            ]
        );
        let all: String = C_PUNCT.join(" ");
        let read = c_tokens(&all);
        assert_eq!(read.len(), C_PUNCT.len());
        for (token, punct) in read.iter().zip(C_PUNCT) {
            assert_eq!((token.kind, token.text), (RawKind::Punct, punct));
        }
        assert_eq!(
            show(&c_tokens("a.b ...")),
            ["i1:a", "p1:.", "i1:b", "p1:..."]
        );
        assert_eq!(c_tokens("x")[0].start, 0);
        assert_eq!(c_tokens("  x")[0].start, 2);
    }

    // spec: none - ISO/IEC 9899:2011, 6.4.4.4 and 6.4.5 (not in specs/):
    // character constants and string literals with their prefixes and
    // escapes; 5.1.1.2: a backslash before a line break splices the lines.
    #[test]
    fn c_strings_characters_and_splices() {
        assert_eq!(
            show(&c_tokens(r#"x = "a\"b" 'c' '\'' L"w" u8"e" U'x' Lx"#)),
            [
                "i1:x",
                "p1:=",
                r#"s1:"a\"b""#,
                "c1:'c'",
                r"c1:'\''",
                "s1:L\"w\"",
                "s1:u8\"e\"",
                "c1:U'x'",
                "i1:Lx",
            ]
        );
        // A splice is white space between tokens; a line comment runs on
        // over it; the line after it is line 3.
        assert_eq!(
            show(&c_tokens("#define A \\\n 1\n// c \\\n d\ne")),
            [
                "p1:#",
                "i1:define",
                "i1:A",
                "n2:1",
                "/3:// c \\\n d",
                "i5:e"
            ]
        );
        // A number takes a sign only after an exponent letter.
        assert_eq!(show(&c_tokens("1e-3-2")), ["n1:1e-3", "p1:-", "n1:2"]);
        assert_eq!(
            show(&c_tokens("1-3 .5 1'000")),
            ["n1:1", "p1:-", "n1:3", "n1:.5", "n1:1'000"]
        );
    }

    // spec: none - CLAUDE.md, rule 9: "Hostile input never panics, hangs or
    // exhausts memory" (its row, rules:never-broken:11, is the fuzz
    // harness's, step A15). A literal or comment without its end stops at the line break
    // or at the end of the text; bytes that begin no token are passed over.
    #[test]
    fn c_text_that_is_broken_gives_tokens_and_no_panic() {
        assert_eq!(show(&c_tokens("\"abc\nd")), ["s1:\"abc", "i2:d"]);
        assert_eq!(show(&c_tokens("'a")), ["c1:'a"]);
        assert_eq!(show(&c_tokens("\"a\\")), ["s1:\"a\\"]);
        assert_eq!(show(&c_tokens("/* a")), ["/1:/* a"]);
        assert_eq!(show(&c_tokens("/")), ["p1:/"]);
        assert_eq!(show(&c_tokens("a \\ \u{1} b")), ["i1:a", "i1:b"]);
        assert_eq!(show(&c_tokens("é=ü")), ["i1:é", "p1:=", "i1:ü"]);
        assert_eq!(show(&c_tokens("1é")), ["n1:1é"]);
        assert_eq!(c_tokens(""), []);
        // Every text of three bytes from a set that holds each kind of
        // opener: no panic, and no token is empty or out of order.
        let set = b"a1 \n\\\"'/*.+-e#\xc3\xa9";
        for a in set {
            for b in set {
                for c in set {
                    let bytes = [*a, *b, *c];
                    let text = String::from_utf8_lossy(&bytes);
                    let mut end = 0;
                    for token in c_tokens(&text) {
                        assert!(token.start >= end && !token.text.is_empty(), "{text:?}");
                        end = token.start + token.text.len();
                    }
                    assert!(end <= text.len());
                }
            }
        }
    }

    // spec: none - phase plan E0, 6.11 and 2.2 (`rustlex`): the Rust reader
    // gives the same kinds; doc comments are comments, a byte is a
    // character, every string kind is a string, invalid text is passed
    // over.
    #[test]
    fn rust_text_becomes_raw_tokens_with_lines() {
        let text = "/// doc\nfn f<'a>(x: &'a u8) -> u8 {\n  // c\n  let y = b'a' as u8 + 0x1_0 + r#\"s\"#.len() as u8;\n  y >>= 1.5f32 /* b */\n}\n";
        assert_eq!(
            show(&rust_tokens(text)),
            [
                "/1:/// doc",
                "i2:fn",
                "i2:f",
                "p2:<",
                "l2:'a",
                "p2:>",
                "p2:(",
                "i2:x",
                "p2::",
                "p2:&",
                "l2:'a",
                "i2:u8",
                "p2:)",
                "p2:->",
                "i2:u8",
                "p2:{",
                "/3:// c",
                "i4:let",
                "i4:y",
                "p4:=",
                "c4:b'a'",
                "i4:as",
                "i4:u8",
                "p4:+",
                "n4:0x1_0",
                "p4:+",
                "s4:r#\"s\"#",
                "p4:.",
                "i4:len",
                "p4:(",
                "p4:)",
                "i4:as",
                "i4:u8",
                "p4:;",
                "i5:y",
                "p5:>>=",
                "n5:1.5f32",
                "/5:/* b */",
                "p6:}",
            ]
        );
        let read = rust_tokens("a\n\"x\ny\" 0x1_0 '");
        assert_eq!(show(&read), ["i1:a", "s2:\"x\ny\"", "n3:0x1_0"]);
        assert_eq!(read[2].kind, RawKind::Number(Number::Int(16)));
        assert_eq!(read[1].start, 2);
        assert_eq!(
            tokens("020", Lang::C)[0].kind,
            RawKind::Number(Number::Int(16))
        );
        assert_eq!(
            tokens("020", Lang::Rust)[0].kind,
            RawKind::Number(Number::Int(20))
        );
    }

    // spec: none - the rule stated at `mantissa`: the leading part of a
    // decimal floating-point literal is digits, a point and digits. A C
    // preprocessing number (6.4.8) may hold a second point; what follows
    // it is not read, as in `1.5.`: `.5.` is 0.5 and `1.5.` is 1.5.
    #[test]
    fn a_second_point_ends_the_value_of_a_float() {
        assert_eq!(number(".5.", Lang::C), Number::Float(0.5_f64.to_bits()));
        assert_eq!(number("1.5.", Lang::C), Number::Float(1.5_f64.to_bits()));
        assert_eq!(show(&c_tokens(".5.")), ["n1:.5."]);
    }

    // spec: none - ISO/IEC 9899:2011 (not in specs/), 5.1.1.2: a backslash
    // directly before a line break splices only that line; a line comment
    // that ends in a splice runs on over the next line and no further, so
    // the empty line after the splice ends it.
    #[test]
    fn a_spliced_line_comment_ends_at_the_next_line_break() {
        assert_eq!(show(&c_tokens("// a \\\n\nb")), ["/1:// a \\\n", "i3:b"]);
    }

    // spec: none - ISO/IEC 9899:2011 (not in specs/), 5.1.1.2: a line
    // comment whose splice is followed by the end of the text runs to that
    // end. The splice takes one turn for two bytes, so a turn is left over
    // when the end is reached, and the comment must stop at the last byte.
    #[test]
    fn a_spliced_line_comment_at_the_end_of_the_text_ends_there() {
        assert_eq!(show(&c_tokens("// a\\\nb")), ["/1:// a\\\nb"]);
    }

    // spec: none - ISO/IEC 9899:2011 (not in specs/), 6.4.4.4 and 6.4.5:
    // the prefixes of a literal are `L`, `u`, `U` and `u8` only; any other
    // word before a quote is an identifier, and the literal stands alone.
    #[test]
    fn only_the_four_prefixes_join_a_literal() {
        assert_eq!(
            show(&c_tokens("x\"a\" y'b' u9\"c\"")),
            ["i1:x", "s1:\"a\"", "i1:y", "c1:'b'", "i1:u9", "s1:\"c\""]
        );
    }

    // spec: none - ISO/IEC 9899:2011 (not in specs/), 6.4.8 with C++14's
    // digit separator: `'` belongs to a number only when a digit or
    // letter follows it; else it opens a character constant.
    #[test]
    fn a_digit_separator_needs_a_digit_after_it() {
        assert_eq!(show(&c_tokens("1'+")), ["n1:1", "c1:'+"]);
        assert_eq!(show(&c_tokens("1'2+")), ["n1:1'2", "p1:+"]);
    }

    // spec: none - the rule stated at `is_ident`: every byte outside ASCII
    // (0x80 and above) may stand in an identifier, so that a token never
    // ends inside a character; DEL (0x7f) is ASCII, no punctuator, and is
    // passed over. U+0400 is 0xd0 0x80 in UTF-8.
    #[test]
    fn bytes_from_0x80_on_are_identifier_bytes_and_del_is_not() {
        assert_eq!(
            show(&c_tokens("a\u{400}b c\u{7f}d")),
            ["i1:a\u{400}b", "i1:c", "i1:d"]
        );
    }
}
