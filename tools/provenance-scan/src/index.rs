//! The index of a reference tree: what the scan compares our code with.
//! Phase plan E0, 2.8: "The index holds 64-bit fingerprints and positions,
//! lives under `target/`, is never committed, copied or packaged"; 6.11:
//! "fingerprints that also occur in the background tree (PDFium) or in
//! more than 20 reference functions are generic and ignored".
//!
//! Source: those two sentences. The file format is this step's design:
//! lines of text, written in one order only, read strictly.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{BuildHasherDefault, DefaultHasher};

use crate::classes::{classes, functions};
use crate::numeric::{Run, runs, windows};
use crate::raw::{Lang, fnv, tokens};
use crate::shingle::{Shingle, shingles};
use crate::winnow;

/// A fingerprint that occurs in more reference functions than this is
/// generic (plan 6.11: "more than 20"). For numeric windows and comment
/// shingles, which belong to no function, the count is of files.
pub const COMMON: usize = 20;

/// The first line of an index file.
pub const HEADER: &str = "provenance-scan index 1 k=12 w=8";

/// A `HashMap` whose hasher is SipHash with the fixed keys of
/// `DefaultHasher::new()`, not the keys `RandomState` draws at random for
/// each map. A key then lands in the same bucket in every run, so the count
/// of instructions of `provenance_index_synthetic` under Callgrind repeats
/// (phase plan E0, 5.2; the user's decision of 2026-12-09, as for
/// `spec-coverage`). The keys are fingerprints of files the user chose to
/// scan, so the defence of random keys against chosen collisions buys
/// nothing here.
pub type FixedMap<K, V> = HashMap<K, V, BuildHasherDefault<DefaultHasher>>;

/// The language of a file by its name: Rust for `.rs`; C for the
/// extensions of C and C++ sources and headers; nothing else is read.
pub fn language(path: &str) -> Option<Lang> {
    let (_, extension) = path.rsplit_once('.')?;
    match extension.to_ascii_lowercase().as_str() {
        "rs" => Some(Lang::Rust),
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" => Some(Lang::C),
        _ => None,
    }
}

/// What is taken from one function: where it begins and its fingerprints,
/// each hash once, with the line of the first token of its first k-gram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prints {
    /// The line of the opening brace of the body.
    pub line: u32,
    /// Hash and line, in the order of the text.
    pub prints: Vec<(u64, u32)>,
}

/// What is taken from one text, the same on both sides of the scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extract {
    /// Every function body, in the order in which they begin.
    pub functions: Vec<Prints>,
    /// Every run of numeric literals.
    pub runs: Vec<Run>,
    /// Every comment shingle.
    pub shingles: Vec<Shingle>,
}

/// Reads `text` in `lang`.
pub fn extract(text: &str, lang: Lang) -> Extract {
    let raw = tokens(text, lang);
    let functions = functions(text, &raw, lang)
        .into_iter()
        .map(|range| {
            let body = raw.get(range).unwrap_or_default();
            let read = classes(body, lang);
            let bytes: Vec<u8> = read.iter().map(|token| token.class as u8).collect();
            let mut seen = BTreeSet::new();
            let prints = winnow::prints(&bytes)
                .into_iter()
                .filter(|print| seen.insert(print.hash))
                .map(|print| {
                    (
                        print.hash,
                        // mutant-equivalent: a print's position is the start
                        // of one of its k-grams, all of which lie inside
                        // `read`, so `get` is never None and the default is
                        // never used.
                        read.get(print.pos).map_or(0, |token| token.line),
                    )
                })
                .collect();
            Prints {
                // mutant-equivalent: every function range holds at least
                // the `{` that opens its body and lies inside `raw`, so
                // `first()` is never None and the default is never used.
                line: body.first().map_or(0, |token| token.line),
                prints,
            }
        })
        .collect();
    Extract {
        functions,
        runs: runs(&raw),
        shingles: shingles(&raw),
    }
}

/// A place in the reference: a file, as an index into [`Index::files`],
/// and a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// The file.
    pub file: u32,
    /// The 1-based line.
    pub line: u32,
}

/// A function of the reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// The file, as an index into [`Index::files`].
    pub file: u32,
    /// Which function of its file it is, from 1, counting every body.
    pub ordinal: u32,
    /// The line of the opening brace.
    pub line: u32,
    /// The fingerprints that are not generic, with their lines.
    pub prints: Vec<(u64, u32)>,
}

/// The index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Index {
    /// The paths of the reference files, relative to the reference
    /// directory, sorted.
    pub files: Vec<String>,
    /// The functions that have a fingerprint that is not generic.
    pub functions: Vec<Function>,
    /// The windows of numeric runs that are not generic, each with the
    /// first place it stands at.
    pub numbers: BTreeMap<u64, Place>,
    /// The comment shingles that are not generic, likewise.
    pub shingles: BTreeMap<u64, Place>,
    /// Every hash that is generic: found in the background, or in more
    /// than [`COMMON`] functions or files of the reference.
    pub generic: BTreeSet<u64>,
}

/// The name under which a reference file appears in output: `ref:` and
/// eight hexadecimal digits of a hash of its path.
pub fn alias(path: &str) -> String {
    format!("ref:{:08x}", fnv(b'p', path.as_bytes()) & 0xffff_ffff)
}

/// Collects an index file by file, so that no more than one text is held.
#[derive(Debug, Default)]
pub struct Builder {
    reference: Vec<(String, Extract)>,
    background: BTreeSet<u64>,
}

impl Builder {
    /// Adds the reference file `path` (relative, with `/`) with its text.
    pub fn reference(&mut self, path: &str, text: &str, lang: Lang) {
        self.reference.push((path.to_string(), extract(text, lang)));
    }

    /// Adds a background text: all it holds is generic.
    pub fn background(&mut self, text: &str, lang: Lang) {
        let found = extract(text, lang);
        let prints = found.functions.iter().flat_map(|f| &f.prints).map(|p| p.0);
        let numbers = found.runs.iter().flat_map(windows).map(|w| w.0);
        let words = found.shingles.iter().map(|s| s.hash);
        self.background.extend(prints.chain(numbers).chain(words));
    }

    /// The index of what was added.
    pub fn finish(mut self) -> Index {
        self.reference.sort_by(|a, b| a.0.cmp(&b.0));
        let mut generic = self.background;
        // In how many functions a fingerprint stands, and in how many
        // files a window or a shingle, with the first place.
        let mut holders: FixedMap<u64, usize> = FixedMap::default();
        let mut numbers: BTreeMap<u64, (usize, Place)> = BTreeMap::new();
        let mut words: BTreeMap<u64, (usize, Place)> = BTreeMap::new();
        for (file, (_, found)) in (0u32..).zip(&self.reference) {
            for print in found.functions.iter().flat_map(|f| &f.prints) {
                *holders.entry(print.0).or_default() += 1;
            }
            let count = |into: &mut BTreeMap<u64, (usize, Place)>, places: Vec<(u64, u32)>| {
                let mut seen = BTreeSet::new();
                for (hash, line) in places {
                    if seen.insert(hash) {
                        into.entry(hash).or_insert((0, Place { file, line })).0 += 1;
                    }
                }
            };
            count(&mut numbers, found.runs.iter().flat_map(windows).collect());
            count(
                &mut words,
                found.shingles.iter().map(|s| (s.hash, s.line)).collect(),
            );
        }
        generic.extend(
            holders
                .iter()
                .filter(|(_, n)| **n > COMMON)
                .map(|(hash, _)| *hash),
        );
        for counted in [&numbers, &words] {
            generic.extend(
                counted
                    .iter()
                    .filter(|(_, (n, _))| *n > COMMON)
                    .map(|(hash, _)| *hash),
            );
        }
        let mut functions = Vec::new();
        for (file, (_, found)) in (0u32..).zip(&self.reference) {
            for (ordinal, function) in (1u32..).zip(&found.functions) {
                let prints: Vec<(u64, u32)> = function
                    .prints
                    .iter()
                    .filter(|print| !generic.contains(&print.0))
                    .copied()
                    .collect();
                if !prints.is_empty() {
                    functions.push(Function {
                        file,
                        ordinal,
                        line: function.line,
                        prints,
                    });
                }
            }
        }
        let kept = |counted: BTreeMap<u64, (usize, Place)>| -> BTreeMap<u64, Place> {
            counted
                .into_iter()
                .filter(|(hash, _)| !generic.contains(hash))
                .map(|(hash, (_, place))| (hash, place))
                .collect()
        };
        Index {
            files: self.reference.into_iter().map(|(path, _)| path).collect(),
            functions,
            numbers: kept(numbers),
            shingles: kept(words),
            generic,
        }
    }
}

/// A whole number below 2^32 in the one way it is written.
fn number(field: &str) -> Result<u32, String> {
    let canonical =
        field.bytes().all(|b| b.is_ascii_digit()) && (field == "0" || !field.starts_with('0'));
    field
        .parse()
        .ok()
        .filter(|_| canonical)
        .ok_or_else(|| format!("not a number: {field}"))
}

/// A hash as 16 hexadecimal digits in lower case.
fn hash(field: &str) -> Result<u64, String> {
    let canonical = field.len() == 16
        && field
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    u64::from_str_radix(field, 16)
        .ok()
        .filter(|_| canonical)
        .ok_or_else(|| format!("not a hash: {field}"))
}

impl Index {
    /// For every fingerprint, the functions of the reference that hold
    /// it, as indices into [`Index::functions`].
    pub fn holders(&self) -> FixedMap<u64, Vec<u32>> {
        let mut holders: FixedMap<u64, Vec<u32>> = FixedMap::default();
        for (at, function) in (0u32..).zip(&self.functions) {
            for print in &function.prints {
                holders.entry(print.0).or_default().push(at);
            }
        }
        holders
    }

    /// The index as the text of its file.
    pub fn write(&self) -> String {
        let mut text = format!("{HEADER}\n");
        for file in &self.files {
            text.push_str(&format!("file {file}\n"));
        }
        for function in &self.functions {
            text.push_str(&format!(
                "fn {} {} {}",
                function.file, function.ordinal, function.line
            ));
            for (hash, line) in &function.prints {
                text.push_str(&format!(" {hash:016x}:{line}"));
            }
            text.push('\n');
        }
        for (kind, places) in [("num", &self.numbers), ("shingle", &self.shingles)] {
            for (hash, place) in places {
                text.push_str(&format!(
                    "{kind} {hash:016x} {} {}\n",
                    place.file, place.line
                ));
            }
        }
        for hash in &self.generic {
            text.push_str(&format!("generic {hash:016x}\n"));
        }
        text
    }

    /// The index that the text of a file holds.
    ///
    /// # Errors
    ///
    /// Anything [`Index::write`] would not have written, with its line.
    pub fn read(text: &str) -> Result<Index, String> {
        let mut index = Index::default();
        let mut lines = text.split_inclusive('\n');
        if lines.next().and_then(|line| line.strip_suffix('\n')) != Some(HEADER) {
            return Err("line 1: not an index of this version".to_string());
        }
        // The kind of the last line, as its place in the order of kinds.
        let mut rank = 0;
        for (number, line) in (2usize..).zip(lines) {
            Self::read_line(&mut index, &mut rank, line)
                .map_err(|error| format!("line {number}: {error}"))?;
        }
        Ok(index)
    }

    fn read_line(index: &mut Index, rank: &mut usize, line: &str) -> Result<(), String> {
        let line = line.strip_suffix('\n').ok_or("the last line is cut off")?;
        let (kind, rest) = line.split_once(' ').unwrap_or((line, ""));
        let now = ["file", "fn", "num", "shingle", "generic"]
            .iter()
            .position(|known| *known == kind)
            .filter(|_| line.contains(' '))
            .ok_or_else(|| format!("not a line of an index: {kind}"))?;
        let ordered = |fine: bool| {
            if fine && now >= *rank {
                Ok(())
            } else {
                Err("out of order".to_string())
            }
        };
        let fields: Vec<&str> = rest.split(' ').collect();
        let file = |field: &str| -> Result<u32, String> {
            let file = number(field)?;
            if (file as usize) < index.files.len() {
                Ok(file)
            } else {
                Err(format!("no file {file}"))
            }
        };
        match (kind, fields.as_slice()) {
            ("file", _) => {
                if rest.is_empty() {
                    return Err("a file without a name".to_string());
                }
                ordered(index.files.last().is_none_or(|last| last.as_str() < rest))?;
                index.files.push(rest.to_string());
            }
            ("fn", [in_file, ordinal, at, prints @ ..]) => {
                let (ordinal, at) = (number(ordinal)?, number(at)?);
                let in_file = file(in_file)?;
                if prints.is_empty() {
                    return Err("a function without a fingerprint".to_string());
                }
                let prints = prints
                    .iter()
                    .map(|print| {
                        let (text, line) = print
                            .split_once(':')
                            .ok_or_else(|| format!("not a fingerprint: {print}"))?;
                        Ok((hash(text)?, number(line)?))
                    })
                    .collect::<Result<Vec<(u64, u32)>, String>>()?;
                ordered(
                    index
                        .functions
                        .last()
                        .is_none_or(|last| (last.file, last.ordinal) < (in_file, ordinal)),
                )?;
                index.functions.push(Function {
                    file: in_file,
                    ordinal,
                    line: at,
                    prints,
                });
            }
            ("fn", _) => return Err("a function without a fingerprint".to_string()),
            ("num" | "shingle", [text, in_file, at]) => {
                let place = Place {
                    file: file(in_file)?,
                    line: number(at)?,
                };
                let text = hash(text)?;
                let places = if kind == "num" {
                    &mut index.numbers
                } else {
                    &mut index.shingles
                };
                ordered(places.last_key_value().is_none_or(|(last, _)| *last < text))?;
                places.insert(text, place);
            }
            ("num" | "shingle", _) => return Err("4 fields expected".to_string()),
            (_, [text]) => {
                let text = hash(text)?;
                ordered(index.generic.last().is_none_or(|last| *last < text))?;
                index.generic.insert(text);
            }
            _ => return Err("2 fields expected".to_string()),
        }
        *rank = now;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::BuildHasher;
    use testkit::prop;

    // spec: none - phase plan E0, 5.2 and the user's decision of
    // 2026-12-09: a benchmark's count of instructions under Callgrind
    // repeats, which needs every map to hash a key the same way in every
    // run. Two maps built one after the other differ in their keys when
    // the hasher is seeded at random.
    #[test]
    fn the_holders_hash_a_fingerprint_alike_in_every_map() {
        let index = Index::read(&Builder::default().finish().write()).unwrap();
        let (first, second) = (index.holders(), index.holders());
        for print in [0u64, 1, 7, u64::MAX] {
            assert_eq!(
                first.hasher().hash_one(print),
                second.hasher().hash_one(print),
                "{print}"
            );
        }
    }

    // spec: none - the list of extensions at `language`.
    #[test]
    fn the_language_of_a_file_is_told_by_its_extension() {
        for path in [
            "a.c", "dir/b.h", "x.cc", "x.cpp", "x.cxx", "x.hpp", "x.hh", "X.C", "y.H",
        ] {
            assert_eq!(language(path), Some(Lang::C), "{path}");
        }
        assert_eq!(language("src/lib.rs"), Some(Lang::Rust));
        assert_eq!(language("a.RS"), Some(Lang::Rust));
        for path in [
            "a.txt", "c", "rs", "a.c.orig", "Makefile", "a.rs/", "", ".c/x",
        ] {
            assert_eq!(language(path), None, "{path}");
        }
    }

    /// A C function whose body is `n` statements `x = x <op> <step>;` with
    /// a pattern of operators that `salt` chooses, so that two salts share
    /// no run of 12 classes.
    fn body(salt: u32, statements: u32) -> String {
        let operators = ["+", "*", "^", "|", "<<", "/", "&", "-"];
        let mut text = String::from("{ ");
        let mut state = salt.wrapping_mul(2_654_435_761).wrapping_add(12_345);
        for _ in 0..statements {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let a = operators
                .get((state >> 16) as usize % 8)
                .copied()
                .unwrap_or("+");
            let b = operators
                .get((state >> 20) as usize % 8)
                .copied()
                .unwrap_or("+");
            let c = operators
                .get((state >> 24) as usize % 8)
                .copied()
                .unwrap_or("+");
            text.push_str(&format!("x = x {a} y {b} z {c} 3; "));
        }
        text.push('}');
        text
    }

    // spec: none - `extract`: one entry for every function body, with the
    // line of its brace; every fingerprint once, at the line of its first
    // token; the runs and shingles of the whole text.
    #[test]
    fn a_text_gives_its_functions_runs_and_shingles() {
        let text = format!(
            "/* one two three four five */\nint t[] = {{ 1, 2, 3, 4, 5, 6, 7, 8 }};\nint f(void)\n{}\nint g(void) {{ return 1; }}\n",
            body(1, 6).replace("; ", ";\n")
        );
        let found = extract(&text, Lang::C);
        assert_eq!(found.runs.len(), 1);
        assert_eq!(found.shingles.len(), 1);
        assert_eq!(found.functions.len(), 2);
        let f = found
            .functions
            .first()
            .map(|f| (f.line, f.prints.clone()))
            .unwrap_or_default();
        assert_eq!(f.0, 4);
        // 6 statements of 8 classes are 48 classes and 37 k-grams of 12;
        // each window of 8 of them gives at least one fingerprint, each
        // fingerprint stands in at most 8 windows: at least 4 of 30.
        assert!(f.1.len() >= 4, "{}", f.1.len());
        let mut hashes: Vec<u64> = f.1.iter().map(|p| p.0).collect();
        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), f.1.len());
        // The lines are those of the text, in order, inside the body.
        assert!(f.1.iter().all(|p| (4..=9).contains(&p.1)), "{:?}", f.1);
        assert!(
            f.1.windows(2)
                .all(|pair| pair.first().map(|p| p.1) <= pair.last().map(|p| p.1))
        );
        let g = found.functions.get(1).map(|g| (g.line, g.prints.len()));
        // `return 1` is 2 classes: one k-gram shorter than k gives none.
        assert_eq!(g, Some((11, 0)));
    }

    // spec: none - `alias`: "ref:" and the low 32 bits of the FNV-1a hash
    // of the path with the domain `p`, as eight digits. Phase plan E0,
    // 2.8: "`ref:<8 hex digits of the path hash>`".
    #[test]
    fn a_reference_file_is_named_by_eight_digits_of_its_path_hash() {
        let name = alias("source/a.c");
        assert_eq!(
            name,
            format!("ref:{:08x}", fnv(b'p', b"source/a.c") & 0xffff_ffff)
        );
        assert_eq!(name.len(), 12);
        assert_ne!(alias("source/b.c"), name);
        assert_eq!(alias(""), format!("ref:{:08x}", fnv(b'p', b"") as u32));
    }

    fn built(reference: &[(&str, String)], background: &[String]) -> Index {
        let mut builder = Builder::default();
        // Added out of order: the index sorts.
        for (path, text) in reference.iter().rev() {
            builder.reference(path, text, Lang::C);
        }
        for text in background {
            builder.background(text, Lang::C);
        }
        builder.finish()
    }

    // spec: none - phase plan E0, 2.8 and 6.11: the index holds the
    // functions of the reference with their fingerprints and positions.
    #[test]
    fn the_index_lists_files_and_functions_in_order() {
        let a = format!(
            "int a1(void) {}\nint a2(void) {{ return 0; }}\nint a3(void)\n{}\n",
            body(1, 6),
            body(2, 6)
        );
        let b = format!("int b1(void) {}\n", body(3, 6));
        let index = built(&[("z/a.c", a.clone()), ("b.c", b)], &[]);
        assert_eq!(index.files, ["b.c", "z/a.c"]);
        let listed: Vec<(u32, u32, u32)> = index
            .functions
            .iter()
            .map(|f| (f.file, f.ordinal, f.line))
            .collect();
        // `a2` has no fingerprint and no entry; `a3` keeps its ordinal 3.
        assert_eq!(listed, [(0, 1, 1), (1, 1, 1), (1, 3, 4)]);
        let extracted = extract(&a, Lang::C);
        assert_eq!(
            index.functions.get(1).map(|f| &f.prints),
            extracted.functions.first().map(|f| &f.prints)
        );
        assert!(index.generic.is_empty());
        let holders = index.holders();
        let first = index
            .functions
            .first()
            .and_then(|f| f.prints.first())
            .map(|p| p.0);
        assert_eq!(first.and_then(|hash| holders.get(&hash)), Some(&vec![0]));
        assert_eq!(
            holders.len(),
            index
                .functions
                .iter()
                .map(|f| f.prints.len())
                .sum::<usize>()
        );
    }

    // spec: none - phase plan E0, 6.11: "fingerprints that also occur in
    // the background tree (PDFium) or in more than 20 reference functions
    // are generic and ignored". 20 functions with one body keep their
    // fingerprints; the 21st makes them generic; a body of the background
    // is generic at once.
    #[test]
    fn what_the_background_holds_or_21_functions_share_is_generic() {
        let same = body(7, 6);
        let file = |functions: usize| -> String {
            (0..functions)
                .map(|n| format!("int f{n}(void) {same}\n"))
                .collect()
        };
        let own = format!("int own(void) {}\n", body(8, 6));
        let twenty = built(&[("a.c", file(20)), ("b.c", own.clone())], &[]);
        assert_eq!(twenty.functions.len(), 21);
        assert!(twenty.generic.is_empty());
        let more = built(&[("a.c", file(21)), ("b.c", own.clone())], &[]);
        let shared: BTreeSet<u64> = extract(&file(1), Lang::C)
            .functions
            .iter()
            .flat_map(|f| f.prints.iter().map(|p| p.0))
            .collect();
        assert!(!shared.is_empty());
        assert_eq!(more.generic, shared);
        // Only `own` is left, with what it had.
        assert_eq!(more.functions.len(), 1);
        assert_eq!(
            more.functions.first().map(|f| (f.file, f.ordinal)),
            Some((1, 1))
        );
        assert_eq!(
            more.functions.first().map(|f| &f.prints),
            twenty.functions.last().map(|f| &f.prints)
        );

        let with_background = built(
            &[("a.c", file(2)), ("b.c", own)],
            &[format!("void bg(void) {same}")],
        );
        assert_eq!(with_background.generic, shared);
        assert_eq!(with_background.functions.len(), 1);
    }

    // spec: none - the same rule for what belongs to no function: a
    // numeric window or a comment shingle in more than 20 files of the
    // reference, or in the background, is generic. The place is the first
    // in the order of the files.
    #[test]
    fn numeric_windows_and_shingles_are_indexed_with_their_first_place() {
        let table = "\n\nint t[] = { 11, 12, 13, 14, 15, 16, 17, 18, 19 };\n";
        let notice = "/* this file is part of the gizmo kit */\n";
        let files: Vec<(String, String)> = (0..21)
            .map(|n| {
                (
                    format!("f{n:02}.c"),
                    format!("{notice}{}", if n < 20 { table } else { "" }),
                )
            })
            .collect();
        let borrowed: Vec<(&str, String)> =
            files.iter().map(|(p, t)| (p.as_str(), t.clone())).collect();
        let index = built(&borrowed, &[]);
        // Two windows of the nine numbers, in 20 files: kept, at f00.c:4.
        let places: Vec<Place> = index.numbers.values().copied().collect();
        assert_eq!(places, [Place { file: 0, line: 4 }; 2]);
        // Eight words, four shingles, in 21 files: generic.
        assert!(index.shingles.is_empty());
        assert_eq!(index.generic.len(), 4);

        let fewer = built(borrowed.get(..20).unwrap_or_default(), &[]);
        assert_eq!(fewer.shingles.len(), 4);
        assert!(
            fewer
                .shingles
                .values()
                .all(|place| *place == Place { file: 0, line: 1 })
        );
        assert!(fewer.generic.is_empty());

        let background = built(borrowed.get(..2).unwrap_or_default(), &[table.to_string()]);
        assert!(background.numbers.is_empty());
        assert_eq!(background.shingles.len(), 4);
        assert_eq!(background.generic.len(), 2);
    }

    fn small() -> Index {
        Index {
            files: vec!["a.c".to_string(), "dir/b c.h".to_string()],
            functions: vec![
                Function {
                    file: 0,
                    ordinal: 2,
                    line: 7,
                    prints: vec![(0x1f, 8), (u64::MAX, 9)],
                },
                Function {
                    file: 1,
                    ordinal: 1,
                    line: 1,
                    prints: vec![(0, 1)],
                },
            ],
            numbers: BTreeMap::from([(0xabc, Place { file: 1, line: 30 })]),
            shingles: BTreeMap::from([
                (5, Place { file: 0, line: 2 }),
                (4, Place { file: 1, line: 3 }),
            ]),
            generic: BTreeSet::from([9, 0x10]),
        }
    }

    // spec: none - the format of the index file, written out by hand.
    // Phase plan E0, 2.8: "64-bit fingerprints and positions".
    #[test]
    fn the_index_file_is_lines_of_text_in_one_order() {
        let text = "provenance-scan index 1 k=12 w=8\n\
                    file a.c\n\
                    file dir/b c.h\n\
                    fn 0 2 7 000000000000001f:8 ffffffffffffffff:9\n\
                    fn 1 1 1 0000000000000000:1\n\
                    num 0000000000000abc 1 30\n\
                    shingle 0000000000000004 1 3\n\
                    shingle 0000000000000005 0 2\n\
                    generic 0000000000000009\n\
                    generic 0000000000000010\n";
        assert_eq!(small().write(), text);
        assert_eq!(Index::read(text), Ok(small()));
        assert_eq!(
            Index::default().write(),
            "provenance-scan index 1 k=12 w=8\n"
        );
        assert_eq!(
            Index::read("provenance-scan index 1 k=12 w=8\n"),
            Ok(Index::default())
        );
    }

    // spec: none - CLAUDE.md, rule 9, for the one file the tool reads back:
    // whatever `write` would not have written is refused with its line.
    #[test]
    fn an_index_file_that_was_not_written_by_the_tool_is_refused() {
        let good = small().write();
        let cases: [(&str, &str, &str); 20] = [
            (
                "provenance-scan index 1 k=12 w=8\n",
                "provenance-scan index 2 k=12 w=8\n",
                "line 1: not an index of this version",
            ),
            (
                "fn 1 1 1 0000000000000000:1\n",
                "fn 2 1 1 0000000000000000:1\n",
                "line 5: no file 2",
            ),
            (
                "fn 1 1 1 0000000000000000:1\n",
                "fn 1 1 1\n",
                "line 5: a function without a fingerprint",
            ),
            (
                "fn 1 1 1 0000000000000000:1\n",
                "fn 1 1\n",
                "line 5: a function without a fingerprint",
            ),
            (
                "fn 1 1 1 0000000000000000:1\n",
                "fn 1 1 0000000000000000:1\n",
                "line 5: not a number: 0000000000000000:1",
            ),
            (
                "fn 1 1 1 0000000000000000:1\n",
                "fn 1 1 1 0000000000000000\n",
                "line 5: not a fingerprint: 0000000000000000",
            ),
            (
                "fn 1 1 1 0000000000000000:1\n",
                "fn 1 1 1 00000000000000:1\n",
                "line 5: not a hash: 00000000000000",
            ),
            (
                "fn 1 1 1 0000000000000000:1\n",
                "fn 1 1 1 000000000000000G:1\n",
                "line 5: not a hash: 000000000000000G",
            ),
            (
                "fn 1 1 1 0000000000000000:1\n",
                "fn 1 1 1 +000000000000000:1\n",
                "line 5: not a hash: +000000000000000",
            ),
            (
                "fn 1 1 1 0000000000000000:1\n",
                "fn 1 1 1 000000000000000F:1\n",
                "line 5: not a hash: 000000000000000F",
            ),
            (
                "fn 1 1 1 0000000000000000:1\n",
                "fn 1 1 +1 0000000000000000:1\n",
                "line 5: not a number: +1",
            ),
            (
                "fn 1 1 1 0000000000000000:1\n",
                "fn 1 1 01 0000000000000000:1\n",
                "line 5: not a number: 01",
            ),
            (
                "fn 1 1 1 0000000000000000:1\n",
                "fn 1 1 4294967296 0000000000000000:1\n",
                "line 5: not a number: 4294967296",
            ),
            (
                "num 0000000000000abc 1 30\n",
                "num 0000000000000abc 1\n",
                "line 6: 4 fields expected",
            ),
            (
                "num 0000000000000abc 1 30\n",
                "num 0000000000000abc 1 30 1\n",
                "line 6: 4 fields expected",
            ),
            (
                "num 0000000000000abc 1 30\n",
                "num 0000000000000abc 2 30\n",
                "line 6: no file 2",
            ),
            (
                "shingle 0000000000000004 1 3\n",
                "word 0000000000000004 1 3\n",
                "line 7: not a line of an index: word",
            ),
            (
                "generic 0000000000000009\n",
                "generic 0000000000000009 1\n",
                "line 9: 2 fields expected",
            ),
            (
                "generic 0000000000000010\n",
                "generic 0000000000000010",
                "line 10: the last line is cut off",
            ),
            (
                "file dir/b c.h\n",
                "file dir/b c.h\nfile \n",
                "line 4: a file without a name",
            ),
        ];
        for (from, to, message) in cases {
            assert!(good.contains(from), "{from}");
            assert_eq!(
                Index::read(&good.replacen(from, to, 1)),
                Err(message.to_string()),
                "{to}"
            );
        }
        assert_eq!(
            Index::read(""),
            Err("line 1: not an index of this version".to_string())
        );
        // One order only: a file after a function, a hash out of order or
        // twice, a function out of order.
        for (text, message) in [
            (
                "fn 0 1 1 0000000000000001:1\nfile b\n",
                "line 4: out of order",
            ),
            (
                "generic 0000000000000002\ngeneric 0000000000000002\n",
                "line 4: out of order",
            ),
            (
                "generic 0000000000000002\ngeneric 0000000000000001\n",
                "line 4: out of order",
            ),
            (
                "num 0000000000000002 0 1\nnum 0000000000000001 0 1\n",
                "line 4: out of order",
            ),
            (
                "shingle 0000000000000002 0 1\nshingle 0000000000000002 0 1\n",
                "line 4: out of order",
            ),
            (
                "generic 0000000000000002\nnum 0000000000000003 0 1\n",
                "line 4: out of order",
            ),
            (
                "num 0000000000000002 0 1\nfn 0 1 1 0000000000000001:1\n",
                "line 4: out of order",
            ),
            (
                "fn 0 2 1 0000000000000001:1\nfn 0 2 1 0000000000000001:1\n",
                "line 4: out of order",
            ),
            (
                "fn 0 2 1 0000000000000001:1\nfn 0 1 1 0000000000000001:1\n",
                "line 4: out of order",
            ),
            ("file a\n", "line 3: out of order"),
            ("file 0\n", "line 3: out of order"),
        ] {
            let whole = format!("{HEADER}\nfile a\n{text}");
            assert_eq!(Index::read(&whole), Err(message.to_string()), "{text}");
        }
    }

    // spec: none - CLAUDE.md, "Property": parse(write(x)) is x for any
    // index, and reading any text returns and does not panic; a text that
    // is read is written back byte for byte.
    #[test]
    fn an_index_survives_its_file_and_no_text_breaks_the_reader() {
        prop::check(
            "index_round_trip",
            prop::cases(),
            |source| {
                let files: Vec<String> = (0..source.size(3)).map(|n| format!("f{n}")).collect();
                let count = files.len() as u64;
                let mut functions = Vec::new();
                if count > 0 {
                    for n in 0..source.size(4) {
                        functions.push(Function {
                            file: (count - 1) as u32,
                            ordinal: n as u32 + 1,
                            line: source.choice(9) as u32,
                            prints: (0..=source.size(3))
                                .map(|_| (source.choice(u64::MAX), source.choice(99) as u32))
                                .collect(),
                        });
                    }
                }
                let place = |source: &mut prop::Source| Place {
                    file: source.choice(count.saturating_sub(1)) as u32,
                    line: source.choice(7) as u32,
                };
                let mut numbers = BTreeMap::new();
                let mut shingles = BTreeMap::new();
                if count > 0 {
                    for _ in 0..source.size(3) {
                        numbers.insert(source.choice(50), place(source));
                        shingles.insert(source.choice(u64::MAX), place(source));
                    }
                }
                let generic = (0..source.size(3)).map(|_| source.choice(40)).collect();
                let index = Index {
                    files,
                    functions,
                    numbers,
                    shingles,
                    generic,
                };
                (index, source.bytes(40))
            },
            |(index, noise)| {
                let text = index.write();
                if Index::read(&text).as_ref() != Ok(index) {
                    return Err(format!("read back differently: {text}"));
                }
                // A damaged copy is read or refused, never a panic; when
                // it is read, it is what it says.
                let mut damaged = text.into_bytes();
                let at = noise.first().map_or(0, |b| usize::from(*b)) % damaged.len().max(1);
                damaged.splice(at..at, noise.iter().copied());
                let damaged = String::from_utf8_lossy(&damaged).into_owned();
                match Index::read(&damaged) {
                    Ok(read) if read.write() != damaged => {
                        Err(format!("accepted but not canonical: {damaged:?}"))
                    }
                    _ => Ok(()),
                }
            },
        );
    }
}
