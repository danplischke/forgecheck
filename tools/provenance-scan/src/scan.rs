//! The scan of one text of ours against an index. Phase plan E0, 6.11:
//! "`PV001` at score ≥ 0.5 with at least 6 matching fingerprints; `PV002`
//! for runs of at least 8 numeric literals found in the reference, with an
//! allow-list keyed to requirement rows for tables a specification
//! mandates [...]; `PV003` for shared comment word 5-grams".
//!
//! Source: that sentence. The plan does not say what the score is a share
//! of; here it is the share of the smaller of the two sets of fingerprints
//! (ours and the reference function's, generic ones left out of both) that
//! is in the other, the containment measure, so that a short function
//! copied into a long one, or a long one cut down, scores as high as a
//! whole copy.

use std::collections::{BTreeMap, BTreeSet};

use crate::index::{Extract, FixedMap, Index, Place, Prints, alias, extract};
use crate::numeric::{self, Run, windows};
use crate::raw::Lang;
use crate::shingle::{Shingle, WORDS};

/// The least number of fingerprints in common for `PV001` (plan 6.11: "at
/// least 6 matching fingerprints").
pub const SHARED: usize = 6;

/// The least number of shared comment shingles in a row for `PV003`: 3,
/// a run of 7 words. Plan 6.11 named no minimum; the user fixed this one on
/// 2026-12-13 (step B1 of E0b), after one or two shingles in a row of our
/// comments matched the real MuPDF tree on plain English.
pub const STRETCH: usize = 3;

/// A place in the reference that a finding points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The file, as an index into [`Index::files`].
    pub file: u32,
    /// The function of that file, for `PV001`.
    pub ordinal: Option<u32>,
    /// The line in that file.
    pub line: u32,
    /// What is shared, for `explain`.
    pub note: String,
}

/// A finding in a text of ours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// `PV001`, `PV002` or `PV003`.
    pub code: &'static str,
    /// The line in our text.
    pub line: u32,
    /// What was found; names the reference by its alias only.
    pub message: String,
    /// Where in the reference, the best match first.
    pub references: Vec<Reference>,
}

/// A function of the reference that one of ours matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    /// The function, as an index into [`Index::functions`].
    pub function: u32,
    /// How many fingerprints the two have in common.
    pub shared: usize,
    /// The size of the smaller of the two sets.
    pub of: usize,
}

/// An index made ready for scanning.
pub struct Scanner<'a> {
    index: &'a Index,
    allow: &'a BTreeSet<u64>,
    holders: FixedMap<u64, Vec<u32>>,
    /// For every function of the index, how many fingerprints count.
    sizes: Vec<usize>,
}

/// How many of the candidates of a function `explain` is shown.
const SHOWN: usize = 5;

impl<'a> Scanner<'a> {
    /// Prepares `index`; a run whose hash is in `allow` gives no `PV002`.
    pub fn new(index: &'a Index, allow: &'a BTreeSet<u64>) -> Scanner<'a> {
        let mut scanner = Scanner {
            index,
            allow,
            holders: index.holders(),
            sizes: Vec::new(),
        };
        scanner.sizes = index
            .functions
            .iter()
            .map(|function| {
                let hashes: Vec<u64> = function.prints.iter().map(|print| print.0).collect();
                scanner.counted(&hashes).len()
            })
            .collect();
        scanner
    }

    /// The fingerprints among `prints` that count: each once, without the
    /// generic ones.
    pub fn counted(&self, prints: &[u64]) -> BTreeSet<u64> {
        prints
            .iter()
            .copied()
            .filter(|hash| !self.index.generic.contains(hash))
            .collect()
    }

    /// The functions of the reference that a function with the
    /// fingerprints `prints` matches: at least [`SHARED`] in common, and
    /// at least half of the smaller set. The highest score first; of two
    /// with one score, the earlier in the index.
    pub fn candidates(&self, prints: &[u64]) -> Vec<Candidate> {
        let ours = self.counted(prints);
        let mut shared: BTreeMap<u32, usize> = BTreeMap::new();
        for hash in &ours {
            let mut last = None;
            for function in self.holders.get(hash).into_iter().flatten() {
                // A function that holds a fingerprint at two places is
                // listed twice in a row.
                if last != Some(function) {
                    *shared.entry(*function).or_default() += 1;
                }
                last = Some(function);
            }
        }
        let mut found: Vec<Candidate> = shared
            .into_iter()
            .filter_map(|(function, shared)| {
                let size = self.sizes.get(usize::try_from(function).ok()?)?;
                let of = ours.len().min(*size);
                (shared >= SHARED && 2 * shared >= of).then_some(Candidate {
                    function,
                    shared,
                    of,
                })
            })
            .collect();
        // a.shared / a.of > b.shared / b.of, without a division.
        found.sort_by(|a, b| {
            (b.shared * a.of)
                .cmp(&(a.shared * b.of))
                .then(a.function.cmp(&b.function))
        });
        found
    }

    /// The alias of the file `file` of the index.
    fn alias(&self, file: u32) -> String {
        let path = usize::try_from(file)
            .ok()
            .and_then(|at| self.index.files.get(at));
        alias(path.map_or("", String::as_str))
    }

    /// `PV001` for the function `ours`, if it matches one of the
    /// reference.
    fn copied(&self, ours: &Prints) -> Option<Finding> {
        let hashes: Vec<u64> = ours.prints.iter().map(|print| print.0).collect();
        let candidates = self.candidates(&hashes);
        let describe = |candidate: &Candidate| -> Option<(String, Reference)> {
            let function = self
                .index
                .functions
                .get(usize::try_from(candidate.function).ok()?)?;
            let Candidate { shared, of, .. } = *candidate;
            // mutant-equivalent: a candidate has `shared >= SHARED` (6), and
            // every shared fingerprint is in both counted sets, so
            // `of >= shared >= 6`; `of.max(k)` is `of` for any k up to 6.
            let score = shared * 100 / of.max(1);
            let name = format!("{}:{}", self.alias(function.file), function.ordinal);
            let note = format!(
                "{shared} of {of} fingerprints (score {}.{:02})",
                score / 100,
                score % 100
            );
            let message = format!(
                "{shared} of {of} fingerprints of the function are those of {name} (score {}.{:02})",
                score / 100,
                score % 100
            );
            let reference = Reference {
                file: function.file,
                ordinal: Some(function.ordinal),
                line: function.line,
                note,
            };
            Some((message, reference))
        };
        let message = describe(candidates.first()?)?.0;
        Some(Finding {
            code: "PV001",
            line: ours.line,
            message,
            references: candidates
                .iter()
                .take(SHOWN)
                .filter_map(describe)
                .map(|d| d.1)
                .collect(),
        })
    }

    /// `PV002` for the run `run` of ours, if the reference holds a part
    /// of it and the allow-list does not hold the run.
    fn table(&self, run: &Run) -> Option<Finding> {
        let hash = numeric::hash(&run.values);
        if self.allow.contains(&hash) {
            return None;
        }
        let common: Vec<(u32, Place)> = windows(run)
            .into_iter()
            .filter(|(window, _)| !self.index.generic.contains(window))
            .filter_map(|(window, line)| Some((line, *self.index.numbers.get(&window)?)))
            .collect();
        let (line, place) = *common.first()?;
        let count = common.len();
        Some(Finding {
            code: "PV002",
            line,
            message: format!(
                "a run of {} numeric literals has {count} windows of {} in common with {} (run {hash:016x})",
                run.values.len(),
                numeric::RUN,
                self.alias(place.file)
            ),
            references: vec![Reference {
                file: place.file,
                ordinal: None,
                line: place.line,
                note: format!("{count} windows of {} numeric literals", numeric::RUN),
            }],
        })
    }

    /// `PV003` for every stretch of at least [`STRETCH`] shingles of
    /// ours, one after the other, that the reference holds.
    fn comments(&self, shingles: &[Shingle]) -> Vec<Finding> {
        let place = |shingle: &Shingle| -> Option<Place> {
            let place = self.index.shingles.get(&shingle.hash)?;
            (!self.index.generic.contains(&shingle.hash)).then_some(*place)
        };
        let mut found = Vec::new();
        // The stretch that is open: its line, its first place, its length.
        let mut open: Option<(u32, Place, usize)> = None;
        // One step past the end closes the last stretch.
        for shingle in shingles.iter().map(Some).chain([None]) {
            match (shingle.and_then(|s| Some((s, place(s)?))), &mut open) {
                (Some(_), Some((_, _, count))) => *count += 1,
                (Some((shingle, place)), None) => open = Some((shingle.line, place, 1)),
                (None, Some((_, _, count))) if *count < STRETCH => open = None,
                (None, Some((line, place, count))) => {
                    found.push(Finding {
                        code: "PV003",
                        line: *line,
                        message: format!(
                            "{count} word {WORDS}-grams of this comment are in {}",
                            self.alias(place.file)
                        ),
                        references: vec![Reference {
                            file: place.file,
                            ordinal: None,
                            line: place.line,
                            note: format!("{count} comment word {WORDS}-grams"),
                        }],
                    });
                    open = None;
                }
                (None, None) => {}
            }
        }
        found
    }

    /// The findings in what was taken from a text of ours, by line; on
    /// one line by code.
    pub fn findings(&self, ours: &Extract) -> Vec<Finding> {
        let mut found: Vec<Finding> = ours
            .functions
            .iter()
            .filter_map(|f| self.copied(f))
            .collect();
        found.extend(ours.runs.iter().filter_map(|run| self.table(run)));
        found.extend(self.comments(&ours.shingles));
        found.sort_by(|a, b| (a.line, a.code).cmp(&(b.line, b.code)));
        found
    }

    /// The findings in the text `text` of ours.
    pub fn scan(&self, text: &str, lang: Lang) -> Vec<Finding> {
        self.findings(&extract(text, lang))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{Builder, Function};
    use crate::raw::Number;
    use testkit::prop;

    /// An index of one file with the functions given as lists of hashes.
    fn hand(functions: &[&[u64]], generic: &[u64]) -> Index {
        Index {
            files: vec!["a.c".to_string()],
            functions: (1u32..)
                .zip(functions)
                .map(|(ordinal, prints)| Function {
                    file: 0,
                    ordinal,
                    line: ordinal * 10,
                    prints: prints.iter().map(|hash| (*hash, 0)).collect(),
                })
                .collect(),
            generic: generic.iter().copied().collect(),
            ..Index::default()
        }
    }

    fn range(from: u64, to: u64) -> Vec<u64> {
        (from..=to).collect()
    }

    fn join(parts: &[&[u64]]) -> Vec<u64> {
        parts.concat()
    }

    // spec: none - phase plan E0, 6.11: "`PV001` at score ≥ 0.5 with at
    // least 6 matching fingerprints". The score is the share of the
    // smaller set, as the module text says; every number here is counted
    // by hand.
    #[test]
    fn a_match_needs_six_fingerprints_and_half_of_the_smaller_set() {
        let a = range(1, 10);
        let b = join(&[&range(1, 6), &range(21, 40)]);
        let index = hand(&[&a, &b], &[100, 101]);
        let none = BTreeSet::new();
        let scanner = Scanner::new(&index, &none);
        let found = |prints: &[u64]| -> Vec<(u32, usize, usize)> {
            scanner
                .candidates(prints)
                .iter()
                .map(|c| (c.function, c.shared, c.of))
                .collect()
        };
        // 12 of ours, 6 shared: 6 of 10 with the first, 6 of 12 with the
        // second, which is exactly one half.
        assert_eq!(
            found(&join(&[&range(1, 6), &range(50, 55)])),
            [(0, 6, 10), (1, 6, 12)]
        );
        // 13 of ours: 6 of 13 is less than half.
        assert_eq!(found(&join(&[&range(1, 6), &range(50, 56)])), [(0, 6, 10)]);
        // Five shared are too few, whatever the share.
        assert_eq!(found(&range(1, 5)), []);
        assert_eq!(found(&join(&[&range(1, 5), &[50]])), []);
        // Six of six.
        assert_eq!(found(&range(1, 6)), [(0, 6, 6), (1, 6, 6)]);
        // The second function matches better: it comes first.
        assert_eq!(
            found(&join(&[&range(1, 6), &range(21, 40)])),
            [(1, 26, 26), (0, 6, 10)]
        );
        // A fingerprint counts once.
        assert_eq!(found(&join(&[&range(1, 5), &range(1, 5)])), []);
        assert_eq!(found(&[]), []);
    }

    // spec: none - phase plan E0, 6.11: generic fingerprints "are generic
    // and ignored": they count neither as shared nor in the size of a set.
    #[test]
    fn generic_fingerprints_count_on_neither_side() {
        let index = hand(&[&join(&[&range(1, 6), &range(21, 40)])], &[100, 101, 6]);
        let none = BTreeSet::new();
        let scanner = Scanner::new(&index, &none);
        assert_eq!(
            scanner.counted(&[3, 100, 3, 7, 101]),
            BTreeSet::from([3, 7])
        );
        // 1 to 5 and 21 are six shared; 6 is generic though the function
        // lists it. Of ours, 12 count without 100 and 101: 6 of 12.
        let ours = join(&[&range(1, 6), &[21, 100, 101], &range(50, 55)]);
        let found = scanner.candidates(&ours);
        assert_eq!(
            found,
            [Candidate {
                function: 0,
                shared: 6,
                of: 12
            }]
        );
        // With one more of ours it is 6 of 13.
        assert_eq!(scanner.candidates(&join(&[&ours, &[56]])), []);
    }

    // spec: none - phase plan E0, 6.11: "at least 6 matching
    // fingerprints". A fingerprint that a reference function holds at two
    // places is one fingerprint in common, not two.
    #[test]
    fn a_fingerprint_held_twice_by_a_function_is_shared_once() {
        let none = BTreeSet::new();
        let found = |function: &[u64], ours: &[u64]| -> Vec<(u32, usize, usize)> {
            let index = hand(&[function], &[]);
            Scanner::new(&index, &none)
                .candidates(ours)
                .iter()
                .map(|c| (c.function, c.shared, c.of))
                .collect()
        };
        // 1 to 5 are five in common, too few, though 1 stands twice.
        assert_eq!(found(&[1, 1, 2, 3, 4, 5], &range(1, 5)), []);
        // 1 to 6 are six of six.
        assert_eq!(found(&[1, 1, 2, 3, 4, 5, 6], &range(1, 6)), [(0, 6, 6)]);
    }

    // spec: none - phase plan E0, 2.8: "`explain` prints the finding at
    // that line and up to five reference candidates, best first". Seven
    // functions match equally; the first five in the index are shown.
    #[test]
    fn a_finding_names_at_most_five_reference_candidates() {
        let a = range(1, 6);
        let index = hand(&[&a, &a, &a, &a, &a, &a, &a], &[]);
        let none = BTreeSet::new();
        let scanner = Scanner::new(&index, &none);
        let ours = Prints {
            line: 1,
            prints: range(1, 6).into_iter().map(|hash| (hash, 0)).collect(),
        };
        let ordinals: Option<Vec<Option<u32>>> = scanner
            .copied(&ours)
            .map(|finding| finding.references.iter().map(|r| r.ordinal).collect());
        assert_eq!(
            ordinals,
            Some(vec![Some(1), Some(2), Some(3), Some(4), Some(5)])
        );
    }

    // spec: none - phase plan E0, 6.11: "`PV001` at score ≥ 0.5"; the
    // score is the share of the smaller set, as the module text says,
    // printed with two decimals: 99 of 100 is 0.99.
    #[test]
    fn the_score_is_printed_as_a_share_with_two_decimals() {
        let index = hand(&[&range(1, 100)], &[]);
        let none = BTreeSet::new();
        let scanner = Scanner::new(&index, &none);
        let ours = Prints {
            line: 3,
            prints: join(&[&range(1, 99), &[500]])
                .into_iter()
                .map(|hash| (hash, 0))
                .collect(),
        };
        let finding = scanner.copied(&ours);
        assert_eq!(
            finding.as_ref().map(|f| f.message.clone()),
            Some(format!(
                "99 of 100 fingerprints of the function are those of {}:1 (score 0.99)",
                alias("a.c")
            ))
        );
        assert_eq!(
            finding.map(|f| f
                .references
                .iter()
                .map(|r| r.note.clone())
                .collect::<Vec<_>>()),
            Some(vec!["99 of 100 fingerprints (score 0.99)".to_string()])
        );
    }

    const REFERENCE: &str = "/* Walk the ring until the marker comes round again. */\n\
        static const unsigned short gz_steps[] = { 3, 19, 41, 67, 113, 151, 211, 263, 331, 389 };\n\
        \n\
        static int gz_fold(gz_ring *ring, int count)\n\
        {\n\
            int total = 0;\n\
            int i;\n\
            for (i = 0; i < count; i++) {\n\
                if (ring->slots[i] > total)\n\
                    total = ring->slots[i] ^ (total << 3);\n\
                else\n\
                    total += gz_steps[i % 10] * 2;\n\
            }\n\
            while (total > 4096)\n\
                total = (total >> 1) - ring->bias;\n\
            if (count > 2 && ring->slots[0] == ring->slots[count - 1])\n\
                total ^= ring->bias * 31;\n\
            if (total < 0 || ring->bias == 7) {\n\
                total = -total + (ring->slots[1] & 255);\n\
                gz_mark(ring, total / 3, 0);\n\
            }\n\
            return total;\n\
        }\n";

    fn reference(background: &str) -> Index {
        let mut builder = Builder::default();
        builder.reference("lib/ring.c", REFERENCE, Lang::C);
        builder.background(background, Lang::C);
        builder.finish()
    }

    // spec: none - phase plan E0, 6.11, `PV001`, and 4.9: a function of
    // the reference written again in Rust with other names is found; a
    // function that does something else is not.
    #[test]
    fn a_function_translated_with_new_names_is_pv001() {
        let index = reference("");
        let none = BTreeSet::new();
        let scanner = Scanner::new(&index, &none);
        let ours = "\n\nfn squash(wheel: &Wheel, n: usize) -> i32\n{\n\
            let mut acc = 0;\n\
            for k in 0..n {\n\
                if wheel.cells[k] > acc {\n\
                    acc = wheel.cells[k] ^ (acc << 3);\n\
                } else {\n\
                    acc += JUMPS[k % 10] * 2;\n\
                }\n\
            }\n\
            while acc > 4096 {\n\
                acc = (acc >> 1) - wheel.offset;\n\
            }\n\
            if n > 2 && wheel.cells[0] == wheel.cells[n - 1] {\n\
                acc ^= wheel.offset * 31;\n\
            }\n\
            if acc < 0 || wheel.offset == 7 {\n\
                acc = -acc + (wheel.cells[1] & 255);\n\
                stamp(wheel, acc / 3, 0);\n\
            }\n\
            return acc;\n\
        }\n";
        let found = scanner.scan(ours, Lang::Rust);
        assert_eq!(found.len(), 1, "{found:?}");
        let finding = found.first().cloned().unwrap_or_else(|| unreachable!());
        assert_eq!((finding.code, finding.line), ("PV001", 4));
        let name = alias("lib/ring.c");
        assert!(
            finding.message.contains(&format!(
                "fingerprints of the function are those of {name}:1 (score "
            )),
            "{}",
            finding.message
        );
        assert!(!finding.message.contains("ring.c"));
        let pointed: Vec<(u32, Option<u32>, u32)> = finding
            .references
            .iter()
            .map(|r| (r.file, r.ordinal, r.line))
            .collect();
        assert_eq!(pointed, [(0, Some(1), 5)]);

        // The reference itself, read as ours, is itself: every
        // fingerprint, score 1.00.
        let itself = scanner.scan(REFERENCE, Lang::C);
        let first = itself
            .iter()
            .find(|f| f.code == "PV001")
            .map(|f| f.message.clone())
            .unwrap_or_default();
        let count = index.functions.first().map_or(0, |f| f.prints.len());
        assert!(count >= SHARED);
        assert_eq!(
            first,
            format!(
                "{count} of {count} fingerprints of the function are those of {name}:1 (score 1.00)"
            )
        );

        let other = "fn tally(items: &[Item]) -> usize {\n\
            let mut seen = 0;\n\
            let mut last = None;\n\
            for item in items {\n\
                match last {\n\
                    Some(kind) if kind == item.kind => continue,\n\
                    _ => { seen += 1; last = Some(item.kind); }\n\
                }\n\
                if seen == limit(items.len()) { break; }\n\
                report(seen, item.kind, item.size + 1);\n\
            }\n\
            return seen * 2 + usize::from(last.is_some());\n\
        }\n";
        assert_eq!(scanner.scan(other, Lang::Rust), []);
        // What the background holds is generic: nothing is left to find.
        let generic = reference(REFERENCE);
        assert_eq!(Scanner::new(&generic, &none).scan(ours, Lang::Rust), []);
        assert_eq!(Scanner::new(&generic, &none).scan(REFERENCE, Lang::C), []);
    }

    fn ints(values: &[u128]) -> Vec<Number> {
        values.iter().map(|v| Number::Int(*v)).collect()
    }

    // spec: none - phase plan E0, 6.11, `PV002`: "runs of at least 8
    // numeric literals found in the reference"; 4.1: "allow-list
    // suppresses exactly the listed hash".
    #[test]
    fn a_table_of_the_reference_is_pv002_unless_its_hash_is_allowed() {
        let index = reference("");
        let name = alias("lib/ring.c");
        let ours =
            "\nconst JUMPS: [u16; 10] = [3, 19, 41, 0x43, 113,\n    151, 211, 263, 331, 389];\n";
        let values = [3, 19, 41, 67, 113, 151, 211, 263, 331, 389];
        let run = numeric::hash(&ints(&values));
        let none = BTreeSet::new();
        let found = Scanner::new(&index, &none).scan(ours, Lang::Rust);
        assert_eq!(
            found,
            [Finding {
                code: "PV002",
                line: 2,
                message: format!(
                    "a run of 10 numeric literals has 3 windows of 8 in common with {name} (run {run:016x})"
                ),
                references: vec![Reference {
                    file: 0,
                    ordinal: None,
                    line: 2,
                    note: "3 windows of 8 numeric literals".to_string()
                }],
            }]
        );
        // Allowed by its hash, and by no other: not by the hash of the
        // first nine values, nor by that of a window.
        let allowed = BTreeSet::from([run]);
        assert_eq!(Scanner::new(&index, &allowed).scan(ours, Lang::Rust), []);
        let others = BTreeSet::from([
            numeric::hash(&ints(&values[..9])),
            numeric::hash(&ints(&values[..8])),
            run ^ 1,
        ]);
        assert_eq!(
            Scanner::new(&index, &others).scan(ours, Lang::Rust).len(),
            1
        );

        // A part of the table inside a longer run of ours is found at the
        // line where the common part begins.
        let longer = "const T: [u16; 11] = [1, 2,\n 19, 41, 67, 113,\n 151, 211, 263, 331, 5];";
        let found = Scanner::new(&index, &allowed).scan(longer, Lang::Rust);
        let all = numeric::hash(&ints(&[1, 2, 19, 41, 67, 113, 151, 211, 263, 331, 5]));
        assert_eq!(found.len(), 1);
        assert_eq!(found.first().map(|f| (f.code, f.line)), Some(("PV002", 2)));
        assert_eq!(
            found.first().map(|f| f.message.clone()),
            Some(format!(
                "a run of 11 numeric literals has 1 windows of 8 in common with {name} (run {all:016x})"
            ))
        );
        // Seven of its numbers, or the same numbers in another order, are
        // no finding; nor is the table when the background holds it.
        assert_eq!(
            Scanner::new(&index, &none).scan("[3, 19, 41, 67, 113, 151, 211, 9, 9]", Lang::Rust),
            []
        );
        assert_eq!(
            Scanner::new(&index, &none)
                .scan("[389, 331, 263, 211, 151, 113, 67, 41, 19, 3]", Lang::Rust),
            []
        );
        let generic = reference("int t[] = { 3, 19, 41, 67, 113, 151, 211, 263, 331, 389 };");
        assert_eq!(Scanner::new(&generic, &none).scan(ours, Lang::Rust), []);
    }

    // spec: none - phase plan E0, 6.11: "`PV003` for shared comment word
    // 5-grams".
    #[test]
    fn a_comment_of_the_reference_is_pv003() {
        let index = reference("");
        let name = alias("lib/ring.c");
        let none = BTreeSet::new();
        let ours = "fn f() {}\n// Now walk the ring until the\n// marker comes round, then stop.\nfn g() {}\n/* round again */\n// until the marker comes round again";
        let found = Scanner::new(&index, &none).scan(ours, Lang::Rust);
        // "walk the ring until the marker comes round" is 8 words of the
        // reference in a row: 4 shingles, the first on line 2. The second
        // block shares the two last shingles of the reference's six, fewer
        // than `STRETCH` (since step B1): no finding.
        assert_eq!(
            found,
            [Finding {
                code: "PV003",
                line: 2,
                message: format!("4 word 5-grams of this comment are in {name}"),
                references: vec![Reference {
                    file: 0,
                    ordinal: None,
                    line: 1,
                    note: "4 comment word 5-grams".to_string()
                }],
            },]
        );
        assert_eq!(
            Scanner::new(&index, &none).scan(
                "// walk the ring until that marker comes round again",
                Lang::Rust
            ),
            []
        );
        let generic = reference("// walk the ring until the marker comes round again");
        assert_eq!(Scanner::new(&generic, &none).scan(ours, Lang::Rust), []);
    }

    // spec: none - phase plan E0, 6.11, as fixed in step B1 by the user's
    // decision of 2026-12-13: a `PV003` needs at least 3 shared word
    // 5-grams in a row, a run of 7 words; on the real MuPDF tree one or
    // two shingles were plain English.
    #[test]
    fn pv003_needs_three_shared_shingles_in_a_row() {
        let index = reference("");
        let name = alias("lib/ring.c");
        let none = BTreeSet::new();
        let scan = |ours: &str| Scanner::new(&index, &none).scan(ours, Lang::Rust);
        // The reference's comment: "walk the ring until the marker comes
        // round again". Five words in a row are 1 shingle, six are 2, seven
        // are 3.
        assert_eq!(scan("// the marker comes round again"), []);
        assert_eq!(scan("// until the marker comes round again"), []);
        assert_eq!(
            scan("// ring until the marker comes round again"),
            [Finding {
                code: "PV003",
                line: 1,
                message: format!("3 word 5-grams of this comment are in {name}"),
                references: vec![Reference {
                    file: 0,
                    ordinal: None,
                    line: 1,
                    note: "3 comment word 5-grams".to_string()
                }],
            }]
        );
        // Two stretches of two, parted by a word the reference does not
        // have there, are not added up.
        assert_eq!(
            scan("// walk the ring until the marker\n// so\n// until the marker comes round again"),
            []
        );
    }

    // spec: none - the order stated at `findings`: by line, and on one
    // line by code.
    #[test]
    fn findings_come_in_the_order_of_the_text() {
        let index = reference("");
        let none = BTreeSet::new();
        let found = Scanner::new(&index, &none).scan(REFERENCE, Lang::C);
        let listed: Vec<(&str, u32)> = found.iter().map(|f| (f.code, f.line)).collect();
        assert_eq!(listed, [("PV003", 1), ("PV002", 2), ("PV001", 5)]);
    }

    /// Pieces that open what the tokenisers must close, or never close.
    const PIECES: [&str; 28] = [
        "{",
        "}",
        "(",
        ")",
        "[",
        "]",
        "\"",
        "'",
        "/*",
        "*/",
        "//",
        "\n",
        "\\",
        "#define ",
        "fn ",
        "0x",
        "1e",
        "17, ",
        "r#\"",
        "b'",
        "static int f(int a)",
        " = ",
        "->",
        "::",
        "é",
        "\u{0}",
        "for (i = 0; i < n; i++)",
        "/// Walk the ring until the marker comes round again.\n",
    ];

    /// The invariants of a scan of any text: every finding names a line
    /// of the text, and they come in the order of line and code.
    fn sound(text: &str, lang: Lang, index: &Index) -> Result<(), String> {
        let none = BTreeSet::new();
        let found = Scanner::new(index, &none).scan(text, lang);
        let lines = u32::try_from(text.split('\n').count()).unwrap_or(u32::MAX);
        let mut before = (0, "");
        for finding in &found {
            if finding.line == 0 || finding.line > lines {
                return Err(format!("line {} of {lines}", finding.line));
            }
            if (finding.line, finding.code) < before {
                return Err(format!("{} after {before:?}", finding.code));
            }
            before = (finding.line, finding.code);
        }
        Ok(())
    }

    // spec: none - CLAUDE.md, rule 9: "Hostile input never panics, hangs
    // or exhausts memory." The scan of any text in either language
    // returns, and what it returns names lines of that text.
    #[test]
    fn no_text_breaks_the_scan() {
        let index = reference("");
        prop::check(
            "scan_is_total",
            prop::cases(),
            |source| {
                let mut text = String::new();
                for _ in 0..source.size(60) {
                    match source.choice(3) {
                        0 => text.push_str(&String::from_utf8_lossy(&source.bytes(12))),
                        1 => text.push_str(
                            REFERENCE
                                .lines()
                                .nth(source.size(24))
                                .unwrap_or("int total = 0;"),
                        ),
                        _ => text.push_str(source.pick(&PIECES).copied().unwrap_or("")),
                    }
                }
                text
            },
            |text| {
                sound(text, Lang::C, &index)?;
                sound(text, Lang::Rust, &index)
            },
        );
    }

    /// Depth and length: each of `pieces` of one byte 100,000 times and
    /// each longer one as often as gives 100,000 bytes, alone and after
    /// the head of a function, in both languages.
    fn deep_texts_keep_the_scan_sound(pieces: &[&str]) {
        let index = reference("");
        for piece in pieces {
            let long = piece.repeat(100_000 / piece.len());
            for text in [
                long.clone(),
                format!("fn f() {{ {long}"),
                format!("int f() {{ {long}"),
            ] {
                for lang in [Lang::C, Lang::Rust] {
                    assert_eq!(sound(&text, lang, &index), Ok(()), "{piece:?}");
                }
            }
        }
    }

    /// The `q`-th of four near-equal slices of [`PIECES`]: the deep texts
    /// are four tests, so that the harness runs them side by side (phase
    /// plan E0, 6.14); together the slices take every piece once.
    fn quarter(q: usize) -> &'static [&'static str] {
        PIECES
            .chunks(PIECES.len().div_ceil(4))
            .nth(q)
            .unwrap_or_default()
    }

    // spec: none - CLAUDE.md, rule 9, as above: deep brackets and quotes.
    #[test]
    fn deep_brackets_and_quotes_keep_the_scan_sound() {
        deep_texts_keep_the_scan_sound(quarter(0));
    }

    // spec: none - CLAUDE.md, rule 9, as above: long comments, line
    // breaks, splices and directives.
    #[test]
    fn long_comments_and_lines_keep_the_scan_sound() {
        deep_texts_keep_the_scan_sound(quarter(1));
    }

    // spec: none - CLAUDE.md, rule 9, as above: long numbers, lists and
    // prefixed literals.
    #[test]
    fn long_literals_keep_the_scan_sound() {
        deep_texts_keep_the_scan_sound(quarter(2));
    }

    // spec: none - CLAUDE.md, rule 9, as above: long operators, paths,
    // characters outside ASCII and repeated statements.
    #[test]
    fn long_operators_and_statements_keep_the_scan_sound() {
        deep_texts_keep_the_scan_sound(quarter(3));
    }
}
