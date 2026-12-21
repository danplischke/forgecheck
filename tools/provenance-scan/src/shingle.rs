//! Word shingles of comments. Phase plan E0, 6.11: "`PV003` for shared
//! comment word 5-grams".
//!
//! Source: the plan sentence above. What a word is and which comments are
//! read together is this step's design, stated at [`blocks`].

use crate::raw::{Raw, RawKind, fnv};

/// The number of words in a shingle (plan 6.11: "5-grams").
pub const WORDS: usize = 5;

/// A word of a comment, in lower case, and the line it stands on.
pub type Word = (String, u32);

/// A shingle: the hash of [`WORDS`] words in a row and the line of the
/// first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shingle {
    /// The hash of the words, joined by one space.
    pub hash: u64,
    /// The line of the first word.
    pub line: u32,
}

/// The words of the comments among `raw`, comment block by comment block.
/// A word is a run of letters and digits, in lower case; everything else
/// separates words, so the comment signs and all punctuation vanish.
/// Comments with no other token between them are one block, so that a
/// sentence over several `//` lines is read like one in `/* */`.
pub fn blocks(raw: &[Raw<'_>]) -> Vec<Vec<Word>> {
    let mut found: Vec<Vec<Word>> = Vec::new();
    // Whether the last token was a comment, so that this one joins it.
    let mut joined = false;
    for token in raw {
        if token.kind != RawKind::Comment {
            joined = false;
            continue;
        }
        let mut words = Vec::new();
        let mut line = token.line;
        let mut word = String::new();
        for c in token.text.chars().chain([' ']) {
            if c.is_alphanumeric() {
                word.extend(c.to_lowercase());
            } else if !word.is_empty() {
                words.push((std::mem::take(&mut word), line));
            }
            if c == '\n' {
                line = line.saturating_add(1);
            }
        }
        match found.last_mut() {
            Some(block) if joined => block.extend(words),
            _ if words.is_empty() => continue,
            _ => found.push(words),
        }
        joined = true;
    }
    found
}

/// The shingles of the comments among `raw`, in order.
pub fn shingles(raw: &[Raw<'_>]) -> Vec<Shingle> {
    let mut found = Vec::new();
    for block in blocks(raw) {
        for window in block.windows(WORDS) {
            let words: Vec<&str> = window.iter().map(|(word, _)| word.as_str()).collect();
            found.push(Shingle {
                hash: fnv(b's', words.join(" ").as_bytes()),
                // mutant-equivalent: a window of `windows(WORDS)` always
                // holds WORDS words, so `first()` is never None and the
                // default of `map_or` is never used.
                line: window.first().map_or(0, |(_, line)| *line),
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::{Lang, tokens};

    fn words(text: &str, lang: Lang) -> Vec<Vec<(String, u32)>> {
        blocks(&tokens(text, lang))
    }

    fn block(words: &[(&str, u32)]) -> Vec<Word> {
        words.iter().map(|(w, l)| ((*w).to_string(), *l)).collect()
    }

    // spec: none - the definition of a word and of a block at `blocks`.
    #[test]
    fn comments_become_blocks_of_lower_case_words_with_lines() {
        let c = "/* Fold the carry-over, TWICE.\n * Then stop */\nx = 1; // Marks item 7\n// done_now\ny();\n/* a */ /* b */";
        assert_eq!(
            words(c, Lang::C),
            [
                block(&[
                    ("fold", 1),
                    ("the", 1),
                    ("carry", 1),
                    ("over", 1),
                    ("twice", 1),
                    ("then", 2),
                    ("stop", 2)
                ]),
                block(&[("marks", 3), ("item", 3), ("7", 3), ("done", 4), ("now", 4)]),
                block(&[("a", 6), ("b", 6)]),
            ]
        );
        let rust = "/// Größe é2\n//! x\nfn f() {} /* y */";
        assert_eq!(
            words(rust, Lang::Rust),
            [
                block(&[("größe", 1), ("é2", 1), ("x", 2)]),
                block(&[("y", 3)])
            ]
        );
        assert_eq!(words("x = 1;", Lang::C), [] as [Vec<Word>; 0]);
        // A comment without a word is no block and joins nothing.
        assert_eq!(
            words("/* a */ /***/ x /* b */", Lang::C),
            [block(&[("a", 1)]), block(&[("b", 1)])]
        );
        // Nor does it start a block of its own after another token.
        assert_eq!(words("/* a */ x /***/", Lang::C), [block(&[("a", 1)])]);
    }

    // spec: none - phase plan E0, 6.11: "comment word 5-grams". Seven
    // words give three shingles, each the hash of five words joined by
    // one space; four words give none.
    #[test]
    fn a_block_of_n_words_gives_n_minus_4_shingles() {
        let c = "/* Fold the carry-over, TWICE.\n * Then stop */ x; /* only four words here */";
        let found = shingles(&tokens(c, Lang::C));
        assert_eq!(
            found,
            [
                Shingle {
                    hash: fnv(b's', b"fold the carry over twice"),
                    line: 1
                },
                Shingle {
                    hash: fnv(b's', b"the carry over twice then"),
                    line: 1
                },
                Shingle {
                    hash: fnv(b's', b"carry over twice then stop"),
                    line: 1
                },
            ]
        );
        // Five words are one shingle, and it does not reach into the next
        // block.
        let five = shingles(&tokens(
            "// one two three four five\nx();\n// six",
            Lang::Rust,
        ));
        assert_eq!(
            five,
            [Shingle {
                hash: fnv(b's', b"one two three four five"),
                line: 1
            }]
        );
    }

    // spec: none - phase plan E0, 6.11: a comment carried over from C into
    // Rust is found whatever its comment signs, case and line breaks are.
    #[test]
    fn the_same_sentence_in_c_and_in_rust_gives_the_same_shingles() {
        let hashes = |text, lang| -> Vec<u64> {
            shingles(&tokens(text, lang))
                .iter()
                .map(|s| s.hash)
                .collect()
        };
        let c = hashes(
            "/*\n * Walk the ring until the marker comes round again.\n */",
            Lang::C,
        );
        let rust = hashes(
            "// walk the ring until\n// the MARKER comes round again",
            Lang::Rust,
        );
        assert_eq!(c.len(), 5);
        assert_eq!(c, rust);
        let lines: Vec<u32> = shingles(&tokens(
            "// walk the ring until\n// the MARKER comes round again",
            Lang::Rust,
        ))
        .iter()
        .map(|s| s.line)
        .collect();
        assert_eq!(lines, [1, 1, 1, 1, 2]);
    }
}
