//! The rewritten copy of every file the workspace's targets compile:
//! the roots from cargo metadata, the files they reach, what each crate
//! tells the rewriting, and the checks that the copy can be trusted.
//! Phase plan E0, 6.10, "The switch" and "Two trees".

use super::exclude::Exclusions;
use super::files::{self, Reached};
use super::link::{self, Facts, Roots};
use super::metadata::{self, Package};
use super::schema::{self, Crate, Links, Rewrite};
use super::switch::{self, Place};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use testkit::rustlex::{Literal, TokenKind};

/// The copy of one file that some root reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// Its path in the workspace.
    pub path: String,
    /// Its copy and its mutants.
    pub copy: Rewrite,
    /// The roots of the targets that reach it, in order.
    pub roots: Vec<String>,
}

/// The copies of the files that the targets of `packages` reach, by
/// path; `read` gives the text of a path in the workspace, or `None`
/// when there is no such file; `removed` gives, by path, the local
/// numbers of the mutants written back.
///
/// # Errors
///
/// What [`files::reach`] and [`schema::analyse`] refuse; a crate root that
/// sets `no_std` under `cfg_attr`; two files with the same key; and an
/// `include!`, `include_str!` or `include_bytes!` that names a file whose
/// copy is not its text, or that does not name one plain string.
pub fn prepare(
    packages: &[Package],
    read: &dyn Fn(&str) -> Option<String>,
    exclusions: &Exclusions,
    removed: &BTreeMap<String, BTreeSet<u32>>,
) -> Result<Vec<Prepared>, String> {
    let cache: RefCell<BTreeMap<String, Option<String>>> = RefCell::new(BTreeMap::new());
    let read = |path: &str| {
        cache
            .borrow_mut()
            .entry(path.to_string())
            .or_insert_with(|| read(path))
            .clone()
    };
    let roots = metadata::roots(packages);
    let reached = files::reach(&roots, &read)?;
    // What each crate says, merged over the crates that reach a file.
    let mut crates: BTreeMap<String, Crate> = BTreeMap::new();
    let mut root_paths: BTreeMap<String, bool> = BTreeMap::new();
    let mut reaching: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut module_paths: Roots = BTreeMap::new();
    for root in &roots {
        let path = files::normal(&root.path);
        let text = read(&path).unwrap_or_default();
        let own = files::reach(std::slice::from_ref(root), &read)?;
        let no_std = no_std(&path, &text)?;
        let texts: Vec<String> = own.iter().filter_map(|file| read(&file.path)).collect();
        let krate = Crate {
            defaults: texts
                .iter()
                .flat_map(|text| schema::defaults(text))
                .collect(),
            no_std,
            alloc: extern_alloc(&text),
            aliases: texts
                .iter()
                .flat_map(|text| schema::aliases(text))
                .collect(),
        };
        for file in own {
            module_paths
                .entry(path.clone())
                .or_default()
                .insert(file.path.clone(), file.modules.clone());
            let list = reaching.entry(file.path.clone()).or_default();
            if !list.contains(&path) {
                list.push(path.clone());
            }
            match crates.get_mut(&file.path) {
                Some(merged) => {
                    merged.defaults = merged
                        .defaults
                        .intersection(&krate.defaults)
                        .cloned()
                        .collect();
                    merged.no_std |= krate.no_std;
                    merged.alloc &= krate.alloc;
                }
                None => {
                    crates.insert(file.path, krate.clone());
                }
            }
        }
        root_paths.insert(path, no_std);
    }
    let texts: Vec<(Reached, String)> = reached
        .into_iter()
        .map(|file| {
            let text = read(&file.path).unwrap_or_default();
            (file, text)
        })
        .collect();
    let place = |file: &Reached, text: &str| Place {
        root: root_paths.get(&file.path).copied(),
        mutate: !file.test && !exclusions.file(&file.path, text),
        cfg: file.cfg,
    };
    // Plan 6.10, as built in A19a sub-step 3c: every file to be mutated
    // is analysed first, so that its reads of the constants of other
    // files of its crates can be linked.
    let mut analyses: BTreeMap<&str, schema::Analysis<'_>> = BTreeMap::new();
    for (file, text) in &texts {
        if !place(file, text).mutate {
            continue;
        }
        let krate = crates.get(&file.path).cloned().unwrap_or_default();
        let analysis = schema::analyse(text, &krate, exclusions)
            .map_err(|error| format!("{}: {error}", file.path))?;
        analyses.insert(&file.path, analysis);
    }
    let facts: BTreeMap<String, Facts> = analyses
        .iter()
        .map(|(path, analysis)| {
            let facts = Facts {
                outward: analysis.outward().to_vec(),
                imports: analysis.imports().to_vec(),
                exports: analysis.exports(),
            };
            (path.to_string(), facts)
        })
        .collect();
    let names: BTreeSet<String> = facts
        .values()
        .flat_map(|facts| facts.exports.iter().map(|export| export.name.clone()))
        .collect();
    let words: BTreeMap<String, BTreeMap<String, usize>> = texts
        .iter()
        .filter(|_| !names.is_empty())
        .map(|(file, text)| {
            let found = match analyses.get(file.path.as_str()) {
                Some(analysis) => analysis.count(&names),
                None => schema::count(text, &names),
            };
            (file.path.clone(), found)
        })
        .collect();
    let mut linked = link::link(&facts, &module_paths, &words);
    let none = BTreeSet::new();
    let unlinked = Links::default();
    let write = |file: &Reached, text: &str, linked: &link::Linked| {
        let removed = removed.get(&file.path).unwrap_or(&none);
        let links = linked.links.get(&file.path).unwrap_or(&unlinked);
        let copy = analyses
            .get(file.path.as_str())
            .map(|analysis| analysis.write(removed, links));
        switch::finish(&file.path, text, place(file, text), copy)
    };
    let mut prepared = Vec::with_capacity(texts.len());
    for (file, text) in &texts {
        let copy = write(file, text, &linked);
        let roots = reaching.remove(&file.path).unwrap_or_default();
        prepared.push(Prepared {
            path: file.path.clone(),
            copy,
            roots,
        });
    }
    // The numbers of the mutants of each item are known now; the files
    // that read items of other files are written again with them.
    let ids: BTreeMap<String, Vec<Vec<u32>>> = prepared
        .iter()
        .map(|file| (file.path.clone(), file.copy.ids.clone()))
        .collect();
    let readers = linked.fill(&ids);
    for ((file, text), done) in texts.iter().zip(&mut prepared) {
        if readers.contains(&file.path) {
            done.copy = write(file, text, &linked);
        }
    }
    switch::distinct(
        prepared
            .iter()
            // mutant-equivalent: not equivalent, but out of reach: the
            // filter changes the outcome only for two paths with the same
            // FNV-1a key, and no such pair of workspace paths is known.
            .filter(|file| file.copy.count > 0)
            .map(|file| (file.path.as_str(), switch::key(&file.path))),
    )?;
    let rewritten: BTreeSet<&str> = prepared
        .iter()
        .filter(|file| read(&file.path).is_none_or(|text| text != file.copy.text))
        .map(|file| file.path.as_str())
        .collect();
    for file in &prepared {
        includes(
            &file.path,
            &read(&file.path).unwrap_or_default(),
            &rewritten,
        )?;
    }
    Ok(prepared)
}

/// Whether the crate root `path` with the text `text` has `#![no_std]`.
fn no_std(path: &str, text: &str) -> Result<bool, String> {
    let tokens = schema::code(text);
    let word = |at: usize| schema::word(text, &tokens, at);
    let mut found = false;
    for at in 0..tokens.len() {
        if word(at) != "#" || word(at + 1) != "!" || word(at + 2) != "[" {
            continue;
        }
        match word(at + 3) {
            "no_std" if word(at + 4) == "]" => found = true,
            "cfg_attr" => {
                // mutant-equivalent: (2 -> 0, 2 -> 1) `close` passes over the
                // `#` and `!` to the `[`; (2 -> 3) the `(` after `cfg_attr`
                // closes just before the `]` in every `cfg_attr` Rust accepts.
                let end = schema::close(text, &tokens, at + 2).unwrap_or(tokens.len());
                // mutant-equivalent: (4 -> 0, 4 -> 3) the tokens `#`, `!`,
                // `[` and `cfg_attr` at `at` to `at + 3` are not `no_std`.
                if (at + 4..end).any(|inner| word(inner) == "no_std") {
                    return Err(format!(
                        "{path} sets `no_std` under `cfg_attr`, which the copy cannot follow"
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(found)
}

/// Whether `text` has `extern crate alloc`.
fn extern_alloc(text: &str) -> bool {
    let tokens = schema::code(text);
    let word = |at: usize| schema::word(text, &tokens, at);
    (0..tokens.len())
        .any(|at| word(at) == "extern" && word(at + 1) == "crate" && word(at + 2) == "alloc")
}

/// Refuses an `include!`, `include_str!` or `include_bytes!` of the file
/// `path` with the text `text` that names one of the `rewritten` files,
/// or that names what is not one plain string, which cannot be resolved
/// here.
fn includes(path: &str, text: &str, rewritten: &BTreeSet<&str>) -> Result<(), String> {
    let tokens = schema::code(text);
    let word = |at: usize| schema::word(text, &tokens, at);
    for (at, token) in tokens.iter().enumerate() {
        let name = word(at);
        if !matches!(name, "include" | "include_str" | "include_bytes")
            || token.kind != TokenKind::Ident
            || word(at + 1) != "!"
        {
            continue;
        }
        let line = text
            .get(..token.span.start)
            .unwrap_or_default()
            .matches('\n')
            .count()
            + 1;
        // mutant-equivalent: (2 -> 0, 2 -> 1) `close` passes over the
        // name and the `!` to the opening bracket.
        let one = schema::close(text, &tokens, at + 2) == Some(at + 4);
        let literal = tokens
            .get(at + 3)
            .filter(|literal| {
                one && matches!(
                    literal.kind,
                    TokenKind::Literal(Literal::Str | Literal::RawStr)
                )
            })
            .and_then(|literal| literal.span.text(text))
            .ok_or_else(|| format!("{path}:{line}: `{name}!` of what is not one plain string"))?;
        let named = files::normal(&format!(
            "{}/{}",
            files::folder(path),
            files::unquoted(literal)
        ));
        if rewritten.contains(named.as_str()) {
            return Err(format!(
                "{path}:{line}: `{name}!` names {named}, whose copy is rewritten"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutants::metadata::Target;

    fn package(name: &str, dir: &str, targets: &[(&str, &str)]) -> Package {
        Package {
            name: name.to_string(),
            dir: dir.to_string(),
            targets: targets
                .iter()
                .map(|(kind, path)| Target {
                    kinds: vec![kind.to_string()],
                    path: path.to_string(),
                })
                .collect(),
            depends: Vec::new(),
            variables: Vec::new(),
        }
    }

    fn run(
        packages: &[Package],
        files: &[(&str, &str)],
        exclusions: &str,
    ) -> Result<BTreeMap<String, Rewrite>, String> {
        let files: BTreeMap<String, String> = files
            .iter()
            .map(|(path, text)| (path.to_string(), text.to_string()))
            .collect();
        let exclusions = Exclusions::parse(&format!("kind\tpattern\treason\n{exclusions}"))?;
        let read = |path: &str| files.get(path).cloned();
        Ok(prepare(packages, &read, &exclusions, &BTreeMap::new())?
            .into_iter()
            .map(|prepared| (prepared.path, prepared.copy))
            .collect())
    }

    const F: &str = "pub fn f() -> bool {\n    true\n}\n";

    // spec: none - plan 6.10, "The switch": every crate root that cargo
    // metadata names gets the module `__mutants`, each rewritten file its
    // key, bitset and `__m`; files are found from the roots.
    #[test]
    fn roots_get_the_switch_and_reached_files_their_mutants() {
        let packages = [package(
            "a",
            "crates/a",
            &[
                ("lib", "crates/a/src/lib.rs"),
                ("bin", "crates/a/src/main.rs"),
            ],
        )];
        let copies = run(
            &packages,
            &[
                ("crates/a/src/lib.rs", "pub mod m;\n"),
                ("crates/a/src/m.rs", F),
                ("crates/a/src/main.rs", "fn main() {}\n"),
                ("crates/a/src/unreached.rs", F),
            ],
            "",
        )
        .unwrap();
        let paths: Vec<&str> = copies.keys().map(String::as_str).collect();
        assert_eq!(
            paths,
            [
                "crates/a/src/lib.rs",
                "crates/a/src/m.rs",
                "crates/a/src/main.rs"
            ]
        );
        let lib = copies.get("crates/a/src/lib.rs").unwrap();
        assert_eq!(lib.text, format!("pub mod m;\n{}", switch::root(false, "")));
        assert!(lib.mutants.is_empty());
        let m = copies.get("crates/a/src/m.rs").unwrap();
        // `true` -> `false`, and the body replaced by `true` and `false`;
        // the original value is no mutant, so two.
        assert_eq!(m.mutants.len(), 2, "{:?}", m.mutants);
        assert!(
            m.text
                .ends_with(&switch::items(switch::key("crates/a/src/m.rs"), 2)),
            "{}",
            m.text
        );
        assert!(!m.text.contains("mod __mutants"));
        let main = copies.get("crates/a/src/main.rs").unwrap();
        assert!(main.text.ends_with(&switch::root(false, "")));
    }

    // spec: none - phase plan E0, 6.10, "The build loop": a build that
    // shows no error in a searched function says nothing unless the
    // targets reaching its file were compiled, and the hash of a crate in
    // the cache covers its files: so each copy names the roots reaching
    // it.
    #[test]
    fn each_copy_names_the_roots_that_reach_it() {
        let packages = [package(
            "a",
            "crates/a",
            &[
                ("lib", "crates/a/src/lib.rs"),
                ("bin", "crates/a/src/main.rs"),
            ],
        )];
        let files = [
            ("crates/a/src/lib.rs", "pub mod m;\n"),
            ("crates/a/src/m.rs", F),
            ("crates/a/src/main.rs", "mod m;\nfn main() {}\n"),
        ];
        let read = |path: &str| {
            files
                .iter()
                .find(|(name, _)| *name == path)
                .map(|(_, text)| text.to_string())
        };
        let prepared = prepare(&packages, &read, &Exclusions::default(), &BTreeMap::new()).unwrap();
        let roots: Vec<(&str, Vec<&str>)> = prepared
            .iter()
            .map(|file| {
                (
                    file.path.as_str(),
                    file.roots.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(
            roots,
            [
                ("crates/a/src/lib.rs", vec!["crates/a/src/lib.rs"]),
                (
                    "crates/a/src/m.rs",
                    vec!["crates/a/src/lib.rs", "crates/a/src/main.rs"]
                ),
                ("crates/a/src/main.rs", vec!["crates/a/src/main.rs"]),
            ]
        );
    }

    // spec: none - plan 6.10, "The switch": test code is never rewritten
    // ("Uses in test code are not rewritten (test code never is)"), a file
    // on the exclusion list gets no mutant, and every root, a test root
    // too, gets `__mutants`, since its `env_clear()` calls forward through
    // it.
    #[test]
    fn test_targets_and_excluded_files_get_no_mutant() {
        let packages = [package(
            "a",
            "crates/a",
            &[
                ("lib", "crates/a/src/lib.rs"),
                ("test", "crates/a/tests/t.rs"),
                ("bench", "crates/a/benches/b.rs"),
            ],
        )];
        let lib = "pub mod kept;\npub mod gone;\n";
        let copies = run(
            &packages,
            &[
                ("crates/a/src/lib.rs", lib),
                ("crates/a/src/kept.rs", F),
                ("crates/a/src/gone.rs", F),
                ("crates/a/tests/t.rs", F),
                ("crates/a/benches/b.rs", F),
            ],
            "file\tcrates/a/src/gone.rs\tthe reason why this file is left out\n",
        )
        .unwrap();
        assert_eq!(copies.get("crates/a/src/kept.rs").unwrap().mutants.len(), 2);
        assert_eq!(copies.get("crates/a/src/gone.rs").unwrap().text, F);
        assert!(
            copies
                .get("crates/a/src/gone.rs")
                .unwrap()
                .mutants
                .is_empty()
        );
        for root in ["crates/a/tests/t.rs", "crates/a/benches/b.rs"] {
            let copy = copies.get(root).unwrap();
            assert!(copy.mutants.is_empty(), "{root}");
            assert_eq!(
                copy.text,
                format!("{F}{}", switch::root(false, "")),
                "{root}"
            );
        }
    }

    // spec: none - decision U8-E1 (docs/deviations.md, 2026-12-12): the
    // generated accessors are excluded "with that reason recorded". A
    // `generated` row leaves out the files below its directory that say
    // they were generated, and mutates a hand-written one put there.
    #[test]
    fn a_generated_row_leaves_out_only_the_generated_files_of_its_directory() {
        let packages = [package("a", "crates/a", &[("lib", "crates/a/src/lib.rs")])];
        let made = format!("//! The object.\n//!\n//! Generated by `tool`. Do not edit.\n\n{F}");
        let copies = run(
            &packages,
            &[
                (
                    "crates/a/src/lib.rs",
                    "#[path = \"gen/mod.rs\"]\npub mod g;\n",
                ),
                ("crates/a/src/gen/mod.rs", "pub mod made;\npub mod hand;\n"),
                ("crates/a/src/gen/made.rs", &made),
                ("crates/a/src/gen/hand.rs", F),
            ],
            "generated\tcrates/a/src/gen/\tgenerated accessors, decision U8-E1\n",
        )
        .unwrap();
        let made_copy = copies.get("crates/a/src/gen/made.rs").unwrap();
        assert!(made_copy.mutants.is_empty());
        assert_eq!(made_copy.text, made);
        assert_eq!(
            copies
                .get("crates/a/src/gen/hand.rs")
                .unwrap()
                .mutants
                .len(),
            2
        );
    }

    // spec: none - plan 6.10, "The switch": "A crate root with
    // `#![no_std]` also gets `extern crate std;` in the copy only"; the
    // values of the genre `value` follow the crate (`alloc::vec![V]` only
    // with `extern crate alloc`, `Default::default()` for the crate's own
    // types with `Default`, wherever in the crate they are declared).
    #[test]
    fn what_a_crate_root_says_reaches_each_file_of_the_crate() {
        let v = "pub fn v() -> Vec<u8> {\n    Vec::new()\n}\n";
        let t = "pub fn t() -> crate::d::Thing {\n    crate::d::Thing(1)\n}\n";
        let d = "#[derive(Default)]\npub struct Thing(pub u8);\n";
        let packages = [
            package("plain", "p", &[("lib", "p/lib.rs")]),
            package("bare", "b", &[("lib", "b/lib.rs")]),
            package("heap", "h", &[("lib", "h/lib.rs")]),
        ];
        let copies = run(
            &packages,
            &[
                ("p/lib.rs", "mod v;\nmod t;\nmod d;\n"),
                ("p/v.rs", v),
                ("p/t.rs", t),
                ("p/d.rs", d),
                ("b/lib.rs", "#![no_std]\nmod v;\nmod t;\n"),
                ("b/v.rs", v),
                ("b/t.rs", t),
                ("h/lib.rs", "#![no_std]\nextern crate alloc;\nmod v;\n"),
                ("h/v.rs", v),
            ],
            "",
        )
        .unwrap();
        let text = |path: &str| copies.get(path).unwrap().text.clone();
        assert!(text("p/lib.rs").ends_with(&switch::root(false, "")));
        assert!(text("b/lib.rs").ends_with(&switch::root(true, "")));
        assert!(text("h/lib.rs").ends_with(&switch::root(true, "")));
        assert!(text("p/v.rs").contains("vec![0]"));
        assert!(!text("p/v.rs").contains("alloc::vec!"));
        assert!(!text("b/v.rs").contains("vec!["));
        assert!(text("h/v.rs").contains("alloc::vec![0]"));
        assert!(text("p/t.rs").contains("Default::default()"));
        assert!(!text("b/t.rs").contains("Default::default()"));
    }

    // spec: none - plan 6.10, "The switch": a file reached from two roots
    // is rewritten once; what it may use must hold in each crate, so its
    // copy takes what all of them allow.
    #[test]
    fn a_file_of_two_crates_takes_what_both_allow() {
        let v = "pub fn v() -> Vec<u8> {\n    Vec::new()\n}\n";
        let packages = [
            package("std", "s", &[("lib", "s/lib.rs")]),
            package("heap", "h", &[("lib", "h/lib.rs")]),
        ];
        let copies = run(
            &packages,
            &[
                ("s/lib.rs", "#[path = \"../shared/v.rs\"]\nmod v;\n"),
                (
                    "h/lib.rs",
                    "#![no_std]\nextern crate alloc;\n#[path = \"../shared/v.rs\"]\nmod v;\n",
                ),
                ("shared/v.rs", v),
            ],
            "",
        )
        .unwrap();
        let shared = &copies.get("shared/v.rs").unwrap().text;
        assert!(shared.contains("Vec::new()"));
        assert!(!shared.contains("vec!["), "{shared}");
    }

    // spec: none - plan 6.10, "Two trees": "a test that includes a source
    // file with `include_str!` sees the rewritten text (none does today;
    // the rewriter refuses with an environment error naming the file if
    // one ever does)". What the include cannot be read for is refused too.
    #[test]
    fn an_include_of_a_rewritten_file_is_refused() {
        let packages = [package(
            "a",
            "a",
            &[("lib", "a/src/lib.rs"), ("test", "a/tests/t.rs")],
        )];
        let files = |test: &str| {
            run(
                &packages,
                &[
                    ("a/src/lib.rs", "pub mod m;\npub mod n;\n"),
                    ("a/src/m.rs", F),
                    ("a/src/n.rs", "pub struct N;\n"),
                    ("a/tests/t.rs", test),
                ],
                "",
            )
        };
        assert!(files("const N: &str = include_str!(\"../src/n.rs\");\n").is_ok());
        assert!(files("const D: &str = include_str!(\"data.txt\");\n").is_ok());
        assert_eq!(
            files("\nconst M: &str = include_str!(\"../src/m.rs\");\n"),
            Err(
                "a/tests/t.rs:2: `include_str!` names a/src/m.rs, whose copy is rewritten"
                    .to_string()
            )
        );
        assert_eq!(
            files("const L: &[u8] = core::include_bytes!(r\"../src/lib.rs\");\n"),
            Err(
                "a/tests/t.rs:1: `include_bytes!` names a/src/lib.rs, whose copy is rewritten"
                    .to_string()
            )
        );
        assert_eq!(
            files("include! { \"../src/m.rs\" }\n"),
            Err("a/tests/t.rs:1: `include!` names a/src/m.rs, whose copy is rewritten".to_string())
        );
        assert_eq!(
            files("const M: &str = include_str!(concat!(\"../src/\", \"m.rs\"));\n"),
            Err("a/tests/t.rs:1: `include_str!` of what is not one plain string".to_string())
        );
        assert!(files("fn include() {}\nconst S: &str = \"include_str!(x)\";\n").is_ok());
    }

    // spec: none - plan 6.10, "The switch": `#![no_std]` decides the
    // copy of the root; under `cfg_attr` its value on H is not known here.
    #[test]
    fn no_std_under_cfg_attr_is_refused() {
        let packages = [package("a", "a", &[("lib", "a/lib.rs")])];
        assert_eq!(
            run(
                &packages,
                &[("a/lib.rs", "#![cfg_attr(not(test), no_std)]\n")],
                ""
            ),
            Err(
                "a/lib.rs sets `no_std` under `cfg_attr`, which the copy cannot follow".to_string()
            )
        );
    }

    // spec: none - plan 6.10, "The switch": a root that is not there is
    // an error of the run, not a crate without files.
    #[test]
    fn a_missing_root_is_an_error() {
        let packages = [package("a", "a", &[("lib", "a/lib.rs")])];
        assert_eq!(
            run(&packages, &[], ""),
            Err("the root a/lib.rs is not there".to_string())
        );
    }

    // spec: none - plan 6.10, "Constants", as built in A19a sub-step 3c:
    // a read of a constant of another file of the crate is linked to that
    // file's mutants of the constant, which are `mixed` when a file of the
    // crate that is not analysed names the constant too.
    #[test]
    fn a_read_of_a_constant_of_another_file_is_linked() {
        let packages = [package("a", "c", &[("lib", "c/lib.rs")])];
        let copies = run(
            &packages,
            &[
                ("c/lib.rs", "pub mod a;\npub mod b;\n"),
                ("c/a.rs", "pub const N: u32 = 1;\n"),
                ("c/b.rs", "pub fn f() -> u32 {\n    crate::a::N + 1\n}\n"),
            ],
            "",
        )
        .unwrap();
        let b = &copies.get("c/b.rs").unwrap().text;
        assert!(b.contains("crate::a::__m("), "{b}");
        let mixed = |copies: &BTreeMap<String, Rewrite>| -> Vec<bool> {
            let a = copies.get("c/a.rs").unwrap();
            a.mutants.iter().map(|mutant| mutant.mixed).collect()
        };
        assert_eq!(mixed(&copies), [false, false]);
        let kept = run(
            &packages,
            &[
                ("c/lib.rs", "pub mod a;\npub mod b;\npub mod x;\n"),
                ("c/a.rs", "pub const N: u32 = 1;\n"),
                ("c/b.rs", "pub fn f() -> u32 {\n    crate::a::N + 1\n}\n"),
                ("c/x.rs", "pub fn g() -> u32 {\n    crate::a::N\n}\n"),
            ],
            "file\tc/x.rs\tthe reason why this file is left out\n",
        )
        .unwrap();
        // The excluded file keeps the original value of `N`.
        assert_eq!(mixed(&kept), [true, true]);
    }

    // spec: none - plan 6.10, "The switch": a file of two crates takes
    // what all of them allow, whichever crate comes first: `Default` only
    // where each crate has it, and `alloc` only where each has it.
    #[test]
    fn a_file_of_two_crates_takes_what_both_allow_in_either_order() {
        let t = "pub fn t() -> crate::d::Thing {\n    crate::d::Thing(1)\n}\n";
        let d = "#[derive(Default)]\npub struct Thing(pub u8);\n";
        let thing = "pub struct Thing(pub u8);\n";
        let v = "pub fn v() -> Vec<u8> {\n    Vec::new()\n}\n";
        let packages = [
            package("first", "f", &[("lib", "f/lib.rs")]),
            package("second", "s", &[("lib", "s/lib.rs")]),
        ];
        let shared = "#[path = \"../shared/t.rs\"]\nmod t;\n#[path = \"../shared/v.rs\"]\nmod v;\n";
        let copies = run(
            &packages,
            &[
                (
                    "f/lib.rs",
                    &format!("#![no_std]\nextern crate alloc;\nmod d;\n{shared}"),
                ),
                ("f/d.rs", d),
                ("s/lib.rs", &format!("#![no_std]\nmod d;\n{shared}")),
                ("s/d.rs", thing),
                ("shared/t.rs", t),
                ("shared/v.rs", v),
            ],
            "",
        )
        .unwrap();
        let text = |path: &str| copies.get(path).unwrap().text.clone();
        assert!(!text("shared/t.rs").contains("Default::default()"));
        assert!(
            !text("shared/v.rs").contains("vec!["),
            "{}",
            text("shared/v.rs")
        );
    }

    // spec: none - plan 6.10, "The switch": a file of two `no_std` crates
    // stays `no_std`.
    #[test]
    fn a_file_of_two_bare_crates_is_bare() {
        let v = "pub fn v() -> Vec<u8> {\n    Vec::new()\n}\n";
        let packages = [
            package("one", "o", &[("lib", "o/lib.rs")]),
            package("two", "t", &[("lib", "t/lib.rs")]),
        ];
        let lib = "#![no_std]\n#[path = \"../shared/v.rs\"]\nmod v;\n";
        let copies = run(
            &packages,
            &[("o/lib.rs", lib), ("t/lib.rs", lib), ("shared/v.rs", v)],
            "",
        )
        .unwrap();
        let shared = &copies.get("shared/v.rs").unwrap().text;
        assert!(!shared.contains("vec!["), "{shared}");
    }

    // spec: none - plan 6.10, "The switch": only the inner attribute
    // `#![no_std]` makes a crate `no_std`; `cfg_attr` is refused only
    // when `no_std` stands within its own brackets.
    #[test]
    fn no_std_is_the_inner_attribute_alone() {
        for (text, expected) in [
            ("#![no_std]\n", Ok(true)),
            ("#[no_std]\n", Ok(false)),
            ("x![no_std]\n", Ok(false)),
            ("#!(no_std)\n", Ok(false)),
            ("!#[no_std]\n", Ok(false)),
            ("#![no_std(x)]\n", Ok(false)),
            ("#![cfg_attr(test, x)]\nfn no_std() {}\n", Ok(false)),
            ("#![allow(x)]\n#![cfg_attr(test, no_std)]\n", Err(())),
            ("#![cfg_attr(test, no_std)]\n", Err(())),
            ("#![cfg_attr no_std]\n", Err(())),
            (
                "#![allow(x)]\n#![cfg_attr(all(not(test)), no_std)]\n",
                Err(()),
            ),
        ] {
            assert_eq!(no_std("p", text).map_err(|_| ()), expected, "{text}");
        }
    }

    // spec: none - plan 6.10, "The switch": `alloc::vec!` needs `extern
    // crate alloc`, wherever in the root it stands.
    #[test]
    fn extern_crate_alloc_is_found_from_the_first_token_on() {
        for (text, expected) in [
            ("extern crate alloc;\n", true),
            ("#![no_std]\nextern crate alloc;\n", true),
            ("extern crate std;\n", false),
            ("use x::alloc;\n", false),
            ("extern \"C\" { fn alloc(); }\n", false),
            ("extern fn alloc() {}\n", false),
        ] {
            assert_eq!(extern_alloc(text), expected, "{text}");
        }
    }

    // spec: none - plan 6.10, "Two trees": only `include!`,
    // `include_str!` and `include_bytes!` of one plain string are
    // resolved; another macro is left alone.
    #[test]
    fn includes_are_read_only_from_the_three_macros() {
        let rewritten = BTreeSet::from(["a/m.rs"]);
        let check = |text: &str| includes("a/t.rs", text, &rewritten);
        assert_eq!(check("include_str!(\"x.rs\");\n"), Ok(()));
        assert_eq!(check("println!(a);\n"), Ok(()));
        assert_eq!(
            check("include_str!(\"m.rs\", x);\n"),
            Err("a/t.rs:1: `include_str!` of what is not one plain string".to_string())
        );
        assert_eq!(
            check("include_str!(\"m.rs\");\n"),
            Err("a/t.rs:1: `include_str!` names a/m.rs, whose copy is rewritten".to_string())
        );
    }
}
