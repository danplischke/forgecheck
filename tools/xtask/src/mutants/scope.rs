//! What of one file a run looks at: which crate owns it, which of its
//! lines are in the diff, and which supplement mutants fall on them.
//! Phase plan E0, 6.10. Nothing here runs a program.

use super::exclude::Exclusions;
use super::files::Reached;
use super::judge::{self, FileFacts};
use super::metadata::Package;
use super::schema;
use super::source::Source;
use std::collections::BTreeSet;

/// A member of the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// Its directory from the root, as the root manifest names it.
    pub dir: String,
    /// The name of its package.
    pub package: String,
}

/// The member whose logic the file `path` is: a `.rs` file below the
/// member's `src/`. Tests, benches, build scripts and fixtures are not
/// mutated, and neither is a file of no member.
pub fn owner<'a>(members: &'a [Member], path: &str) -> Option<&'a Member> {
    members.iter().find(|member| {
        let below = match member.dir.as_str() {
            "." | "" => Some(path),
            dir => path
                .strip_prefix(dir)
                .and_then(|rest| rest.strip_prefix('/')),
        };
        below.is_some_and(|rest| rest.starts_with("src/") && rest.ends_with(".rs"))
    })
}

/// Reads the file `path` with the content `text`: what the judgement
/// needs of it. `changed` holds the lines in the diff, or is `None` for the
/// whole file; the result's `changed` is widened by [`judge::widen`].
///
/// # Errors
///
/// The file is not Rust that `testkit::rustlex` can read.
pub fn scoped(
    path: &str,
    text: &str,
    changed: Option<&BTreeSet<usize>>,
    exclusions: &Exclusions,
) -> Result<FileFacts, String> {
    let source = Source::parse(text).map_err(|error| format!("{path}: {error}"))?;
    let excuses = source.excuses();
    let logic = logic_lines(path, &source, exclusions);
    let logic_changed =
        changed.and_then(|changed| changed.iter().find(|line| logic.contains(line)).copied());
    let mut changed = changed.cloned();
    if let (Some(changed), Ok(excuses)) = (changed.as_mut(), &excuses) {
        judge::widen(changed, excuses);
    }
    Ok(FileFacts {
        excuses,
        changed,
        logic_changed,
    })
}

/// The lines of `path` a change of which is a change of logic: those
/// that carry code between the braces of the body of a function that is
/// neither test code nor excluded, outside the places of
/// [`schema::silent`].
pub fn logic_lines(path: &str, source: &Source<'_>, exclusions: &Exclusions) -> BTreeSet<usize> {
    if exclusions.file(path, source.text) {
        return BTreeSet::new();
    }
    let silent = schema::silent(source.text);
    source
        .code
        .iter()
        .filter(|token| {
            source.logic(token)
                && mutable(source, exclusions, token.span.start)
                && !silent.iter().any(|span| schema::within(token.span, *span))
        })
        .map(|token| source.line(token.span.start))
        .collect()
}

/// Whether the code at `offset` is mutated at all: not test code, and not
/// in a function or trait implementation that is excluded.
fn mutable(source: &Source<'_>, exclusions: &Exclusions, offset: usize) -> bool {
    if source.in_test(offset) {
        return false;
    }
    source.function(offset).is_none_or(|function| {
        !exclusions.function(&function.name)
            && !function
                .implements
                .as_deref()
                .is_some_and(|name| exclusions.trait_impl(name))
    })
}

/// The files of `reached` whose code a target compiles on H outside test
/// code: the logic files a run may judge. A file that only test code
/// reaches, or that only a `cfg` false on H declares (so that no root
/// reaches it), has no place where a mutant is generated (plan 6.10,
/// "Where nothing is mutated").
pub fn compiled(reached: &[Reached]) -> BTreeSet<String> {
    reached
        .iter()
        .filter(|file| !file.test)
        .map(|file| file.path.clone())
        .collect()
}

/// The directories of the packages whose tests a run asks: those in
/// `scope`, and every package that depends on one of them, directly or
/// through others.
pub fn askers(packages: &[Package], scope: &BTreeSet<String>) -> BTreeSet<String> {
    let mut askers = scope.clone();
    loop {
        let before = askers.len();
        for package in packages {
            if package.depends.iter().any(|dir| askers.contains(dir)) {
                askers.insert(package.dir.clone());
            }
        }
        if askers.len() == before {
            return askers;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutants::files::{self, Root};
    use crate::mutants::source::Excuse;
    use std::collections::BTreeMap;

    // spec: none - phase plan E0, 6.10: "zero mutants generated while a
    // logic file is in the diff"; a logic file is read here as a `.rs`
    // file below `src/` of a workspace member (row A16).
    #[test]
    fn a_logic_file_is_a_source_file_of_a_member() {
        let member = |dir: &str, package: &str| Member {
            dir: dir.to_string(),
            package: package.to_string(),
        };
        let members = [
            member("tools/xtask", "xtask"),
            member("tools/xtask/demo", "demo"),
            member("crates/a", "a"),
            member(".", "root"),
        ];
        for (path, package) in [
            ("tools/xtask/src/lib.rs", Some("xtask")),
            ("tools/xtask/src/mutants/diff.rs", Some("xtask")),
            ("tools/xtask/demo/src/x/y.rs", Some("demo")),
            ("src/main.rs", Some("root")),
            ("tools/xtask/tests/a.rs", None),
            ("tools/xtask/build.rs", None),
            ("tools/xtask/src/a.txt", None),
            ("tools/xtask/src/rs", None),
            ("crates/ab/src/lib.rs", None),
            ("crates/src/lib.rs", None),
            ("docs/src/lib.rs", None),
        ] {
            assert_eq!(
                owner(&members, path).map(|member| member.package.as_str()),
                package,
                "{path}"
            );
        }
        assert_eq!(owner(&members[..3], "src/main.rs"), None);
    }

    const TEXT: &str = "pub fn over(n: u32) -> bool {
    // mutant-equivalent: no caller ever reaches the limit
    n > 64
}
fn main() { run(5); }
pub fn log(v: &mut Vec<u32>) {
    v.push(1);
}
";
    const MAIN: &str = "kind\tpattern\treason\nfunction\tmain\tcovered by the integration tests\n";

    fn read(changed: Option<&[usize]>, exclude: &str) -> FileFacts {
        let changed: Option<BTreeSet<usize>> = changed.map(|lines| lines.iter().copied().collect());
        let exclusions = Exclusions::parse(exclude).unwrap();
        scoped("a/src/lib.rs", TEXT, changed.as_ref(), &exclusions).unwrap()
    }

    // spec: none - decision U8-E1 (docs/deviations.md, 2026-12-12): a
    // file that a `generated` row leaves out has no logic lines, so a
    // change to it is no change of logic; one without the marker has.
    #[test]
    fn a_generated_file_left_out_has_no_logic_lines() {
        let exclusions = Exclusions::parse(
            "kind\tpattern\treason\ngenerated\ta/src/gen/\tgenerated accessors, decision U8-E1\n",
        )
        .unwrap();
        let made = format!("//! Generated by `tool`.\n{TEXT}");
        let facts = scoped(
            "a/src/gen/x.rs",
            &made,
            Some(&BTreeSet::from([4])),
            &exclusions,
        )
        .unwrap();
        assert_eq!(facts.logic_changed, None);
        let facts = scoped(
            "a/src/gen/x.rs",
            TEXT,
            Some(&BTreeSet::from([3])),
            &exclusions,
        )
        .unwrap();
        assert_eq!(facts.logic_changed, Some(3));
    }

    // spec: none - phase plan E0, 6.10: `--full` mutates every line,
    // `--changed` "the lines that differ"; "No silent pass" needs to know
    // whether logic changed; excluded code is no logic for this purpose.
    #[test]
    fn the_facts_of_a_file_follow_the_lines_in_scope() {
        let excuse = Ok(vec![Excuse {
            comment: 2,
            target: 3,
            reach: false,
        }]);
        assert_eq!(
            read(None, MAIN),
            FileFacts {
                excuses: excuse.clone(),
                changed: None,
                logic_changed: None
            }
        );

        // The comment changed: its line of code comes into scope, and no
        // logic changed.
        assert_eq!(
            read(Some(&[2]), MAIN),
            FileFacts {
                excuses: excuse.clone(),
                changed: Some(BTreeSet::from([2, 3])),
                logic_changed: None
            }
        );

        let facts = read(Some(&[1, 7, 8]), MAIN);
        assert_eq!(facts.changed, Some(BTreeSet::from([1, 7, 8])));
        // Lines 1 and 8 hold a signature and a closing brace: the first
        // line of logic among the three is line 7.
        assert_eq!(facts.logic_changed, Some(7));
        assert_eq!(read(Some(&[8]), MAIN).logic_changed, None);
        assert_eq!(read(Some(&[6]), MAIN).logic_changed, None);
        assert_eq!(read(Some(&[3]), MAIN).logic_changed, Some(3));

        // `main` is excluded: a change in it is no change of logic.
        assert_eq!(
            read(Some(&[5]), MAIN),
            FileFacts {
                excuses: excuse.clone(),
                changed: Some(BTreeSet::from([5])),
                logic_changed: None
            }
        );
        assert_eq!(read(Some(&[5]), "").logic_changed, Some(5));

        let file = "kind\tpattern\treason\nfile\ta/src/\tprocess glue of the fixture\n";
        assert_eq!(read(Some(&[7]), file).logic_changed, None);
        let log = "kind\tpattern\treason\nfunction\tlog\tprocess glue of the fixture\n";
        assert_eq!(read(Some(&[7]), log).logic_changed, None);
        assert_eq!(read(Some(&[3, 7]), log).logic_changed, Some(3));
    }

    /// Code in each place of 6.10's "Where nothing is mutated" that lies
    /// inside a function's body, beside code that is mutated.
    const SILENT: &str = "pub fn read(v: &[u8]) -> u8 {
    unsafe { *v.as_ptr() }
}
pub unsafe fn at(p: *const u8) -> u8 {
    p.read()
}
pub const fn twice(n: u32) -> u32 {
    n * 2
}
#[cfg(target_arch = \"x86_64\")]
fn wide(n: u32) -> u32 {
    n + 1
}
pub fn both(v: &[u8]) -> u8 {
    let k = const { 3 };
    unsafe { *v.as_ptr() } + k
}
#[cfg(target_arch = \"aarch64\")]
fn here(n: u32) -> u32 {
    n + 1
}
#[cfg(target_arch = \"x86_64\")]
mod x86 {
    pub fn wide(n: u32) -> u32 {
        n + 1
    }
}
#[cfg(feature = \"simd\")]
fn maybe(n: u32) -> u32 {
    n + 1
}
pub fn three() -> u32 {
    const { 3 }
}
";

    // spec: none - phase plan E0, 6.10, "Where nothing is mutated":
    // "`unsafe` blocks and the bodies of `unsafe fn`", "items whose `cfg`
    // is false on H (`not(unix)`, `windows`, a `target_os` other than
    // `macos`, a `target_arch` other than `aarch64`; other `cfg`
    // predicates are mutated", "`const fn` bodies"; "No silent pass":
    // "zero mutants on a changed logic file is `MU002`". A change there is
    // no change of logic, so it cannot raise `MU002`.
    #[test]
    fn unsafe_const_and_foreign_code_has_no_logic_lines() {
        let source = Source::parse(SILENT).unwrap();
        let exclusions = Exclusions::default();
        // Line 15 holds `let k =`, line 16 `+ k`, outside the blocks; line
        // 20 is compiled on H, line 30 under a `cfg` not known here; line
        // 33 is a `const` block alone.
        assert_eq!(
            logic_lines("a/src/lib.rs", &source, &exclusions),
            BTreeSet::from([15, 16, 20, 30])
        );
        let facts = |lines: &[usize]| {
            let changed: BTreeSet<usize> = lines.iter().copied().collect();
            scoped("a/src/lib.rs", SILENT, Some(&changed), &exclusions)
                .unwrap()
                .logic_changed
        };
        assert_eq!(facts(&[2, 5, 8, 12, 25, 33]), None);
        assert_eq!(facts(&[2, 16]), Some(16));
        assert_eq!(facts(&[30]), Some(30));
    }

    // spec: none - phase plan E0, 6.10, "Where nothing is mutated": "test
    // code", "items whose `cfg` is false on H"; "The switch": "Files are
    // found from the roots by module resolution, `#[path]` included". A
    // file that only test code reaches, or that only a `cfg` false on H
    // declares, holds no logic of a run; one under a `cfg` whose value is
    // not known here does (its mutants are counted under `cfg`).
    #[test]
    fn the_compiled_files_are_those_reached_outside_test_code() {
        let texts = BTreeMap::from([
            (
                "a/src/lib.rs",
                "mod scalar;\n#[cfg(target_arch = \"x86_64\")]\nmod sse2;\n\
                 #[cfg(all(target_arch = \"x86_64\", feature = \"cov\"))]\nmod x86cov;\n\
                 #[cfg(feature = \"simd\")]\nmod wide;\n",
            ),
            (
                "a/src/scalar.rs",
                "#[cfg(test)]\nmod raster_tests;\npub fn f() -> u8 {\n    1\n}\n",
            ),
            ("a/src/scalar/raster_tests.rs", "fn g() -> u8 {\n    2\n}\n"),
            ("a/src/sse2.rs", "pub fn f() -> u8 {\n    3\n}\n"),
            ("a/src/x86cov.rs", "pub fn f() -> u8 {\n    4\n}\n"),
            ("a/src/wide.rs", "pub fn f() -> u8 {\n    5\n}\n"),
            ("a/tests/t.rs", "mod common;\n"),
            ("a/tests/common/mod.rs", "pub fn h() -> u8 {\n    6\n}\n"),
        ]);
        let read = |path: &str| texts.get(path).map(|text| text.to_string());
        let roots = [
            Root {
                path: "a/src/lib.rs".to_string(),
                test: false,
            },
            Root {
                path: "a/tests/t.rs".to_string(),
                test: true,
            },
        ];
        let reached = files::reach(&roots, &read).unwrap();
        let expected: BTreeSet<String> = ["a/src/lib.rs", "a/src/scalar.rs", "a/src/wide.rs"]
            .iter()
            .map(|path| path.to_string())
            .collect();
        assert_eq!(compiled(&reached), expected);
    }

    // spec: none - phase plan E0, 6.10, "Which tests": a mutant in a crate
    // is asked of the tests of that crate and of every crate that depends
    // on it, directly or through others; no other tests run on it.
    #[test]
    fn the_askers_are_the_crates_in_scope_and_their_dependents() {
        let package = |dir: &str, depends: &[&str]| Package {
            name: dir.to_string(),
            dir: dir.to_string(),
            targets: Vec::new(),
            depends: depends.iter().map(|dir| dir.to_string()).collect(),
            variables: Vec::new(),
        };
        let packages = [
            package("c", &["b"]),
            package("b", &["a"]),
            package("a", &[]),
            package("d", &["a"]),
            package("e", &[]),
            package("f", &["e"]),
        ];
        let set = |dirs: &[&str]| -> BTreeSet<String> {
            dirs.iter().map(|dir| dir.to_string()).collect()
        };
        assert_eq!(askers(&packages, &set(&["a"])), set(&["a", "b", "c", "d"]));
        assert_eq!(askers(&packages, &set(&["b"])), set(&["b", "c"]));
        assert_eq!(askers(&packages, &set(&["c", "e"])), set(&["c", "e", "f"]));
        assert_eq!(askers(&packages, &set(&[])), set(&[]));
    }

    // spec: none - a file that cannot be read as Rust is an error of the
    // run, and a comment without a reason goes to the judgement (`MU006`).
    #[test]
    fn a_file_that_is_not_rust_is_an_error_and_a_bad_comment_is_kept() {
        let exclusions = Exclusions::parse("").unwrap();
        assert_eq!(
            scoped("a/src/lib.rs", "fn f() {", None, &exclusions),
            Err("a/src/lib.rs: the delimiter opened at byte 7 is never closed".to_string())
        );
        let text = "fn f() {\n    // mutant-equivalent: no\n    g(2);\n}\n";
        let changed = BTreeSet::from([2]);
        let facts = scoped("a/src/lib.rs", text, Some(&changed), &exclusions).unwrap();
        assert_eq!(
            facts.excuses,
            Err((
                2,
                "the equivalence comment gives no reason of at least 20 characters".to_string()
            ))
        );
        assert_eq!(facts.changed, Some(changed));
    }
}
