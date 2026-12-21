//! The files the compiler reads for the roots of the workspace's targets,
//! found by module resolution as the Rust Reference describes it
//! (`[items.mod.outlined.search]`, `[attributes.path]`): `mod name;`,
//! `#[path]`, modules inside inline modules, and `cfg` on the way. Phase
//! plan E0, 6.10, "The switch": "Files are found from the roots by module
//! resolution, `#[path]` included".

use super::schema;
use std::collections::BTreeMap;
use testkit::rustlex;

/// The root of one target, from cargo metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    /// Its path in the workspace.
    pub path: String,
    /// The target is a test or a bench: everything it reads is test code.
    pub test: bool,
}

/// One file that some root reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reached {
    /// Its path in the workspace, without `.` or `..`.
    pub path: String,
    /// Every way to it is test code.
    pub test: bool,
    /// Every way to it passes a `cfg` whose value on H is not known here.
    pub cfg: bool,
    /// Its module paths below the crate root, sorted: one, or two when
    /// it is reached at two (plan 6.10, as built in A19a sub-step 3c,
    /// (1)). Meaningful for the files of one root.
    pub modules: Vec<Vec<String>>,
}

/// The most module paths recorded for one file: two tell that it is
/// ambiguous, and more would only let a `#[path]` cycle run on.
const PATHS: usize = 2;

/// The files that `roots` reach, by path; `read` gives the text of a
/// path, or `None` when there is no such file. A file inside an
/// `include!` is not found.
///
/// # Errors
///
/// A root or a module file that is not there although nothing on the way
/// to it may be false, and a file whose delimiters do not match.
pub fn reach(
    roots: &[Root],
    read: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<Reached>, String> {
    let mut found: BTreeMap<String, (bool, bool, Vec<Vec<String>>)> = BTreeMap::new();
    let mut queue = Vec::new();
    for root in roots {
        let path = normal(&root.path);
        if read(&path).is_none() {
            return Err(format!("the root {path} is not there"));
        }
        queue.push(Way {
            modules: folder(&path).to_string(),
            path,
            module: Vec::new(),
            test: root.test,
            cfg: false,
        });
    }
    while let Some(mut way) = queue.pop() {
        // A file is reached again only on a way that is less test code or
        // less unknown, or at a new module path while it has fewer than
        // `PATHS`; what it declares is then reached so as well.
        let entry = found
            .entry(way.path.clone())
            .or_insert_with(|| (way.test, way.cfg, Vec::new()));
        if !entry.2.contains(&way.module) && entry.2.len() < PATHS {
            entry.2.push(way.module.clone());
        } else if (!entry.0 || way.test) && (!entry.1 || way.cfg) {
            continue;
        }
        way.test &= entry.0;
        way.cfg &= entry.1;
        entry.0 = way.test;
        entry.1 = way.cfg;
        if let Some(text) = read(&way.path) {
            queue.extend(declared(&way, &text, read)?);
        }
    }
    Ok(found
        .into_iter()
        .map(|(path, (test, cfg, mut modules))| {
            modules.sort();
            Reached {
                path,
                test,
                cfg,
                modules,
            }
        })
        .collect())
}

/// A way to a file.
struct Way {
    path: String,
    /// The directory of the files of the modules it declares.
    modules: String,
    /// Its module path below the crate root.
    module: Vec<String>,
    test: bool,
    cfg: bool,
}

/// What holds at a place of a file where modules may be declared.
#[derive(Clone)]
struct Scope {
    /// The directory of the files of `mod name;`.
    modules: String,
    /// The directory against which `#[path]` is read.
    paths: String,
    /// The module path of the place.
    module: Vec<String>,
    test: bool,
    cfg: bool,
}

/// The ways to the files that the file of `way`, with the text `text`,
/// declares.
fn declared(
    way: &Way,
    text: &str,
    read: &dyn Fn(&str) -> Option<String>,
) -> Result<Vec<Way>, String> {
    rustlex::items(text).map_err(|error| format!("{}: {error}", way.path))?;
    let tokens = schema::code(text);
    let word = |at: usize| schema::word(text, &tokens, at);
    let mut top = Scope {
        modules: way.modules.clone(),
        paths: folder(&way.path).to_string(),
        module: way.module.clone(),
        test: way.test,
        cfg: way.cfg,
    };
    // One entry per open delimiter: the scope of an inline module, or
    // `None` for anything else, inside which nothing is declared.
    let mut open: Vec<Option<Scope>> = Vec::new();
    let mut attributes: Vec<Vec<&str>> = Vec::new();
    let mut out = Vec::new();
    let mut at = 0;
    // mutant-equivalent: (< -> <=) the word past the last token is empty,
    // which the loop passes over.
    while at < tokens.len() {
        let scope = if open.iter().all(Option::is_some) {
            match open.last_mut() {
                Some(last) => last.as_mut(),
                None => Some(&mut top),
            }
        } else {
            None
        };
        match word(at) {
            "#" => {
                let inner = word(at + 1) == "!";
                let first = at + 1 + usize::from(inner);
                if let Some(end) = (word(first) == "[")
                    .then(|| schema::close(text, &tokens, first))
                    .flatten()
                {
                    let body: Vec<&str> = (first + 1..end).map(word).collect();
                    if !inner {
                        attributes.push(body);
                    } else if let Some(scope) = scope {
                        let (test, cfg, off) = cfgs(&[body]);
                        scope.test |= test;
                        scope.cfg |= cfg || off;
                    }
                    at = end + 1;
                    continue;
                }
            }
            "mod" => {
                let Some(scope) = scope else {
                    // mutant-equivalent: (1 -> 2) the word skipped is the
                    // module's name, which the loop would pass over.
                    at += 1;
                    continue;
                };
                let (name, next) = (word(at + 1), word(at + 2));
                let declared = std::mem::take(&mut attributes);
                let (test, cfg, off) = cfgs(&declared);
                let test = test || scope.test;
                let cfg = cfg || scope.cfg;
                if next == ";" {
                    if !off {
                        let path = declared.iter().find_map(|body| match body.as_slice() {
                            ["path", "=", file] => Some(unquoted(file)),
                            _ => None,
                        });
                        let file = module(&way.path, scope, name, path, cfg, read)?;
                        let mut module = scope.module.clone();
                        module.push(name.to_string());
                        out.extend(file.map(|(path, modules)| Way {
                            path,
                            modules,
                            module,
                            test,
                            cfg,
                        }));
                    }
                    // mutant-equivalent: (3 -> 2) the word not skipped is the
                    // `;`, which clears attributes already taken.
                    at += 3;
                    continue;
                }
                if next == "{" {
                    let modules = format!("{}/{name}", scope.modules);
                    let mut module = scope.module.clone();
                    module.push(name.to_string());
                    open.push((!off).then(|| Scope {
                        paths: modules.clone(),
                        modules,
                        module,
                        test,
                        cfg,
                    }));
                    at += 3;
                    continue;
                }
            }
            "{" => {
                // mutant-equivalent: (delete) a `{` that opens no inline module
                // opens a place where no module is declared, and its `}`
                // clears the attributes before a `mod` could take them.
                attributes.clear();
                open.push(None);
            }
            "}" => {
                attributes.clear();
                open.pop();
            }
            "(" | "[" => open.push(None),
            ")" | "]" => {
                open.pop();
            }
            ";" => attributes.clear(),
            _ => {}
        }
        at += 1;
    }
    Ok(out)
}

/// The file of `mod name;` declared in `path` at `scope`, with the
/// directory of its own modules; `None` when it is not there and `cfg`
/// may leave it out.
fn module(
    path: &str,
    scope: &Scope,
    name: &str,
    named: Option<&str>,
    cfg: bool,
    read: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<(String, String)>, String> {
    let there = |file: &str| read(file).is_some();
    if let Some(named) = named {
        let file = normal(&format!("{}/{named}", scope.paths));
        if there(&file) {
            let modules = folder(&file).to_string();
            return Ok(Some((file, modules)));
        }
        if cfg {
            return Ok(None);
        }
        return Err(format!(
            "{path} declares `mod {name};` at {file}, which is not there"
        ));
    }
    let beside = normal(&format!("{}/{name}.rs", scope.modules));
    if there(&beside) {
        return Ok(Some((beside, normal(&format!("{}/{name}", scope.modules)))));
    }
    let below = normal(&format!("{}/{name}/mod.rs", scope.modules));
    if there(&below) {
        let modules = folder(&below).to_string();
        return Ok(Some((below, modules)));
    }
    if cfg {
        return Ok(None);
    }
    Err(format!(
        "{path} declares `mod {name};`, but neither {beside} nor {below} is there"
    ))
}

/// What the `cfg` attributes among `attributes` say: test code only,
/// not known on H, false on H.
fn cfgs(attributes: &[Vec<&str>]) -> (bool, bool, bool) {
    let (mut test, mut cfg, mut off) = (false, false, false);
    for body in attributes {
        if body.get(..2) != Some(&["cfg", "("][..]) {
            continue;
        }
        match schema::predicate(body, &mut 2, false) {
            Some(true) => {}
            Some(false) => {
                if schema::predicate(body, &mut 2, true) == Some(false) {
                    off = true;
                } else {
                    test = true;
                }
            }
            None => cfg = true,
        }
    }
    (test, cfg, off)
}

/// The value of a string literal as written in `#[path]`: plain or raw.
pub(super) fn unquoted(literal: &str) -> &str {
    literal
        .trim_start_matches('r')
        .trim_matches('#')
        .trim_matches('"')
}

/// The directory of `path`.
pub(super) fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// `path` without empty parts, `.` and resolvable `..`.
pub(super) fn normal(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(roots: &[(&str, bool)], files: &[(&str, &str)]) -> Result<Vec<String>, String> {
        let files: BTreeMap<String, String> = files
            .iter()
            .map(|(path, text)| (path.to_string(), text.to_string()))
            .collect();
        let roots: Vec<Root> = roots
            .iter()
            .map(|(path, test)| Root {
                path: path.to_string(),
                test: *test,
            })
            .collect();
        let read = |path: &str| files.get(path).cloned();
        Ok(reach(&roots, &read)?
            .into_iter()
            .map(|file| {
                let marks = match (file.test, file.cfg) {
                    (false, false) => "",
                    (true, false) => " test",
                    (false, true) => " cfg",
                    (true, true) => " test cfg",
                };
                format!("{}{marks}", file.path)
            })
            .collect())
    }

    // spec: none - Rust Reference, `[items.mod.outlined.search]`: `mod x;` in a root or
    // a `mod.rs` is `x.rs` or `x/mod.rs` beside it; in another file `a.rs`
    // it is `a/x.rs` or `a/x/mod.rs`.
    #[test]
    fn modules_are_found_beside_roots_and_below_other_files() {
        let found = run(
            &[("c/src/lib.rs", false)],
            &[
                ("c/src/lib.rs", "mod a;\npub mod b;\npub(crate) mod d;"),
                ("c/src/a.rs", "mod x;"),
                ("c/src/a/x.rs", ""),
                ("c/src/b/mod.rs", "mod y;"),
                ("c/src/b/y.rs", ""),
                ("c/src/d.rs", ""),
                ("c/src/unused.rs", ""),
            ],
        );
        assert_eq!(
            found,
            Ok(vec![
                "c/src/a.rs".to_string(),
                "c/src/a/x.rs".to_string(),
                "c/src/b/mod.rs".to_string(),
                "c/src/b/y.rs".to_string(),
                "c/src/d.rs".to_string(),
                "c/src/lib.rs".to_string(),
            ])
        );
    }

    // spec: none - Rust Reference, `[items.mod.outlined.search]`: inside `mod a { }`
    // the files lie one directory further down, `a/`.
    #[test]
    fn inline_modules_add_a_directory() {
        let found = run(
            &[("s/main.rs", false)],
            &[
                ("s/main.rs", "mod a { mod b { mod x; } fn f() {} }\nmod y;"),
                ("s/a/b/x.rs", ""),
                ("s/y.rs", "mod i { mod z; }"),
                ("s/y/i/z.rs", ""),
            ],
        );
        assert_eq!(
            found,
            Ok(vec![
                "s/a/b/x.rs".to_string(),
                "s/main.rs".to_string(),
                "s/y.rs".to_string(),
                "s/y/i/z.rs".to_string(),
            ])
        );
    }

    // spec: none - Rust Reference, `[attributes.path]`: outside inline modules the
    // path is relative to the directory of the file; inside them,
    // relative to the module's directory; the modules of a file named by
    // `#[path]` lie beside it (as `tools/sim/src/lib.rs` includes
    // `../sim/store.rs`).
    #[test]
    fn path_attributes_name_files() {
        let found = run(
            &[("t/src/lib.rs", false)],
            &[
                (
                    "t/src/lib.rs",
                    "#[path = \"../sim/store.rs\"]\npub mod store;\nmod n { #[path = \"q.rs\"] mod r; }",
                ),
                ("t/sim/store.rs", "mod w;"),
                ("t/sim/w.rs", ""),
                ("t/src/n/q.rs", ""),
                ("t/src/a.rs", "#[path = \"x.rs\"] mod k;"),
            ],
        );
        assert_eq!(
            found,
            Ok(vec![
                "t/sim/store.rs".to_string(),
                "t/sim/w.rs".to_string(),
                "t/src/lib.rs".to_string(),
                "t/src/n/q.rs".to_string(),
            ])
        );
        // A non-root file: the path is still relative to its directory.
        let found = run(
            &[("t/src/lib.rs", false)],
            &[
                ("t/src/lib.rs", "mod a;"),
                ("t/src/a.rs", "#[path = \"x.rs\"] mod k;"),
                ("t/src/x.rs", ""),
            ],
        );
        assert_eq!(
            found,
            Ok(vec![
                "t/src/a.rs".to_string(),
                "t/src/lib.rs".to_string(),
                "t/src/x.rs".to_string(),
            ])
        );
    }

    // spec: none - Plan 6.10, "Where nothing is mutated": test code is not mutated;
    // a module under `#[cfg(test)]` (also inside an inline module so
    // marked, or by `#![cfg(test)]`) and every file of a test or bench
    // target are test code; a file is test code only if every way to it
    // is.
    #[test]
    fn test_modules_and_test_targets_are_test_code() {
        let found = run(
            &[
                ("p/src/lib.rs", false),
                ("p/tests/it.rs", true),
                ("p/src/bin/b.rs", false),
            ],
            &[
                (
                    "p/src/lib.rs",
                    "#[cfg(test)]\nmod tests;\n#[cfg(all(test, unix))] mod t2;\n\
                     #[cfg(test)] mod inner { mod t3; }\nmod both;\nmod head;",
                ),
                ("p/src/tests.rs", ""),
                ("p/src/t2.rs", ""),
                ("p/src/inner/t3.rs", ""),
                ("p/src/both.rs", ""),
                ("p/src/head.rs", "#![cfg(test)]\nmod deep;"),
                ("p/src/head/deep.rs", ""),
                (
                    "p/tests/it.rs",
                    "#[path = \"../src/both.rs\"] mod both;\nmod common;",
                ),
                ("p/tests/common/mod.rs", ""),
                ("p/src/bin/b.rs", "#[path = \"../tests.rs\"] mod t;"),
            ],
        );
        assert_eq!(
            found,
            Ok(vec![
                "p/src/bin/b.rs".to_string(),
                "p/src/both.rs".to_string(),
                "p/src/head.rs".to_string(),
                "p/src/head/deep.rs test".to_string(),
                "p/src/inner/t3.rs test".to_string(),
                "p/src/lib.rs".to_string(),
                "p/src/t2.rs test".to_string(),
                "p/src/tests.rs".to_string(),
                "p/tests/common/mod.rs test".to_string(),
                "p/tests/it.rs test".to_string(),
            ])
        );
    }

    // spec: none - Plan 6.10 ("unreached mutants are counted under `cfg`"): a module
    // under a `cfg` false on H (macOS on aarch64) is not read; one under a
    // `cfg` not known here is read when it is there and marked; a missing
    // file is an error only when nothing on the way may be false.
    #[test]
    fn cfg_decides_what_is_read() {
        let found = run(
            &[("q/lib.rs", false)],
            &[
                (
                    "q/lib.rs",
                    "#[cfg(windows)] mod win;\n#[cfg(target_os = \"linux\")] mod linux;\n\
                     #[cfg(feature = \"x\")] mod feat;\n#[cfg(feature = \"y\")] mod gone;\n\
                     #[cfg(unix)] mod nix;\n#[cfg(not(test))] mod real;\n\
                     #[cfg(feature = \"x\")] mod f { mod g; }",
                ),
                ("q/win.rs", ""),
                ("q/linux.rs", ""),
                ("q/feat.rs", "mod h;"),
                ("q/feat/h.rs", ""),
                ("q/nix.rs", ""),
                ("q/real.rs", ""),
                ("q/f/g.rs", ""),
            ],
        );
        assert_eq!(
            found,
            Ok(vec![
                "q/f/g.rs cfg".to_string(),
                "q/feat.rs cfg".to_string(),
                "q/feat/h.rs cfg".to_string(),
                "q/lib.rs".to_string(),
                "q/nix.rs".to_string(),
                "q/real.rs".to_string(),
            ])
        );
        assert_eq!(
            run(
                &[("q/lib.rs", false)],
                &[("q/lib.rs", "mod a;\nmod b { mod c; }")]
            ),
            Err(
                "q/lib.rs declares `mod a;`, but neither q/a.rs nor q/a/mod.rs is there"
                    .to_string()
            )
        );
        assert_eq!(
            run(
                &[("q/lib.rs", false)],
                &[("q/lib.rs", "#[path = \"z.rs\"] mod a;")]
            ),
            Err("q/lib.rs declares `mod a;` at q/z.rs, which is not there".to_string())
        );
        assert_eq!(
            run(&[("q/lib.rs", false)], &[]),
            Err("the root q/lib.rs is not there".to_string())
        );
        assert_eq!(
            run(&[("q/lib.rs", false)], &[("q/lib.rs", "fn f() {")]),
            Err("q/lib.rs: delimiter opened at byte 7 is never closed".to_string())
        );
    }

    // spec: none - What is not a module declaration: words in strings, comments and
    // attributes, a `mod` in a function body or a macro, and an attribute
    // that belongs to an earlier item.
    #[test]
    fn only_module_items_declare_files() {
        let found = run(
            &[("r/lib.rs", false)],
            &[
                (
                    "r/lib.rs",
                    "// mod c1;\nconst S: &str = \"mod s1;\";\nmacro_rules! m { () => { mod m1; } }\n\
                     fn f() { mod inner { } }\n#[cfg(test)] fn t() {}\nmod after;\n\
                     #[path = \"elsewhere.rs\"] fn g() {}\nmod plain;",
                ),
                ("r/after.rs", ""),
                ("r/plain.rs", ""),
            ],
        );
        assert_eq!(
            found,
            Ok(vec![
                "r/after.rs".to_string(),
                "r/lib.rs".to_string(),
                "r/plain.rs".to_string(),
            ])
        );
    }

    /// The module paths of the files `roots` reach in `files`, as
    /// `path: a::b | c` (the crate root is the empty path).
    fn modules(roots: &[&str], files: &[(&str, &str)]) -> Vec<String> {
        let files: BTreeMap<String, String> = files
            .iter()
            .map(|(path, text)| (path.to_string(), text.to_string()))
            .collect();
        let roots: Vec<Root> = roots
            .iter()
            .map(|path| Root {
                path: path.to_string(),
                test: false,
            })
            .collect();
        let read = |path: &str| files.get(path).cloned();
        reach(&roots, &read)
            .unwrap()
            .into_iter()
            .map(|file| {
                let paths: Vec<String> = file.modules.iter().map(|path| path.join("::")).collect();
                format!("{}: {}", file.path, paths.join(" | "))
            })
            .collect()
    }

    // spec: none - Rust Reference, `[items.mod]` and `[paths.qualifiers.crate]`:
    // a file's module path is the names of the `mod` declarations on the way
    // from the crate root, inline modules and `#[path]` included; plan 6.10,
    // as built in A19a sub-step 3c, (1): a file reached at two paths has
    // both, and the search stops at two, so a `#[path]` cycle ends.
    #[test]
    fn a_file_knows_its_module_path() {
        assert_eq!(
            modules(
                &["c/lib.rs"],
                &[
                    (
                        "c/lib.rs",
                        "mod a;\nmod i { mod b; }\n#[path = \"z.rs\"] mod p;"
                    ),
                    ("c/a.rs", "mod x;"),
                    ("c/a/x.rs", ""),
                    ("c/i/b.rs", ""),
                    ("c/z.rs", ""),
                ],
            ),
            [
                "c/a.rs: a",
                "c/a/x.rs: a::x",
                "c/i/b.rs: i::b",
                "c/lib.rs: ",
                "c/z.rs: p",
            ]
        );
        // Twice in one crate; a cycle stops at two paths.
        assert_eq!(
            modules(
                &["d/lib.rs"],
                &[
                    ("d/lib.rs", "mod s;\n#[path = \"s.rs\"] mod t;"),
                    ("d/s.rs", ""),
                ],
            ),
            ["d/lib.rs: ", "d/s.rs: s | t"]
        );
        assert_eq!(
            modules(
                &["e/lib.rs"],
                &[
                    ("e/lib.rs", "mod k;"),
                    ("e/k.rs", "#[path = \"k.rs\"] mod k;"),
                ],
            ),
            ["e/k.rs: k | k::k", "e/lib.rs: "]
        );
    }

    // spec: none - Plan 6.10: "a file reached from two roots is rewritten once": each
    // file is listed once, and `..` is resolved.
    #[test]
    fn a_file_reached_twice_is_listed_once() {
        let found = run(
            &[("u/src/lib.rs", false), ("u/src/main.rs", false)],
            &[
                ("u/src/lib.rs", "mod shared;"),
                ("u/src/main.rs", "#[path = \"../src/./shared.rs\"] mod s;"),
                ("u/src/shared.rs", ""),
            ],
        );
        assert_eq!(
            found,
            Ok(vec![
                "u/src/lib.rs".to_string(),
                "u/src/main.rs".to_string(),
                "u/src/shared.rs".to_string(),
            ])
        );
    }

    // spec: none - Plan 6.10, "Where nothing is mutated": a file is test code, or
    // under a `cfg` not known here, only if every way to it is; a way
    // found later that is less so clears the mark, also at the same
    // module path.
    #[test]
    fn a_later_plain_way_clears_the_cfg_mark() {
        let found = run(
            &[("a/plain.rs", false), ("a/cfg.rs", false)],
            &[
                ("a/plain.rs", "mod s;"),
                ("a/cfg.rs", "#[cfg(feature = \"x\")] mod s;"),
                ("a/s.rs", ""),
            ],
        );
        assert_eq!(
            found,
            Ok(vec![
                "a/cfg.rs".to_string(),
                "a/plain.rs".to_string(),
                "a/s.rs".to_string(),
            ])
        );
        let found = run(
            &[("d/lib.rs", false)],
            &[
                (
                    "d/lib.rs",
                    "#[cfg(feature = \"x\")]\n#[path = \"s.rs\"]\nmod t;\nmod s;",
                ),
                ("d/s.rs", ""),
            ],
        );
        assert_eq!(
            found,
            Ok(vec!["d/lib.rs".to_string(), "d/s.rs".to_string()])
        );
    }

    // spec: none - Rust Reference, `[attributes]`: an inner attribute applies to
    // the module it stands in; plan 6.10: so its `cfg` marks what the
    // module declares, in addition to what marks the module itself.
    #[test]
    fn inner_cfg_attributes_add_to_the_marks() {
        let found = run(
            &[("p/tests/it.rs", true), ("q/lib.rs", false)],
            &[
                ("p/tests/it.rs", "mod common;"),
                ("p/tests/common.rs", "#![cfg(test)]\nmod deep;"),
                ("p/tests/common/deep.rs", ""),
                ("q/lib.rs", "mod a;\n#[cfg(feature = \"x\")] mod b;"),
                ("q/a.rs", "#![cfg(feature = \"y\")]\nmod c;"),
                ("q/a/c.rs", ""),
                ("q/b.rs", "#![cfg(feature = \"y\")]\nmod d;"),
                ("q/b/d.rs", ""),
            ],
        );
        assert_eq!(
            found,
            Ok(vec![
                "p/tests/common.rs test".to_string(),
                "p/tests/common/deep.rs test".to_string(),
                "p/tests/it.rs test".to_string(),
                "q/a.rs".to_string(),
                "q/a/c.rs cfg".to_string(),
                "q/b.rs cfg".to_string(),
                "q/b/d.rs cfg".to_string(),
                "q/lib.rs".to_string(),
            ])
        );
    }

    // spec: none - Rust Reference, `[attributes.outer]` and `[items.mod]`: an outer
    // attribute belongs to the item that follows it, so one that ends a
    // field list or a `use` does not reach a later `mod`; parentheses
    // inside an inline module do not end it; a module's name may begin
    // with `_`.
    #[test]
    fn attributes_end_with_their_item() {
        let found = run(
            &[("r/lib.rs", false)],
            &[
                (
                    "r/lib.rs",
                    "struct S {\n    #[cfg(test)]\n    a: u8\n}\nmod brace;\n\
                     #[cfg(test)]\nuse std::fmt;\nmod semi;\n\
                     mod a { fn f() {} mod x; }\nmod _u;",
                ),
                ("r/brace.rs", ""),
                ("r/semi.rs", ""),
                ("r/a/x.rs", ""),
                ("r/_u.rs", ""),
            ],
        );
        assert_eq!(
            found,
            Ok(vec![
                "r/_u.rs".to_string(),
                "r/a/x.rs".to_string(),
                "r/brace.rs".to_string(),
                "r/lib.rs".to_string(),
                "r/semi.rs".to_string(),
            ])
        );
    }
}
