//! Runs of numeric literals. Phase plan E0, 6.11: "`PV002` for runs of at
//! least 8 numeric literals found in the reference".
//!
//! Source: the plan sentence above; what separates the literals of a run,
//! and which windows are too plain to say anything, is this step's design
//! and is stated at [`runs`] and [`windows`].

use crate::raw::{Number, Raw, RawKind, fnv};

/// The least number of literals in a run that is looked at, and the length
/// of the windows that are hashed (plan 6.11: "at least 8").
pub const RUN: usize = 8;

/// The least number of different values in a window that is hashed.
pub const DISTINCT: usize = 4;

/// A run of numeric literals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The values, in order.
    pub values: Vec<Number>,
    /// The line of each literal.
    pub lines: Vec<u32>,
}

/// The runs of at least [`RUN`] numeric literals among `raw`. Two literals
/// are in one run when a comma stands between them and besides it only
/// brackets of any kind, signs and comments: the elements of a table,
/// however it is broken into lines and rows. A sign is not part of the
/// value.
pub fn runs(raw: &[Raw<'_>]) -> Vec<Run> {
    let mut found = Vec::new();
    let mut run = Run {
        values: Vec::new(),
        lines: Vec::new(),
    };
    let mut flush = |run: &mut Run| {
        let done = std::mem::replace(
            run,
            Run {
                values: Vec::new(),
                lines: Vec::new(),
            },
        );
        if done.values.len() >= RUN {
            found.push(done);
        }
    };
    // Whether a comma stands between the last literal and here.
    let mut comma = false;
    for token in raw {
        match token.kind {
            RawKind::Comment => {}
            RawKind::Number(value) => {
                if !comma {
                    flush(&mut run);
                }
                run.values.push(value);
                run.lines.push(token.line);
                comma = false;
            }
            RawKind::Punct if token.text == "," => comma = true,
            RawKind::Punct
                if matches!(token.text, "(" | ")" | "[" | "]" | "{" | "}" | "+" | "-") => {}
            _ => {
                flush(&mut run);
                // mutant-equivalent: the flush just above emptied the run,
                // and until the next literal only comments, brackets, signs
                // and commas (which leave the run as it is) or another flush
                // can come, so whether that literal flushes first again
                // makes no difference to what is found.
                comma = false;
            }
        }
    }
    flush(&mut run);
    found
}

/// The hash of a sequence of values. Each value is 17 bytes: a tag (0 an
/// integer, 1 a float, 2 unevaluated) and the value, low byte first.
pub fn hash(values: &[Number]) -> u64 {
    // mutant-equivalent: this is only the capacity reserved up front; the
    // bytes pushed and hashed are the same whatever it is, and 17 is the
    // exact length so that the vector never grows.
    let mut bytes = Vec::with_capacity(values.len() * 17);
    for value in values {
        let (tag, wide) = match *value {
            Number::Int(int) => (0u8, int),
            Number::Float(bits) => (1, u128::from(bits)),
            Number::Odd(text) => (2, u128::from(text)),
        };
        bytes.push(tag);
        bytes.extend(wide.to_le_bytes());
    }
    fnv(b'n', &bytes)
}

/// The hash and the first line of every window of [`RUN`] values of `run`
/// that holds at least [`DISTINCT`] different values. A window of fewer
/// (eight zeros; a table of flags) occurs in any two programs.
pub fn windows(run: &Run) -> Vec<(u64, u32)> {
    run.values
        .windows(RUN)
        .zip(&run.lines)
        .filter(|(window, _)| {
            let mut sorted = window.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            sorted.len() >= DISTINCT
        })
        .map(|(window, line)| (hash(window), *line))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::{Lang, tokens};

    fn ints(values: &[u128]) -> Vec<Number> {
        values.iter().map(|v| Number::Int(*v)).collect()
    }

    fn found(text: &str, lang: Lang) -> Vec<Run> {
        runs(&tokens(text, lang))
    }

    // spec: none - phase plan E0, 4.1: "numeric-run detector across line
    // breaks and radices". The same eight values, 17 to 24, written in C
    // in hexadecimal, octal and decimal with suffixes over three lines,
    // and in Rust in other radices over two, are the same run.
    #[test]
    fn a_run_is_found_across_line_breaks_and_radices() {
        let c = found(
            "static const unsigned t[] = { 0x11, 022,\n 19, 20u, 0X15,\n 22, 23L, 24 };",
            Lang::C,
        );
        let expected = Run {
            values: ints(&[17, 18, 19, 20, 21, 22, 23, 24]),
            lines: vec![1, 1, 2, 2, 2, 3, 3, 3],
        };
        assert_eq!(c, std::slice::from_ref(&expected));
        let rust = found(
            "const T: [u32; 8] = [17, 0o22, 0b10011, 20u8,\n 0x15, 22, 2_3, 24];",
            Lang::Rust,
        );
        // `[u32; 8]` is a run of one literal; the table is the run.
        assert_eq!(rust.len(), 1);
        assert_eq!(rust.first().map(|run| &run.values), Some(&expected.values));
        assert_eq!(
            rust.first().map(|run| run.lines.clone()),
            Some(vec![1, 1, 1, 1, 2, 2, 2, 2])
        );
    }

    // spec: none - phase plan E0, 6.11: "runs of at least 8 numeric
    // literals". What joins and what breaks a run is stated at `runs`.
    #[test]
    fn a_run_is_joined_by_commas_brackets_signs_and_comments_only() {
        let values = |text: &str| -> Vec<Vec<Number>> {
            found(text, Lang::C).into_iter().map(|r| r.values).collect()
        };
        let eight = ints(&[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(
            values("{1,2},{3,4},{-5,+6},(7),[8]"),
            std::slice::from_ref(&eight)
        );
        assert_eq!(
            values("1, 2, /* row */ 3, 4, // x\n 5, 6, 7, 8"),
            std::slice::from_ref(&eight)
        );
        // Seven literals are no run, and nine are one.
        assert_eq!(values("1, 2, 3, 4, 5, 6, 7"), [] as [Vec<Number>; 0]);
        assert_eq!(values("1,2,3,4,5,6,7,8,9").first().map(Vec::len), Some(9));
        // Without a comma, with an operator, a name or a string between,
        // the run ends.
        for broken in [
            "1, 2, 3, 4, 5, 6, 7 8",
            "1, 2, 3, 4, 5, 6, 7 - 8",
            "1, 2, 3, 4, 5, 6, 7, * 8",
            "1, 2, 3, 4, 5, 6, 7, a, 8",
            "1, 2, 3, 4, 5, 6, 7, \"s\", 8",
            "1, 2, 3, 4, 5, 6, 7; 8",
            "1, 2, 3, 4, 5, 6, 7, a 8",
        ] {
            assert_eq!(values(broken), [] as [Vec<Number>; 0], "{broken}");
        }
        // Two runs in one text, each found; the short one between is not.
        assert_eq!(
            values("1,2,3,4,5,6,7,8; 9,9; 8,7,6,5,4,3,2,1"),
            [eight, ints(&[8, 7, 6, 5, 4, 3, 2, 1])]
        );
    }

    // spec: none - the encoding stated at `hash`, bytes written by hand:
    // 300 is 0x012c, 1.5 has the bits 0x3ff8000000000000.
    #[test]
    fn the_hash_is_fnv_over_a_tag_and_sixteen_bytes_per_value() {
        let mut int = vec![0u8, 0x2c, 0x01];
        int.resize(17, 0);
        assert_eq!(hash(&[Number::Int(300)]), fnv(b'n', &int));
        let mut float = vec![1u8, 0, 0, 0, 0, 0, 0, 0xf8, 0x3f];
        float.resize(17, 0);
        assert_eq!(hash(&[Number::Float(1.5f64.to_bits())]), fnv(b'n', &float));
        let mut odd = vec![2u8, 7];
        odd.resize(17, 0);
        let mut both = int.clone();
        both.extend(&odd);
        assert_eq!(hash(&[Number::Int(300), Number::Odd(7)]), fnv(b'n', &both));
    }

    // spec: none - phase plan E0, 6.11: a run "found in the reference" is
    // found by its windows of eight; the rule of four different values is
    // stated at `windows`.
    #[test]
    fn every_window_of_eight_with_four_different_values_is_hashed() {
        let run = Run {
            values: ints(&[10, 21, 12, 23, 14, 25, 16, 27, 18, 29]),
            lines: vec![1, 1, 1, 1, 2, 2, 2, 2, 3, 3],
        };
        assert_eq!(
            windows(&run),
            [
                (hash(&ints(&[10, 21, 12, 23, 14, 25, 16, 27])), 1),
                (hash(&ints(&[21, 12, 23, 14, 25, 16, 27, 18])), 1),
                (hash(&ints(&[12, 23, 14, 25, 16, 27, 18, 29])), 1),
            ]
        );
        let plain = |values: &[u128]| {
            windows(&Run {
                values: ints(values),
                lines: vec![7; values.len()],
            })
        };
        assert_eq!(plain(&[0, 0, 0, 0, 0, 0, 1, 2]), []);
        assert_eq!(
            plain(&[0, 0, 0, 0, 0, 1, 2, 3]),
            [(hash(&ints(&[0, 0, 0, 0, 0, 1, 2, 3])), 7)]
        );
        // The second window of nine has its fourth value; the first has not.
        assert_eq!(
            plain(&[5, 5, 5, 5, 5, 5, 6, 7, 8]),
            [(hash(&ints(&[5, 5, 5, 5, 5, 6, 7, 8])), 7)]
        );
        assert_eq!(plain(&[1, 2, 3, 4, 5, 6, 7]), []);
        // Two values that alternate are two different values, not eight.
        assert_eq!(plain(&[1, 2, 1, 2, 1, 2, 1, 2]), []);
    }
}
