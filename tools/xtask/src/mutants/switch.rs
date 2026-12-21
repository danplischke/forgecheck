//! What the copy of a file gets besides its mutants: the switch module of
//! a crate root, the per-file key, bitset and `__m`, and the forwarding of
//! the run's variables through `env_clear()`. Phase plan E0, 6.10, "The
//! switch".

use super::schema::{self, Rewrite};
use std::collections::BTreeMap;
use testkit::rustlex::Span;

/// The text of the module `__mutants` (`runtime.rs`).
pub const RUNTIME: &str = include_str!("runtime.rs");

#[cfg(test)]
#[allow(dead_code)]
#[path = "runtime.rs"]
mod runtime;

/// What a file is in its crates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Place {
    /// It is the root of a target; `Some(true)` for a root with
    /// `#![no_std]`.
    pub root: Option<bool>,
    /// Its mutants are compiled in: a logic file outside test code.
    pub mutate: bool,
    /// It is compiled only under a `cfg` whose value on H is not known
    /// here; each of its mutants is counted under `cfg`.
    pub cfg: bool,
}

/// The key of the file `path` (its path in the workspace): 64-bit FNV-1a
/// (Fowler, Noll and Vo; offset basis `0xcbf29ce484222325`, prime
/// `0x100000001b3`).
pub fn key(path: &str) -> u64 {
    path.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Refuses a key that two paths share, given each path with its key.
///
/// # Errors
///
/// The two paths and their key.
pub fn distinct<'a>(files: impl IntoIterator<Item = (&'a str, u64)>) -> Result<(), String> {
    let mut seen: BTreeMap<u64, &str> = BTreeMap::new();
    for (path, key) in files {
        match seen.insert(key, path) {
            Some(other) if other != path => {
                return Err(format!("{other} and {path} have the same key {key:016x}"));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The items a file with `count` mutants and the key `key` gets at its
/// end.
pub fn items(key: u64, count: u32) -> String {
    let words = count.div_ceil(64);
    format!(
        "\n#[allow(dead_code)]\nconst __MUTANTS_FILE: u64 = 0x{key:016x};\n\
         #[allow(dead_code)]\nstatic __MUTANTS_SEEN: [::core::sync::atomic::AtomicU64; {words}] = \
         [const {{ ::core::sync::atomic::AtomicU64::new(0) }}; {words}];\n\
         #[allow(dead_code)]\npub(crate) fn __m(local: u32) -> bool {{\n    \
         crate::__mutants::on(__MUTANTS_FILE, local, &__MUTANTS_SEEN)\n}}\n"
    )
}

/// The module a crate root with the text `text` gets at its end, after
/// the `extern crate std;` that a `#![no_std]` root lacks: none where the
/// root has its own, and only off `test` where the root has its own
/// under `#[cfg(test)]`.
pub fn root(no_std: bool, text: &str) -> String {
    let std = match (no_std, own_std(text)) {
        (false, _) | (true, Some(false)) => "",
        (true, Some(true)) => "\n#[cfg(not(test))]\nextern crate std;",
        (true, None) => "\nextern crate std;",
    };
    format!(
        "{std}\n#[allow(dead_code, missing_docs, unreachable_pub)]\n\
         #[doc(hidden)]\nmod __mutants {{\n{RUNTIME}}}\n"
    )
}

/// Whether `text` has `extern crate std;`: `Some(true)` under
/// `#[cfg(test)]`, `Some(false)` without an attribute.
fn own_std(text: &str) -> Option<bool> {
    let tokens = schema::code(text);
    let word = |at: usize| schema::word(text, &tokens, at);
    (0..tokens.len())
        .find(|&at| {
            word(at) == "extern"
                // mutant-equivalent: (&& -> ||) in Rust, `std ;` follows
                // `extern` or `crate` only in `extern crate std;`.
                && word(at + 1) == "crate"
                && word(at + 2) == "std"
                && word(at + 3) == ";"
        })
        .map(|at| {
            let attribute = ["#", "[", "cfg", "(", "test", ")", "]"];
            at.checked_sub(attribute.len())
                .is_some_and(|start| (start..at).map(word).eq(attribute))
        })
}

/// The text written after each `.env_clear()` of the copy.
const FORWARD: &str = ".envs(crate::__mutants::forward())";

/// The places after which [`FORWARD`] is written: the end of each
/// `.env_clear()` of the code.
pub fn clears(text: &str) -> Vec<usize> {
    let tokens = schema::code(text);
    let word = |at: usize| schema::word(text, &tokens, at);
    // mutant-equivalent: (1 -> 2) a file of Rust does not begin with `.`.
    (1..tokens.len())
        .filter(|&at| {
            word(at - 1) == "."
                && word(at) == "env_clear"
                && word(at + 1) == "("
                && word(at + 2) == ")"
        })
        .filter_map(|at| tokens.get(at + 2).map(|token| token.span.end))
        .collect()
}

/// Writes [`FORWARD`] at each of `places` of `copy`, which are in
/// ascending order, and moves the spans of the mutants with the text: a
/// span that begins or ends at a place takes in what is written there,
/// since it belongs to the call before it.
fn forward(copy: &mut Rewrite, places: &[usize]) {
    // mutant-equivalent: (+ -> *, * -> +, * -> /) the capacity is a
    // hint; the text is the same.
    let mut out = String::with_capacity(copy.text.len() + places.len() * FORWARD.len());
    let mut at = 0;
    for &place in places {
        out.push_str(copy.text.get(at..place).unwrap_or_default());
        out.push_str(FORWARD);
        at = place;
    }
    out.push_str(copy.text.get(at..).unwrap_or_default());
    let moved = |offset: usize, end: bool| {
        let before = places
            .iter()
            .filter(|&&place| if end { place <= offset } else { place < offset })
            .count();
        offset + before * FORWARD.len()
    };
    for mutant in &mut copy.mutants {
        for span in mutant.text.iter_mut().chain([&mut mutant.site]) {
            *span = Span {
                start: moved(span.start, false),
                end: moved(span.end, true),
            };
        }
    }
    copy.text = out;
}

/// The copy of the file `path` with the text `text` from its rewriting
/// `copy`, or from its text where it is not mutated: the forwarding,
/// the switch, the flags of `place` and, for a crate root, its items.
pub fn finish(path: &str, text: &str, place: Place, copy: Option<Rewrite>) -> Rewrite {
    let mut copy = copy.unwrap_or_else(|| Rewrite {
        text: text.to_string(),
        mutants: Vec::new(),
        count: 0,
        ids: Vec::new(),
    });
    let places = clears(&copy.text);
    forward(&mut copy, &places);
    if copy.count > 0 {
        copy.text.push_str(&items(key(path), copy.count));
    }
    for mutant in &mut copy.mutants {
        mutant.cfg |= place.cfg;
    }
    if let Some(no_std) = place.root {
        copy.text.push_str(&root(no_std, text));
    }
    copy
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutants::exclude::Exclusions;
    use crate::mutants::schema::Crate;
    use std::collections::BTreeSet;

    /// The copy of the file `path` with the text `text`, with the mutants of
    /// the local numbers `removed` written back.
    ///
    /// # Errors
    ///
    /// As [`schema::analyse`].
    fn copy(
        path: &str,
        text: &str,
        place: Place,
        krate: &Crate,
        exclusions: &Exclusions,
        removed: &BTreeSet<u32>,
    ) -> Result<Rewrite, String> {
        let copy = if place.mutate {
            Some(schema::rewrite_without(text, krate, exclusions, removed)?)
        } else {
            None
        };
        Ok(finish(path, text, place, copy))
    }
    use std::ffi::{OsStr, OsString};
    use std::sync::atomic::AtomicU64;

    // spec: none - phase plan E0, 6.10, "Coverage pass" and "Mutant runs":
    // the run sets the variables the switch of the copy reads; xtask
    // compiles the switch only for its tests, so it keeps the names twice.
    #[test]
    fn the_run_sets_the_variables_the_switch_reads() {
        use crate::mutants::environment::{RUN, TRACE};
        assert_eq!((RUN, TRACE), (runtime::MUTANT, runtime::TRACE));
    }

    // spec: none - FNV-1a 64, the test vectors of Fowler, Noll and Vo's reference
    // suite (`""`, `"a"`, `"foobar"`), recomputed by hand in Python; the
    // key of a path is the hash of its bytes (plan 6.10, "The switch").
    #[test]
    fn the_key_is_fnv_1a_of_the_path() {
        assert_eq!(key(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(key("a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(key("foobar"), 0x8594_4171_f739_67e8);
        assert_eq!(key("tools/sim/src/lib.rs"), 0xede8_09dc_79be_050a);
    }

    // spec: none - Plan 6.10: "the rewriter checks that the keys of the run are
    // distinct and refuses with an environment error otherwise".
    #[test]
    fn keys_must_be_distinct() {
        assert_eq!(distinct([("a", 1), ("b", 2)]), Ok(()));
        assert_eq!(distinct([]), Ok(()));
        // The same path twice is one file, not a collision.
        assert_eq!(distinct([("a", 1), ("a", 1)]), Ok(()));
        assert_eq!(
            distinct([("a", 1), ("b", 2), ("c", 1)]),
            Err("a and c have the same key 0000000000000001".to_string())
        );
    }

    // spec: none - Plan 6.10: each rewritten file gets a bitset sized by its number of
    // mutants and an `__m` that calls `crate::__mutants::on`; as built in
    // A19a sub-step 3c, (4), `__m` is `pub(crate)`, since reads in other
    // files of the crate call it.
    #[test]
    fn a_file_gets_its_key_bitset_and_switch() {
        assert_eq!(
            items(0xab, 65),
            "\n#[allow(dead_code)]\nconst __MUTANTS_FILE: u64 = 0x00000000000000ab;\n\
             #[allow(dead_code)]\nstatic __MUTANTS_SEEN: [::core::sync::atomic::AtomicU64; 2] = \
             [const { ::core::sync::atomic::AtomicU64::new(0) }; 2];\n\
             #[allow(dead_code)]\npub(crate) fn __m(local: u32) -> bool {\n    \
             crate::__mutants::on(__MUTANTS_FILE, local, &__MUTANTS_SEEN)\n}\n"
        );
        assert!(items(1, 64).contains("[::core::sync::atomic::AtomicU64; 1]"));
        assert!(items(1, 1).contains("[::core::sync::atomic::AtomicU64; 1]"));
    }

    // spec: none - Plan 6.10: every crate root gets the module `__mutants`; a
    // `#![no_std]` root also gets `extern crate std;`.
    #[test]
    fn a_root_gets_the_switch_module() {
        let plain = root(false, "");
        assert!(plain.starts_with("\n#[allow(dead_code, missing_docs, unreachable_pub)]"));
        assert!(plain.contains("mod __mutants {\n"));
        assert!(plain.contains(RUNTIME));
        assert!(plain.ends_with("}\n"));
        assert!(!plain.starts_with("\nextern crate std;"));
        assert!(root(true, "").starts_with("\nextern crate std;\n"));
        assert_eq!(
            root(true, "").strip_prefix("\nextern crate std;"),
            Some(plain.as_str())
        );
    }

    // spec: none - Plan 6.10: "A crate root with `#![no_std]` also gets
    // `extern crate std;` in the copy only"; a root that already names
    // `std` (lint-os allows it under exactly `#[cfg(test)]`) must not get
    // it twice (E0259), but needs it where its own line is off.
    #[test]
    fn a_no_std_root_gets_std_once() {
        let module = root(false, "");
        let with = |line: &str| format!("{line}{module}");
        assert_eq!(root(true, "#![no_std]\n"), with("\nextern crate std;"));
        assert_eq!(
            root(true, "#![no_std]\n#[cfg(test)]\nextern crate std;\n"),
            with("\n#[cfg(not(test))]\nextern crate std;")
        );
        assert_eq!(
            root(true, "#![no_std]\n#[cfg(test)] extern crate std ;"),
            with("\n#[cfg(not(test))]\nextern crate std;")
        );
        assert_eq!(root(true, "#![no_std]\nextern crate std;\n"), module);
        // A renamed `std` binds another name.
        assert_eq!(
            root(true, "#![no_std]\nextern crate std as s;\n"),
            with("\nextern crate std;")
        );
        // Words in comments and strings are no item.
        assert_eq!(
            root(
                true,
                "#![no_std]\n// extern crate std;\nconst S: &str = \"extern crate std;\";\n"
            ),
            with("\nextern crate std;")
        );
        assert_eq!(root(false, "#[cfg(test)]\nextern crate std;\n"), module);
    }

    // spec: none - Plan 6.10: "every `.env_clear()` becomes
    // `.env_clear().envs(crate::__mutants::forward())`", a token rewrite:
    // not in strings or comments, not a definition, not a call without a
    // dot.
    #[test]
    fn env_clear_calls_are_found_on_the_tokens() {
        let text = "fn f(c: &mut C) { c.env_clear(); c . env_clear ( ).arg(1); }";
        let first = text.find("env_clear()").unwrap() + "env_clear()".len();
        let second = text.find("env_clear ( )").unwrap() + "env_clear ( )".len();
        assert_eq!(clears(text), vec![first, second]);
        let none = "fn env_clear() {}\n// c.env_clear()\nconst S: &str = \"c.env_clear()\";\n\
                    fn g() { env_clear(); c.env_clear; c.env_clear(1); c.env_clears(); }";
        assert_eq!(clears(none), Vec::<usize>::new());
    }

    // spec: none - Plan 6.10: the forwarding is written in test code too, and in every
    // copy of the text that the schema writes (both branches of a binary
    // mutant).
    #[test]
    fn the_copy_forwards_through_every_env_clear() {
        let text = "pub fn f(c: &mut C) -> bool { c.env_clear(); a(c.env_clear()) < 1 }\n\
                    #[cfg(test)]\nmod tests {\n    fn t(c: &mut C) { c.env_clear(); }\n}\n";
        let place = Place {
            mutate: true,
            ..Place::default()
        };
        let copy = copy(
            "x.rs",
            text,
            place,
            &Crate::default(),
            &Exclusions::default(),
            &BTreeSet::new(),
        )
        .unwrap();
        let written = copy.text.matches(&format!("env_clear(){FORWARD}")).count();
        assert_eq!(copy.text.matches("env_clear()").count(), written);
        // One in the statement, the operand in each variant of `<` and in
        // the original, and one in the test.
        assert_eq!(written, 1 + 4 + 1);
        // The spans of the mutants still point at what they wrote.
        for mutant in &copy.mutants {
            let own = mutant
                .text
                .map_or(Some(""), |text| text.text(&copy.text))
                .unwrap();
            let site = mutant.site.text(&copy.text).unwrap();
            assert!(site.contains(own), "{own:?} not in {site:?}");
            assert!(site.contains(&format!("__m({})", mutant.local)), "{site}");
        }
        let replaced = copy
            .mutants
            .iter()
            .find(|mutant| mutant.what.starts_with("replace < with <="))
            .unwrap();
        assert_eq!(
            replaced.text.and_then(|text| text.text(&copy.text)),
            Some(format!("(a(c.env_clear(){FORWARD})) <= (1)").as_str())
        );
    }

    // spec: none - phase plan E0, 6.10, "The build loop": a mutant
    // written back keeps the numbers of the others and the file its
    // bitset, so a file whose mutants are all written back still defines
    // the `__m` its modules use.
    #[test]
    fn a_file_with_every_mutant_written_back_keeps_its_items() {
        let text = "pub fn f(a: u8) -> bool { a < 1 }\n";
        let place = Place {
            mutate: true,
            ..Place::default()
        };
        let path = "crates/a/src/lib.rs";
        let all = copy(
            path,
            text,
            place,
            &Crate::default(),
            &Exclusions::default(),
            &BTreeSet::new(),
        )
        .unwrap();
        let removed: BTreeSet<u32> = (0..all.count).collect();
        let none = copy(
            path,
            text,
            place,
            &Crate::default(),
            &Exclusions::default(),
            &removed,
        )
        .unwrap();
        assert!(none.mutants.is_empty());
        assert_eq!(none.count, all.count);
        assert!(none.text.ends_with(&items(key(path), all.count)));
        assert!(!none.text.contains("__m(0)"));
    }

    // spec: none - Plan 6.10: a file without mutants gets no items, a root gets its
    // module, and a file that is not mutated is copied as it is apart from
    // the forwarding.
    #[test]
    fn the_copy_adds_what_the_place_asks_for() {
        let text = "pub fn f(a: u8) -> bool { a < 1 }\n";
        let of = |place| {
            copy(
                "crates/a/src/lib.rs",
                text,
                place,
                &Crate::default(),
                &Exclusions::default(),
                &BTreeSet::new(),
            )
            .unwrap()
        };
        let plain = of(Place::default());
        assert_eq!(plain.text, text);
        assert!(plain.mutants.is_empty());
        let mutated = of(Place {
            mutate: true,
            ..Place::default()
        });
        assert!(mutated.mutants.len() > 1);
        assert!(
            mutated
                .text
                .ends_with(&items(key("crates/a/src/lib.rs"), mutated.count))
        );
        assert!(mutated.mutants.iter().all(|mutant| !mutant.cfg));
        let root = of(Place {
            root: Some(true),
            ..Place::default()
        });
        assert_eq!(root.text, format!("{text}{}", super::root(true, text)));
        let both = of(Place {
            root: Some(false),
            mutate: true,
            cfg: true,
        });
        assert!(both.text.ends_with(&super::root(false, "")));
        assert!(both.text.contains("const __MUTANTS_FILE"));
        assert!(both.mutants.iter().all(|mutant| mutant.cfg));
        let none = copy(
            "a.rs",
            "pub struct S;\n",
            Place {
                mutate: true,
                ..Place::default()
            },
            &Crate::default(),
            &Exclusions::default(),
            &BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(none.text, "pub struct S;\n");
    }

    // spec: none - Plan 6.10: `on` records each id the first time in the process only,
    // through the file's bitset.
    #[test]
    fn a_mutant_is_traced_once() {
        let seen = [AtomicU64::new(0), AtomicU64::new(0)];
        assert!(runtime::first(&seen, 0));
        assert!(!runtime::first(&seen, 0));
        assert!(runtime::first(&seen, 63));
        assert!(runtime::first(&seen, 64));
        assert!(runtime::first(&seen, 127));
        assert!(!runtime::first(&seen, 127));
        assert!(!runtime::first(&seen, 128));
        assert_eq!(
            seen[0].load(std::sync::atomic::Ordering::Relaxed),
            1 | 1 << 63
        );
        assert_eq!(
            seen[1].load(std::sync::atomic::Ordering::Relaxed),
            1 | 1 << 63
        );
    }

    // spec: none - Plan 6.10: `FORGECHECK_MUTANT` is `<FILE_KEY>:<local>` in hexadecimal
    // and decimal; the trace line is the same id.
    #[test]
    fn the_variable_names_one_mutant() {
        let line = |file, local| {
            let mut buffer = [0; 28];
            let length = runtime::write_line(&mut buffer, file, local);
            String::from_utf8(buffer.get(..length).unwrap().to_vec()).unwrap()
        };
        assert_eq!(line(0xab, 7), "00000000000000ab:7\n");
        assert_eq!(line(0, 0), "0000000000000000:0\n");
        assert_eq!(line(0x1234, 10), "0000000000001234:10\n");
        assert_eq!(line(u64::MAX, u32::MAX), "ffffffffffffffff:4294967295\n");
        assert_eq!(runtime::active(None), None);
        let value = |text: &str| runtime::active(Some(OsStr::new(text)));
        assert_eq!(value("00000000000000ab:7"), Some((0xab, 7)));
        assert_eq!(
            value("ffffffffffffffff:4294967295"),
            Some((u64::MAX, u32::MAX))
        );
        assert_eq!(value(line(0x1234, 9).trim_end()), Some((0x1234, 9)));
        for wrong in [
            "",
            "ab",
            "ab:",
            ":7",
            "ab:7:1",
            "+ab:7",
            "ab:+7",
            "xy:7",
            "ab:0x7",
            "ab:4294967296",
            "10000000000000000:1",
        ] {
            let caught = std::panic::catch_unwind(|| value(wrong));
            assert!(caught.is_err(), "{wrong:?} was accepted");
        }
    }

    // spec: none - Plan 6.10, "The environment of a test": `forward()` carries the
    // `FORGECHECK_MUTANT*` variables and the three git variables.
    #[test]
    fn forward_keeps_the_run_and_git_variables() {
        let vars = [
            "FORGECHECK_MUTANT",
            "FORGECHECK_MUTANT_TRACE",
            "FORGECHECK_MUTANT_TOKEN",
            "FORGECHECK_MUTANTS",
            "FORGECHECK_MUTAN",
            "GIT_CEILING_DIRECTORIES",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_NOSYSTEM",
            "GIT_DIR",
            "PATH",
        ]
        .map(|name| (OsString::from(name), OsString::from(format!("v-{name}"))));
        let kept: Vec<String> = runtime::forwarded(vars.into_iter())
            .into_iter()
            .map(|(name, value)| format!("{}={}", name.to_string_lossy(), value.to_string_lossy()))
            .collect();
        assert_eq!(
            kept,
            [
                "FORGECHECK_MUTANT=v-FORGECHECK_MUTANT",
                "FORGECHECK_MUTANT_TRACE=v-FORGECHECK_MUTANT_TRACE",
                "FORGECHECK_MUTANT_TOKEN=v-FORGECHECK_MUTANT_TOKEN",
                "GIT_CEILING_DIRECTORIES=v-GIT_CEILING_DIRECTORIES",
                "GIT_CONFIG_GLOBAL=v-GIT_CONFIG_GLOBAL",
                "GIT_CONFIG_NOSYSTEM=v-GIT_CONFIG_NOSYSTEM",
            ]
        );
    }

    /// The first mutant of `a < 1`, with the spans and the flag given.
    fn mutant(site: Span, text: Option<Span>, cfg: bool) -> schema::Mutant {
        let place = Place {
            mutate: true,
            ..Place::default()
        };
        let all = copy(
            "a.rs",
            "pub fn f(a: u8) -> bool { a < 1 }\n",
            place,
            &Crate::default(),
            &Exclusions::default(),
            &BTreeSet::new(),
        )
        .unwrap();
        let mut mutant = all.mutants.into_iter().next().unwrap();
        mutant.site = site;
        mutant.text = text;
        mutant.cfg = cfg;
        mutant
    }

    // spec: none - Plan 6.10: "every `.env_clear()` becomes
    // `.env_clear().envs(crate::__mutants::forward())`"; as `forward`
    // says, a span that begins or ends at the place takes in what is
    // written there, and one before or after it keeps its text.
    #[test]
    fn a_span_at_a_place_takes_in_the_forwarding() {
        let place = "c.env_clear()".len();
        let span = |start, end| Span { start, end };
        let mut copy = Rewrite {
            text: "c.env_clear();x".to_string(),
            mutants: vec![
                mutant(span(0, place), Some(span(place, place + 1)), false),
                mutant(span(0, 1), Some(span(place + 1, place + 2)), false),
            ],
            count: 2,
            ids: Vec::new(),
        };
        forward(&mut copy, &[place]);
        assert_eq!(copy.text, format!("c.env_clear(){FORWARD};x"));
        let texts: Vec<(String, String)> = copy
            .mutants
            .iter()
            .map(|mutant| {
                let own = mutant.text.and_then(|text| text.text(&copy.text));
                let site = mutant.site.text(&copy.text);
                (site.unwrap().to_string(), own.unwrap().to_string())
            })
            .collect();
        assert_eq!(
            texts,
            [
                (format!("c.env_clear(){FORWARD}"), format!("{FORWARD};")),
                ("c".to_string(), "x".to_string())
            ]
        );
    }

    // spec: none - Plan 6.10: each rewritten file gets its key, bitset and
    // `__m`, also with a single mutant; a mutant counted under `cfg` stays
    // so in a file compiled under one.
    #[test]
    fn a_file_of_one_mutant_gets_its_items_and_keeps_cfg() {
        let one = Rewrite {
            text: "x".to_string(),
            mutants: vec![mutant(Span { start: 0, end: 1 }, None, true)],
            count: 1,
            ids: Vec::new(),
        };
        let place = Place {
            cfg: true,
            ..Place::default()
        };
        let done = finish("a.rs", "x", place, Some(one));
        assert_eq!(done.text, format!("x{}", items(key("a.rs"), 1)));
        assert!(done.mutants.iter().all(|mutant| mutant.cfg));
    }

    // spec: none - Plan 6.10: a root that names `std` itself gets no second
    // `extern crate std;` (E0259), also when that is its first item.
    #[test]
    fn a_root_that_begins_with_its_own_std_gets_none() {
        assert_eq!(root(true, "extern crate std;\n"), root(false, ""));
    }
}
