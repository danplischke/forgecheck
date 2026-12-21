//! `cargo xtask lint-os`: nondeterminism stays in `pdf-env` (CLAUDE.md,
//! rule 8; phase plan E0, 2.1, 4.9 and 6.7, decision U15).
//!
//! Engine crates are `no_std` + `alloc`, so the compiler itself rejects
//! every `std` path, however it is spelled: imported under another name,
//! through a glob, fully qualified, or produced by a macro (`println!`,
//! `dbg!`, `thread_local!`). What the compiler cannot reject is checked
//! here.
//!
//! A crate is confined unless its directory is `tools` or lies below it
//! (tools are ordinary programs) or is one of [`EXEMPT`]. What a crate is,
//! and which files are its own, is what `lint-unsafe` says
//! ([`crate::lint_unsafe`]): the package of the workspace's own manifest
//! and a member outside `crates/` are confined too, and a package inside
//! `pdf-env` is not `pdf-env`.
//!
//! - `OS002`, in a confined crate: the root of a library, a program or an
//!   example without `#![no_std]` written out at the top of the file (a
//!   `cfg_attr` does not count); a `path` of `[lib]`, `[[bin]]` or
//!   `[[example]]` that names no Rust file of the crate, or one below
//!   `tests/` or `benches/`; `extern crate` followed by anything but
//!   `alloc` or `core` written out (`std` under any name, a name that a
//!   macro supplies), outside an item with exactly `#[cfg(test)]`; a build
//!   script, which is an ordinary program that runs with the clock and the
//!   file system in reach; a dependency or build dependency by path, its
//!   own or inherited from the workspace, on anything but a confined crate
//!   or one of [`EXEMPT`] (a `no_std` crate would otherwise be built with a
//!   tool that has `std`), and a dev-dependency likewise when the crate has
//!   an example, which links them; a manifest that cannot be read. In the
//!   manifest of the workspace: a `[patch]` or `[replace]` table, which
//!   puts another crate in the place of one that was read here.
//! - `OS001`, in every Rust file of a confined crate, tests included: the
//!   sources of nondeterminism that exist without `std`. The plan's list:
//!   a `{:p}` placeholder, `core::arch`, an `extern` block, `#[link]`, an
//!   `include!`, `include_str!` or `include_bytes!` (and a `#[path]`) that
//!   names anything but one plain string inside the crate; `include!` and
//!   `#[path]` bring in code and must name a `.rs` file, since no other
//!   file is read here. Added by the strict reading (phase plan E0, 6.7,
//!   "As built in step A13"): addresses by other means; `core::sync::atomic`
//!   (the name `atomic` as a segment of a path or in a `use`) and
//!   `spin_loop`, which are shared state and waiting that the simulator
//!   does not see; `env!` and `option_env!`, which read the environment of
//!   the build; a macro named by a metavariable (`$name!`), which could be
//!   any of these; a `use` that would give one of these macros another
//!   name; a `use` that cannot be read; a file that is not UTF-8.
//! - `OS003`, in the test code of every crate, tools and `pdf-env`
//!   included (CLAUDE.md, "Test-driven development": "No test sleeps,
//!   reads the real clock"). See "The real clock" below.
//!
//! # Addresses
//!
//! `{:?}` of a raw pointer prints an address just as `{:p}` does, and no
//! reading of tokens can tell it from `{:?}` of a number. What is banned
//! instead is every name that produces a pointer in safe code: the types
//! `*const` and `*mut`, `&raw`, `ptr` as a segment of a path and any `use`
//! of or below it, and wherever they stand `NonNull`, `UnsafeCell`,
//! `as_ptr`, `as_mut_ptr`, `as_ptr_range`, `as_mut_ptr_range`, `addr_of`,
//! `addr_of_mut` and `raw_get`. Names that our own code may well use for
//! something else are banned in the form that means the pointer:
//! `addr`, `with_addr` and `expose_provenance` as a method call or after
//! `::`; `Pointer` after `fmt::` (or a name a `use` gives to `fmt`), in a
//! `use` of `fmt::Pointer`, and bare where the file imports `fmt::*`;
//! `into_raw` unless the crate itself defines `fn into_raw` (gap: such a
//! crate could also call `Box::into_raw` unseen; it would still need one
//! of the names above to do anything with the pointer but compare it).
//! `pdf-simd`, which is exempt, therefore offers slices and never
//! pointers in its public API.
//!
//! # Test code
//!
//! Test code is every file below a crate's `tests/`; every item under
//! `#[test]` (or an attribute path that ends in `test`) or under a `cfg`
//! in which `test` stands under no `not` (or an even number of them); a
//! file or block with `#![cfg(test)]`; and a file declared under such an
//! attribute as `mod name;` (with everything below it), by `#[path]` or by
//! `include!`. The item of an outer attribute ends at the first `;` or
//! closing brace on its level, and at the first `,` when it begins with no
//! item keyword (a field, a variant, a match arm, a parameter).
//! Benchmarks measure time and are not tests.
//!
//! `extern crate std` asks for more: exactly `#[cfg(test)]`, or a file
//! below `tests/` or `benches/`, and no way to the file from shipping
//! code. A file that a root of the crate reaches through a declaration
//! that is not under exactly `#[cfg(test)]` (a `mod`, a `#[path]`, an
//! `include!`, a second `mod` under `#[cfg(not(test))]`), or that is a
//! root itself, is shipping code for `OS002`. So `cfg(any(test, feature =
//! "x"))` is test code for `OS003` and shipping code for `OS002`: each
//! rule takes the reading that finds more.
//!
//! # The real clock
//!
//! `OS003` reports, in test code: `sleep`, `sleep_ms`, `sleep_until`,
//! `park_timeout` and `park_timeout_ms` after `thread::`, `Instant` and
//! `SystemTime` after `time::` (or after a name that a `use` of the file
//! gives to `std::thread` or `std::time`); the same names bare where the
//! file imports them from `std`, by name, under another name or by
//! `std::time::*` and `std::thread::*`, unless a `.`, a `::` or `fn`
//! stands before; such an import itself; a `use` of `UNIX_EPOCH` (the
//! epoch is a fixed value, but under another name its reading is not
//! seen) and `elapsed` of the epoch under any name the file gives it;
//! `recv_timeout`, `wait_timeout` and `wait_timeout_while`, which wait in
//! real time, unless `fn` stands before. A `sleep` of the simulator
//! (`sim::sleep`, `clock.sleep`), a field of that name and a type of ours
//! called `Instant` pass.
//!
//! A wait with a limit (`recv_timeout`, `wait_timeout`,
//! `wait_timeout_while`, `park_timeout`, `park_timeout_ms`) is not
//! reported when its limit is a watchdog, one that only turns a hang into
//! a failure: the line directly above the statement that holds the call is
//! then a line comment of its own that begins `// os003: watchdog:` and
//! goes on with a reason. The statement begins after the last `;`, `{` or
//! `}` before the call. Nothing else is excused that way, a marker without
//! a reason is none, and a marker that excuses no wait is itself a finding
//! ("watchdog marker with nothing to mark"). Every run prints the number
//! of markers it accepted (`1 watchdog`) before its findings. This is a
//! reading of the rule made in step A13 (phase plan E0, 6.7).
//!
//! # Known limits
//!
//! The check reads tokens and does not expand macros. Not seen: a format
//! string built by a macro (`concat!("{:", "p}")`); what a macro of another
//! crate expands to; the address of a function (`f as usize`, `{:?}` of a
//! function pointer); doc tests; a `#[path]` inside a module with a body
//! (read from the directory of the file; it cannot leave the crate that
//! way, but the file it names is read as shipping code); the modules of a
//! file that only `include!` reaches; a clock reached through a method
//! call, through a `type` alias or an import of another file (`use
//! super::*`), or through `pdf-env`'s real environment; a generic argument
//! after the first on a field under `#[cfg(test)]` (`Map<K, V>` ends the
//! item at its comma); a file behind a symbolic link, which is not read;
//! what a crate from outside the tree does (`cargo xtask deps` admits
//! those one by one); `[patch]` in `.cargo/config.toml`; a clock that a
//! `use` outside test code names like a wait with a limit (`use
//! std::time::Instant as recv_timeout`), which a watchdog marker then
//! excuses. One marker excuses every such wait of the statements that
//! begin on the line below it.
//!
//! Left to other checks: a dependency by path on `pdf-env` lets engine
//! code name `RealClock`, `RealStorage` or `OsRandom`; that is caught at
//! review and by the simulator, not here. An `extern` block that a macro
//! builds needs `unsafe`, which `lint-unsafe` reports. `#[rstest]` and
//! `#[test_case]` are not known as tests; no such crate is approved.

use crate::error::{Finding, XtaskError};
use crate::lint_unsafe::{
    Crates, Lines, called, closes, code_of, crates_of, is_punct, manifest_path, normal, opens,
    prefix_of, read_tree, stays, string_of,
};
use crate::process::{Facts, finding};
use crate::toml::{self, Table, Value};
use std::collections::BTreeSet;
use std::path::Path;
use testkit::rustlex::{self, Span, Token, TokenKind, UsePath};

/// The crates under `crates/` that are not confined, by directory:
/// `pdf-env` is where nondeterminism lives, and the other two hold the
/// intrinsics and the C interface (phase plan E0, 6.7).
pub const EXEMPT: [&str; 3] = ["crates/pdf-env", "crates/pdf-simd", "crates/ffi"];

const CODE_SOURCE: &str = "OS001";
const CODE_STD: &str = "OS002";
const CODE_TEST: &str = "OS003";

/// The functions of `std::thread` that wait in real time.
const THREADS: [&str; 5] = [
    "sleep",
    "sleep_ms",
    "sleep_until",
    "park_timeout",
    "park_timeout_ms",
];

/// The types of `std::time` that read the real clock. `UNIX_EPOCH` is a
/// fixed value and is a clock only when its `elapsed` is asked for.
const CLOCKS: [&str; 2] = ["Instant", "SystemTime"];

/// The methods that wait with a limit in real time.
const WAITS: [&str; 3] = ["recv_timeout", "wait_timeout", "wait_timeout_while"];

/// The names that give an address, wherever they stand.
const ADDRESSES: [&str; 9] = [
    "as_ptr",
    "as_mut_ptr",
    "as_ptr_range",
    "as_mut_ptr_range",
    "addr_of",
    "addr_of_mut",
    "raw_get",
    "NonNull",
    "UnsafeCell",
];

/// The names that give an address when they are called as a method or
/// stand in a path.
const ADDRESS_METHODS: [&str; 3] = ["addr", "with_addr", "expose_provenance"];

/// The keywords that begin an item or a statement whose commas do not end
/// it (`fn f<A, B>()`).
const ITEMS: [&str; 10] = [
    "fn", "impl", "trait", "struct", "enum", "union", "type", "static", "const", "let",
];

/// The macros that read a file.
const INCLUDES: [&str; 3] = ["include", "include_str", "include_bytes"];

/// The macros that read the environment of the build.
const ENVIRONMENT: [&str; 2] = ["env", "option_env"];

/// The waits that a marker may excuse: their limit can be a watchdog.
const WATCHDOGS: [&str; 5] = [
    "recv_timeout",
    "wait_timeout",
    "wait_timeout_while",
    "park_timeout",
    "park_timeout_ms",
];

/// How the comment begins that marks a wait as a watchdog.
const MARKER: &str = "// os003: watchdog:";

const WHY_ADDRESS: &str = "an address differs from run to run";
const WHY_SHARED: &str =
    "shared state and waiting go through `pdf-env`, where the simulator sees them";

/// A finding before it is put in order: the file, the line and the rest.
struct Found {
    path: String,
    line: usize,
    code: &'static str,
    text: String,
}

fn found(code: &'static str, path: &str, line: usize, text: impl Into<String>) -> Found {
    Found {
        path: path.to_string(),
        line,
        code,
        text: text.into(),
    }
}

/// Whether the crate `dir` is confined: neither a tool nor one of the
/// three named crates.
pub(crate) fn confined(dir: &str) -> bool {
    dir != "tools" && !dir.starts_with("tools/") && !EXEMPT.contains(&dir)
}

/// A name without the `r#` of a raw identifier.
fn plain(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// The name a token is, when it is one; a raw identifier is the name
/// without its `r#`.
fn word<'a>(text: &'a str, token: &Token) -> Option<&'a str> {
    let written = token.span.text(text)?;
    match token.kind {
        TokenKind::Ident => Some(written),
        TokenKind::RawIdent => Some(plain(written)),
        _ => None,
    }
}

fn is_name(text: &str, token: Option<&Token>, wanted: &str) -> bool {
    token.is_some_and(|token| word(text, token) == Some(wanted))
}

fn is_mark(text: &str, token: Option<&Token>, wanted: &str) -> bool {
    token.is_some_and(|token| is_punct(text, token, wanted))
}

/// What the attributes of a file say about each of its code tokens.
pub(crate) struct Marks {
    /// How many brackets are open around the token. A closing bracket has
    /// the depth of the one it closes.
    depth: Vec<usize>,
    /// Whether the token stands inside the brackets of an attribute.
    attribute: Vec<bool>,
    /// Whether the token stands in an item with exactly `#[cfg(test)]`.
    exact: Vec<bool>,
    /// Whether the token stands in test code.
    pub(crate) test: Vec<bool>,
}

/// Whether the attribute with the tokens `body` marks test code: `test`,
/// a path that ends in `test`, or a `cfg` in which `test` stands under no
/// `not(..)` or under an even number of them.
fn marks_test(body: &[&str]) -> bool {
    if body.first() != Some(&"cfg") {
        return body.last() == Some(&"test");
    }
    // One entry for each open bracket: whether `not` stands before it.
    let mut negated: Vec<bool> = Vec::new();
    for (at, word) in body.iter().enumerate() {
        match *word {
            "(" => {
                let before = at.checked_sub(1).and_then(|i| body.get(i));
                negated.push(before == Some(&"not"));
            }
            ")" => {
                negated.pop();
            }
            "test" if negated.iter().filter(|negates| **negates).count() % 2 == 0 => return true,
            _ => {}
        }
    }
    false
}

pub(crate) fn marks(text: &str, code: &[&Token]) -> Marks {
    let count = code.len();
    let mut depth = Vec::with_capacity(count);
    let mut open = 0usize;
    for token in code {
        if closes(text, token) {
            open = open.saturating_sub(1);
        }
        depth.push(open);
        if opens(text, token) {
            open += 1;
        }
    }
    let mut marks = Marks {
        depth,
        attribute: vec![false; count],
        exact: vec![false; count],
        test: vec![false; count],
    };
    // mutant-equivalent: (0 with 1) every index asked for is below `count`,
    // the length of `depth`.
    let depth_at = |marks: &Marks, at: usize| marks.depth.get(at).copied().unwrap_or(0);
    for at in 0..count {
        if !is_mark(text, code.get(at).copied(), "#") {
            continue;
        }
        let inner = is_mark(text, code.get(at + 1).copied(), "!");
        let first = at + 1 + usize::from(inner);
        if !is_mark(text, code.get(first).copied(), "[") {
            continue;
        }
        let level = depth_at(&marks, first);
        // mutant-equivalent: (`first + 1` with `first + 2`) they differ only
        // for `#[]`, which no compiler accepts; (`<=` with `==`) the depth
        // changes by one at most from one token to the next and starts
        // above `level`, so the first that is at most `level` is `level`.
        let Some(last) = (first + 1..count).find(|i| depth_at(&marks, *i) <= level) else {
            continue;
        };
        let body: Vec<&str> = (first + 1..last)
            .filter_map(|i| code.get(i).and_then(|token| token.span.text(text)))
            .collect();
        // mutant-equivalent: (`first + 1` with `first * 1`, `first - 1` and
        // `first + 0`) that also marks the `[`, `!` or `#`; only a name is
        // ever asked whether it stands in an attribute.
        for i in first + 1..last {
            if let Some(inside) = marks.attribute.get_mut(i) {
                *inside = true;
            }
        }
        let exact = body == ["cfg", "(", "test", ")"];
        if !marks_test(&body) {
            continue;
        }
        // An inner attribute holds to the end of the block it stands in;
        // an outer one to the end of its item: the first `;` or the first
        // closing brace on the level of the attribute, or the first `,`
        // there when no keyword of an item came before it (a field, a
        // variant, a match arm, a parameter).
        let end = if inner {
            (last..count)
                .find(|i| depth_at(&marks, *i) < level)
                .unwrap_or(count)
        } else {
            let mut item = false;
            // mutant-equivalent: (`last + 1` with `last * 1`, `last - 1` and
            // `last + 0`) the search then starts at the closing `]`, on
            // `level`, or at the token before it, above `level`; neither is
            // a keyword or ends the item, so the end found is the same.
            let item_end = (last + 1..count).find(|i| {
                let here = depth_at(&marks, *i);
                if here != level {
                    // mutant-equivalent: (`<` with `<=`) `here` is not
                    // `level`.
                    return here < level;
                }
                let token = code.get(*i).copied();
                item = item || ITEMS.iter().any(|keyword| is_name(text, token, keyword));
                is_mark(text, token, "}")
                    || is_mark(text, token, ";")
                    || (!item && is_mark(text, token, ","))
            });
            // The closing token itself is no name; it need not be marked.
            item_end.unwrap_or(count)
        };
        for i in at..end {
            if exact && let Some(slot) = marks.exact.get_mut(i) {
                *slot = true;
            }
            if let Some(slot) = marks.test.get_mut(i) {
                *slot = true;
            }
        }
    }
    marks
}

/// The text of a string literal as the compiler reads it, as far as a
/// placeholder is concerned: `\x..` and `\u{..}` are the characters they
/// name, a line that ends in `\` goes on after the white space, and any
/// other escape is a character that is no part of a placeholder.
fn unescaped(written: &str) -> String {
    let mut out = String::with_capacity(written.len());
    let mut chars = written.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('x') => {
                let digits: String = chars.by_ref().take(2).collect();
                out.push(
                    u32::from_str_radix(&digits, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .unwrap_or(' '),
                );
            }
            Some('u') => {
                let digits: String = chars
                    .by_ref()
                    .skip_while(|c| *c == '{')
                    .take_while(|c| *c != '}')
                    .filter(|c| *c != '_')
                    .collect();
                out.push(
                    u32::from_str_radix(&digits, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .unwrap_or(' '),
                );
            }
            Some('\n') => {
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
            }
            _ => out.push(' '),
        }
    }
    out
}

/// Whether the format string `content` has a placeholder whose type is
/// `p`: the format specification, after the colon, ends in it, white space
/// aside.
fn prints_address(content: &str) -> bool {
    let mut rest = content;
    while let Some((_, after)) = rest.split_once('{') {
        if let Some(after) = after.strip_prefix('{') {
            rest = after;
            continue;
        }
        let Some((inner, after)) = after.split_once('}') else {
            return false;
        };
        if inner
            .split_once(':')
            .is_some_and(|(_, spec)| spec.trim_end().ends_with('p'))
        {
            return true;
        }
        rest = after;
    }
    false
}

/// The directory of the file `path`.
fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// The file that the name `name` is, read from the directory of the file
/// `path` as the including macros and `#[path]` read it.
fn named(path: &str, name: &str) -> Option<String> {
    normal(&format!("{}/{name}", folder_of(path))).map(|parts| parts.join("/"))
}

/// Whether the name `name`, written in the file `path` of the crate `dir`,
/// is a file of that crate.
fn inside(crates: &Crates, dir: &str, path: &str, name: &str) -> bool {
    if name.starts_with('/') || name.contains('\\') || name.contains(':') {
        return false;
    }
    named(path, name).is_some_and(|target| crates.owner(&target) == Some(dir))
}

/// One Rust file of a crate.
struct Source<'a> {
    path: &'a str,
    text: &'a str,
    tokens: Vec<Token>,
}

/// What the place of a file, and its crate, say about all of it.
#[derive(Clone, Copy)]
struct Place {
    /// `extern crate std` may stand anywhere in the file.
    exact: bool,
    /// The file is test code.
    test: bool,
    /// The crate defines a function `into_raw` of its own.
    into_raw: bool,
}

/// The directory in which the compiler looks for the files of the modules
/// that the file `path` declares: beside the file when it is a root or a
/// `mod.rs`, which `beside` and the usual places say, and otherwise in the
/// directory named after it.
fn module_dir(path: &str, beside: &BTreeSet<String>) -> String {
    let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = file.strip_suffix(".rs").unwrap_or(file);
    let is_root = ["lib", "main", "mod"].contains(&stem)
        || folder.ends_with("src/bin")
        || folder.ends_with("examples")
        || beside.contains(path);
    if is_root {
        folder.to_string()
    } else if folder.is_empty() {
        stem.to_string()
    } else {
        format!("{folder}/{stem}")
    }
}

/// What a declaration of one file brings into the crate.
enum Target {
    /// `mod name;` outside every bracket: the module `dir/name`, whose file
    /// is `dir/name.rs` or `dir/name/mod.rs`.
    Module(String),
    /// `#[path = "file"]`: that file, whose modules lie beside it.
    Named(String),
    /// `include!("file")`: that file.
    Included(String),
}

/// A way from one file to another, and what the attributes say of it.
struct Reach {
    target: Target,
    /// Under exactly `#[cfg(test)]`.
    exact: bool,
    /// In test code.
    test: bool,
}

impl Reach {
    /// The files the compiler reads for this declaration.
    fn files(&self) -> Vec<String> {
        match &self.target {
            Target::Module(module) => vec![format!("{module}.rs"), format!("{module}/mod.rs")],
            Target::Named(file) | Target::Included(file) => vec![file.clone()],
        }
    }

    /// Whether `path` is reached by this declaration: one of its files or,
    /// for a module, a file below it.
    fn covers(&self, path: &str) -> bool {
        match &self.target {
            Target::Module(module) => path
                .strip_prefix(module.as_str())
                .is_some_and(|rest| rest == ".rs" || rest.starts_with('/')),
            Target::Named(file) | Target::Included(file) => path == file,
        }
    }
}

/// The declarations of the file `source` that bring in other files.
fn reaches(source: &Source, marks: &Marks, beside: &BTreeSet<String>) -> Vec<Reach> {
    let (path, text) = (source.path, source.text);
    let code = code_of(&source.tokens);
    let modules = module_dir(path, beside);
    let mut out = Vec::new();
    for at in 0..code.len() {
        let token = |n: usize| code.get(at + n).copied();
        let Some(name) = token(0).and_then(|token| word(text, token)) else {
            continue;
        };
        let in_attribute = marks.attribute.get(at) == Some(&true);
        let string = |n: usize| token(n).and_then(|token| string_of(text, token));
        let (target, of) =
            if name == "mod" && marks.depth.get(at) == Some(&0) && is_mark(text, token(2), ";") {
                let Some(module) = token(1).and_then(|token| word(text, token)) else {
                    continue;
                };
                let module = if modules.is_empty() {
                    module.to_string()
                } else {
                    format!("{modules}/{module}")
                };
                (Target::Module(module), at)
            } else if name == "path" && in_attribute && is_mark(text, token(1), "=") {
                let Some(file) = string(2).and_then(|file| named(path, file)) else {
                    continue;
                };
                // What the attributes say of the module, not of this one,
                // which may stand before `#[cfg(test)]`. `mod` is a keyword
                // and stands in no attribute between the two.
                let item = (at..code.len()).find(|i| is_name(text, code.get(*i).copied(), "mod"));
                (Target::Named(file), item.unwrap_or(at))
            } else if name == "include" && is_mark(text, token(1), "!") {
                let Some(file) = string(3).and_then(|file| named(path, file)) else {
                    continue;
                };
                (Target::Included(file), at)
            } else {
                continue;
            };
        out.push(Reach {
            target,
            exact: marks.exact.get(of) == Some(&true),
            test: marks.test.get(of) == Some(&true),
        });
    }
    out
}

/// The `use` declarations of a file, each read by itself, so that one
/// that cannot be read does not hide the others.
struct Uses<'a> {
    paths: Vec<UsePath<'a>>,
    /// Each declaration, from `use` to its `;`.
    decls: Vec<Span>,
    /// Where each declaration that cannot be read goes wrong.
    unreadable: Vec<usize>,
}

fn uses_of<'a>(text: &'a str, code: &[&Token]) -> Uses<'a> {
    let mut uses = Uses {
        paths: Vec::new(),
        decls: Vec::new(),
        unreadable: Vec::new(),
    };
    let mut at = 0;
    while let Some(token) = code.get(at) {
        at += 1;
        // As `rustlex::use_paths` finds a declaration: `use<..>` in a
        // bound is none.
        let declares = token.kind == TokenKind::Ident
            && token.span.text(text) == Some("use")
            && !is_mark(text, code.get(at).copied(), "<");
        if !declares {
            continue;
        }
        let last = (at..code.len()).find(|i| is_mark(text, code.get(*i).copied(), ";"));
        let start = token.span.start;
        let end = last
            .and_then(|i| code.get(i))
            .map_or(text.len(), |token| token.span.end);
        let decl = Span { start, end };
        uses.decls.push(decl);
        match text.get(start..end).map(rustlex::use_paths) {
            Some(Ok(paths)) => {
                // Only the start of the leaf is read here: the line of a
                // finding, and the token the path ends in.
                for mut used in paths {
                    used.leaf.start += start;
                    uses.paths.push(used);
                }
            }
            Some(Err(error)) => uses.unreadable.push(start + error.span.start),
            None => {}
        }
    }
    uses
}

/// The parts of a `use` path that the rules ask for.
struct Shape<'a> {
    /// The first segment.
    first: &'a str,
    /// The segment before the last; the last itself in a path of one.
    before: &'a str,
    /// The last segment.
    last: &'a str,
    /// The name the path has in the file.
    local: &'a str,
    /// The first segment is `crate`, `super` or `self`.
    own: bool,
}

fn shape<'a>(used: &UsePath<'a>) -> Shape<'a> {
    let segment = |n: Option<usize>| {
        n.and_then(|n| used.segments.get(n))
            .map_or("", |name| plain(name))
    };
    let count = used.segments.len();
    let first = segment(Some(0));
    let last = segment(count.checked_sub(1));
    Shape {
        first,
        before: segment(count.checked_sub(2)),
        last,
        local: used.alias.map_or(last, plain),
        own: ["crate", "super", "self"].contains(&first),
    }
}

/// The names that the `use` declarations of a file give to the real
/// clock, the real threads and `fmt`.
struct Imports<'a> {
    /// What stands for `std::time`.
    time: Vec<&'a str>,
    /// What stands for `std::thread`.
    thread: Vec<&'a str>,
    /// What stands for `fmt`.
    fmt: Vec<&'a str>,
    /// The clocks and waiting functions that the file can name bare.
    bare: Vec<&'a str>,
    /// What stands for `UNIX_EPOCH`.
    epochs: Vec<&'a str>,
    /// `fmt::*` is imported.
    fmt_glob: bool,
}

fn imports_of<'a>(paths: &[UsePath<'a>]) -> Imports<'a> {
    let mut imports = Imports {
        time: vec!["time"],
        thread: vec!["thread"],
        fmt: vec!["fmt"],
        bare: Vec::new(),
        epochs: vec!["UNIX_EPOCH"],
        fmt_glob: false,
    };
    for used in paths {
        let Shape {
            first, last, local, ..
        } = shape(used);
        let real = first == "std";
        let formats = ["core", "alloc", "std"].contains(&first) && last == "fmt";
        if used.glob {
            if real && last == "time" {
                imports.bare.extend(CLOCKS);
            }
            if real && last == "thread" {
                imports.bare.extend(THREADS);
            }
            imports.fmt_glob = imports.fmt_glob || formats;
            continue;
        }
        if formats {
            imports.fmt.push(local);
        }
        if !real {
            continue;
        }
        // Nothing else in `std` has these names, so the module they come
        // through (`std::time`, or a path that leads there) is not asked.
        match last {
            "time" => imports.time.push(local),
            "thread" => imports.thread.push(local),
            "UNIX_EPOCH" => imports.epochs.push(local),
            name if CLOCKS.contains(&name) || THREADS.contains(&name) => imports.bare.push(local),
            _ => {}
        }
    }
    imports
}

/// The findings in the code tokens of one file, and the number of its
/// watchdog markers that excuse a wait.
fn source_findings(
    crates: &Crates,
    dir: &str,
    source: &Source,
    marks: &Marks,
    place: Place,
    confined: bool,
    out: &mut Vec<Found>,
) -> usize {
    let (path, text) = (source.path, source.text);
    let code = code_of(&source.tokens);
    let lines = Lines::of(text);
    let uses = uses_of(text, &code);
    let imports = imports_of(&uses.paths);
    // `at` is the place of a code token, so a mark stands there: `!=
    // Some(&false)` would say the same.
    let in_test = |at: usize| place.test || marks.test.get(at) == Some(&true);
    // The lines of the watchdog markers. Only a line comment begins with
    // `//`, so its kind is not asked; it lies on one line, so its end
    // would give the same line as its start.
    let markers: Vec<usize> = source
        .tokens
        .iter()
        .filter(|token| {
            // Only white space stands before the comment on its line.
            let alone = text
                .get(..token.span.start)
                .and_then(|before| before.rsplit('\n').next())
                .is_some_and(|before| before.trim().is_empty());
            alone
                && token
                    .span
                    .text(text)
                    .and_then(|comment| comment.strip_prefix(MARKER))
                    .is_some_and(|reason| !reason.trim().is_empty())
        })
        .map(|token| lines.line(token.span.start))
        .collect();
    let clock = |line: usize, name: &str| {
        found(
            CODE_TEST,
            path,
            line,
            format!("`{name}` in test code: no test sleeps or reads the real clock"),
        )
    };
    for used in &uses.paths {
        let line = lines.line(used.leaf.start);
        let Shape {
            first,
            before,
            last,
            own,
            ..
        } = shape(used);
        let leaf = code
            .binary_search_by_key(&used.leaf.start, |token| token.span.start)
            .ok();
        let real = first == "std";
        let imported = if used.glob {
            (real && ["time", "thread"].contains(&last)).then(|| format!("{last}::*"))
        } else {
            let named = (real && (CLOCKS.contains(&last) || THREADS.contains(&last)))
                || (!own && last == "UNIX_EPOCH");
            named.then(|| last.to_string())
        };
        if let Some(name) = imported.filter(|_| leaf.is_some_and(in_test)) {
            out.push(clock(line, &name));
        }
        if !confined || own {
            continue;
        }
        let renamed = if INCLUDES.contains(&last) || ENVIRONMENT.contains(&last) {
            Some(last)
        } else {
            used.segments
                .iter()
                .map(|name| plain(name))
                .find(|name| *name == "ptr")
        };
        if let Some(name) = renamed {
            out.push(found(
                CODE_SOURCE,
                path,
                line,
                format!("`use` of `{name}` gives another name to what this check looks for"),
            ));
        } else if before == "fmt" && last == "Pointer" {
            out.push(found(
                CODE_SOURCE,
                path,
                line,
                format!("`Pointer`: {WHY_ADDRESS}"),
            ));
        }
    }
    for offset in uses.unreadable.iter().filter(|_| confined) {
        out.push(found(
            CODE_SOURCE,
            path,
            lines.line(*offset),
            "a `use` declaration that this check cannot read",
        ));
    }
    // The lines of the markers that excuse a wait.
    let mut used = Vec::new();
    for (at, token) in code.iter().enumerate() {
        let line = lines.line(token.span.start);
        let previous = at.checked_sub(1).and_then(|i| code.get(i)).copied();
        let next = |n: usize| code.get(at + n).copied();
        let name = word(text, token);
        let in_use = uses
            .decls
            .iter()
            // mutant-equivalent: (`<=` with `<`) the first token of a
            // declaration is `use`, which no rule asks for.
            .any(|decl| decl.start <= token.span.start && token.span.start < decl.end);
        let in_path = is_mark(text, previous, "::");
        // The name before `::name`.
        let holder = at
            .checked_sub(2)
            .and_then(|i| code.get(i))
            .and_then(|token| word(text, token))
            .filter(|_| in_path);
        let held_by = |names: &[&str]| holder.is_some_and(|holder| names.contains(&holder));
        if let Some(name) = name.filter(|_| in_test(at) && !in_use) {
            let defined = is_name(text, previous, "fn");
            let qualified = (held_by(&imports.time) && CLOCKS.contains(&name))
                || (held_by(&imports.thread) && THREADS.contains(&name));
            let bare = imports.bare.contains(&name)
                && !in_path
                && !is_mark(text, previous, ".")
                && !defined;
            let epoch_read = imports.epochs.contains(&name)
                && is_mark(text, next(1), ".")
                && is_name(text, next(2), "elapsed");
            let waits = WAITS.contains(&name) && !defined;
            // The statement of the token begins after the last `;`, `{`
            // or `}` before it. The token itself is a name and so none of
            // them (`0..=at` would say the same).
            // mutant-equivalent: (0 with 1) no Rust file begins with `;`,
            // `{` or `}`.
            let begins = (0..at)
                .rev()
                .find(|i| {
                    let token = code.get(*i).copied();
                    [";", "{", "}"].iter().any(|end| is_mark(text, token, end))
                })
                .map_or(0, |i| i + 1);
            // A token stands at `begins`, which is at most `at`: the
            // value for none is never taken.
            let above = code
                .get(begins)
                .map_or(line, |token| lines.line(token.span.start))
                .saturating_sub(1);
            let marked = WATCHDOGS.contains(&name) && markers.contains(&above);
            // The epoch under the name of a wait is no wait.
            if (qualified || bare || waits) && !epoch_read && marked {
                used.push(above);
            } else if qualified || bare || epoch_read || waits {
                out.push(clock(line, name));
            }
        }
        if !confined {
            continue;
        }
        let mut source = |text: String| out.push(found(CODE_SOURCE, path, line, text));
        if let Some(content) = string_of(text, token) {
            let raw = token.kind == TokenKind::Literal(rustlex::Literal::RawStr);
            let read = if raw {
                content.to_string()
            } else {
                unescaped(content)
            };
            if prints_address(&read) {
                source(format!(
                    "a `{{:p}}` placeholder prints an address; {WHY_ADDRESS}"
                ));
            }
        }
        if is_punct(text, token, "*")
            && (is_name(text, next(1), "mut")
                || (is_name(text, next(1), "const") && !is_mark(text, next(2), "{")))
        {
            let kind = next(1).and_then(|token| word(text, token)).unwrap_or("");
            source(format!("`*{kind}`: {WHY_ADDRESS}"));
        }
        if (is_punct(text, token, "&") || is_punct(text, token, "&&"))
            && is_name(text, next(1), "raw")
            && (is_name(text, next(2), "const") || is_name(text, next(2), "mut"))
        {
            source(format!("`&raw`: {WHY_ADDRESS}"));
        }
        let Some(name) = name else {
            continue;
        };
        let in_attribute = marks.attribute.get(at) == Some(&true);
        let invoked = is_mark(text, next(1), "!");
        if invoked && is_mark(text, previous, "$") {
            source(format!(
                "`${name}!`: a macro named by a metavariable is chosen where this check does not \
                 look"
            ));
        } else if name == "extern" {
            if is_name(text, next(1), "crate") {
                // Only `alloc` and `core`, written out, are what they
                // say; a macro can supply any other name.
                let linked = next(2).and_then(|token| word(text, token));
                let allowed = place.exact
                    || marks.exact.get(at) == Some(&true)
                    || linked.is_some_and(|name| name == "alloc" || name == "core");
                if !allowed {
                    let what = if linked == Some("std") {
                        "`extern crate std` outside `#[cfg(test)]`"
                    } else {
                        "`extern crate` of what is not written as `alloc` or `core`, outside \
                         `#[cfg(test)]`"
                    };
                    out.push(found(CODE_STD, path, line, what));
                }
            } else if is_mark(text, next(1), "{")
                || (next(1).is_some_and(|token| string_of(text, token).is_some())
                    && is_mark(text, next(2), "{"))
            {
                source("an `extern` block declares what only the linker supplies".to_string());
            }
        } else if name == "arch" {
            source("`arch`: `core::arch` reaches the processor".to_string());
        } else if name == "spin_loop"
            || (name == "atomic" && (in_use || in_path || is_mark(text, next(1), "::")))
        {
            source(format!("`{name}`: {WHY_SHARED}"));
        } else if ADDRESSES.contains(&name) || (name == "into_raw" && !place.into_raw) {
            source(format!("`{name}`: {WHY_ADDRESS}"));
        } else if ADDRESS_METHODS.contains(&name) {
            let called = is_mark(text, previous, ".") && is_mark(text, next(1), "(");
            if called || in_path {
                source(format!("`{name}`: {WHY_ADDRESS}"));
            }
        } else if name == "Pointer" {
            // In a `use` the path says whether this is the trait of `fmt`.
            if !in_use && (held_by(&imports.fmt) || (imports.fmt_glob && holder.is_none())) {
                source(format!("`{name}`: {WHY_ADDRESS}"));
            }
        } else if name == "ptr" {
            if !in_use && (in_path || is_mark(text, next(1), "::")) {
                source(format!("`ptr`: {WHY_ADDRESS}"));
            }
        } else if name == "link" && in_attribute {
            source("`#[link]` names a library outside the crate".to_string());
        } else if name == "path" && in_attribute {
            if is_mark(text, next(1), "=")
                && (is_mark(text, previous, "[") || is_mark(text, previous, ","))
            {
                match next(2).and_then(|token| string_of(text, token)) {
                    Some(file) if stays(crates, dir, path, file) => {}
                    Some(file) => source(format!(
                        "`#[path]` names `{file}`, which is not a Rust file of {}",
                        called(dir)
                    )),
                    None => source("`#[path]` of what is not one plain string".to_string()),
                }
            }
        } else if INCLUDES.contains(&name) && invoked {
            let plain =
                next(2).is_some_and(|t| opens(text, t)) && next(4).is_some_and(|t| closes(text, t));
            match next(3)
                .filter(|_| plain)
                .and_then(|token| string_of(text, token))
            {
                Some(file) if !inside(crates, dir, path, file) => source(format!(
                    "`{name}!` names `{file}`, which is not a file of {}",
                    called(dir)
                )),
                // What `include!` brings in is code, and only `.rs` files
                // are read here.
                Some(file) if name == "include" && !file.ends_with(".rs") => source(format!(
                    "`include!` names `{file}`, which is not a Rust file; this check reads only \
                     `.rs` files"
                )),
                Some(_) => {}
                None => source(format!("`{name}!` of what is not one plain string")),
            }
        } else if ENVIRONMENT.contains(&name) && invoked {
            source(format!(
                "`{name}!`: the environment of the build is not an input of the engine"
            ));
        }
    }
    let (accepted, stale): (Vec<usize>, Vec<usize>) =
        markers.iter().partition(|line| used.contains(line));
    for line in stale {
        out.push(found(
            CODE_TEST,
            path,
            line,
            "watchdog marker with nothing to mark",
        ));
    }
    accepted.len()
}

/// Whether `rest`, a path inside a crate, is a root that Cargo finds by
/// itself and that ships or runs with the crate.
fn is_found_root(rest: &str) -> bool {
    if rest == "src/lib.rs" || rest == "src/main.rs" {
        return true;
    }
    ["src/bin/", "examples/"].iter().any(|folder| {
        rest.strip_prefix(folder).is_some_and(|below| {
            below.ends_with(".rs") && !below.contains('/')
                || below
                    .split_once('/')
                    .is_some_and(|(_, file)| file == "main.rs")
        })
    })
}

/// Whether the tokens `# ! [ no_std ]` stand in the file outside every
/// bracket.
fn has_no_std(source: &Source, marks: &Marks) -> bool {
    let text = source.text;
    let code = code_of(&source.tokens);
    (0..code.len()).any(|at| {
        let token = |n: usize| code.get(at + n).copied();
        marks.depth.get(at) == Some(&0)
            && is_mark(text, token(0), "#")
            && is_mark(text, token(1), "!")
            && is_mark(text, token(2), "[")
            && is_name(text, token(3), "no_std")
            && is_mark(text, token(4), "]")
    })
}

/// Whether the tokens `fn into_raw` stand in the file.
fn defines_into_raw(source: &Source) -> bool {
    let text = source.text;
    let code = code_of(&source.tokens);
    (0..code.len()).any(|at| {
        is_name(text, code.get(at).copied(), "fn")
            && is_name(text, code.get(at + 1).copied(), "into_raw")
    })
}

/// The `OS002` findings on what the confined crate `dir` is built with: a
/// dependency by path, its own or inherited from the workspace, must be an
/// engine crate or an exempt one. A crate from outside the tree is the
/// business of `cargo xtask deps`; dev-dependencies are test code, unless
/// the crate has an example (`examples`), which links them.
fn dependency_findings(
    facts: &Facts,
    crates: &Crates,
    dir: &str,
    table: &Table,
    examples: bool,
    out: &mut Vec<Found>,
) {
    let manifest = manifest_path(dir);
    let prefix = prefix_of(dir);
    let root = facts
        .text("Cargo.toml")
        .and_then(|text| toml::parse(text).ok());
    let shared = root
        .as_ref()
        .and_then(|root| root.table("workspace"))
        .and_then(|workspace| workspace.table("dependencies"));
    let per_target = table
        .table("target")
        .into_iter()
        .flat_map(|targets| targets.entries.iter())
        .filter_map(|entry| entry.value.as_table());
    let kinds = ["dependencies", "build-dependencies", "dev-dependencies"];
    // mutant-equivalent: (3 with 4) beyond the end, `get` gives none, and
    // `unwrap_or` all three.
    let kinds = kinds.get(..if examples { 3 } else { 2 }).unwrap_or(&kinds);
    for holder in core::iter::once(table).chain(per_target) {
        for kind in kinds {
            let entries = holder.table(kind).map_or(&[][..], |t| t.entries.as_slice());
            for entry in entries {
                let Some(own) = entry.value.as_table() else {
                    continue;
                };
                let inherited = own.get("workspace").and_then(Value::as_bool) == Some(true);
                let (from, path) = if inherited {
                    let path = shared
                        .and_then(|shared| shared.table(&entry.key))
                        .and_then(|declared| declared.entry("path"));
                    ("", path)
                } else {
                    (prefix.as_str(), own.entry("path"))
                };
                let Some(path) = path else {
                    continue;
                };
                let written = path.value.as_str().unwrap_or("");
                let joined = format!("{from}{written}");
                let target = normal(&joined)
                    .filter(|_| !written.starts_with('/'))
                    .map(|parts| parts.join("/"));
                let allowed = target.as_deref().is_some_and(|target| {
                    crates.0.contains(target) && (confined(target) || EXEMPT.contains(&target))
                });
                if !allowed {
                    out.push(found(
                        CODE_STD,
                        &manifest,
                        if inherited { entry.line } else { path.line },
                        format!(
                            "the dependency `{}` of {} has the path `{written}`, which is neither \
                             an engine crate nor `pdf-env`, `pdf-simd` or `ffi`",
                            entry.key,
                            called(dir)
                        ),
                    ));
                }
            }
        }
    }
}

/// The `OS002` findings on the manifest and the targets of the crate
/// `dir`, and the roots of its targets.
fn target_findings(
    facts: &Facts,
    crates: &Crates,
    dir: &str,
    out: &mut Vec<Found>,
) -> BTreeSet<String> {
    let manifest = manifest_path(dir);
    let prefix = prefix_of(dir);
    let name = called(dir);
    let mut roots: BTreeSet<String> = crates
        .files(facts, dir, &prefix)
        .filter(|path| {
            path.strip_prefix(prefix.as_str())
                .is_some_and(is_found_root)
        })
        .map(str::to_string)
        .collect();
    let Some(table) = facts
        .text(&manifest)
        .and_then(|text| toml::parse(text).ok())
    else {
        out.push(found(
            CODE_STD,
            &manifest,
            1,
            format!("the manifest of {name} cannot be read"),
        ));
        return roots;
    };
    let script = "has a build script, an ordinary program that `no_std` does not confine";
    let own_script = format!("{prefix}build.rs");
    match table
        .table("package")
        .and_then(|package| package.entry("build"))
    {
        Some(entry) if entry.value.as_bool() == Some(false) => {}
        Some(entry) => out.push(found(
            CODE_STD,
            &manifest,
            entry.line,
            format!("{name} {script}"),
        )),
        None if facts.files.contains_key(&own_script) => {
            out.push(found(CODE_STD, &own_script, 1, format!("{name} {script}")));
        }
        None => {}
    }
    let found_example = format!("{prefix}examples/");
    let examples =
        table.get("example").is_some() || roots.iter().any(|root| root.starts_with(&found_example));
    dependency_findings(facts, crates, dir, &table, examples, out);
    let mut targets: Vec<&Table> = table.table("lib").into_iter().collect();
    for key in ["bin", "example"] {
        let listed = table.get(key).and_then(Value::as_array).unwrap_or_default();
        targets.extend(listed.iter().filter_map(Value::as_table));
    }
    for entry in targets.iter().filter_map(|target| target.entry("path")) {
        let written = entry.value.as_str().unwrap_or("");
        let below = |path: &str, folder: &str| {
            path.strip_prefix(prefix.as_str())
                .is_some_and(|rest| rest.starts_with(folder))
        };
        let root = Some(written)
            .filter(|name| !name.starts_with('/') && name.ends_with(".rs"))
            .and_then(|name| normal(&format!("{prefix}{name}")).map(|parts| parts.join("/")))
            .filter(|path| {
                crates.owner(path) == Some(dir)
                    && facts.files.contains_key(path)
                    && !below(path, "tests/")
                    && !below(path, "benches/")
            });
        match root {
            Some(path) => {
                roots.insert(path);
            }
            None => out.push(found(
                CODE_STD,
                &manifest,
                entry.line,
                format!(
                    "the target path `{written}` names no Rust file of {name} outside `tests/` \
                     and `benches/`"
                ),
            )),
        }
    }
    roots
}

/// What a run prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The number of watchdog markers that excuse a wait.
    pub watchdogs: usize,
    /// The findings.
    pub findings: Vec<Finding>,
}

impl Report {
    /// The line every run prints, findings or not.
    pub fn lines(&self) -> Vec<String> {
        vec![format!("{} watchdog", self.watchdogs)]
    }
}

/// What `cargo xtask lint-os` prints on the tree in `facts`.
pub fn report(facts: &Facts) -> Report {
    inspect(facts, &EXEMPT)
}

/// Enforce no_std confinement with project-owned exceptions.
pub fn audit(root: &Path, exempt: &[&str]) -> Result<Report, XtaskError> {
    let (facts, _) = read_tree(root)?;
    Ok(inspect(&facts, exempt))
}

/// Check explicit std paths in the selected packages, including grouped imports.
pub fn audit_modules(
    root: &Path,
    modules: &[&str],
    only: &[&str],
    exempt: &[&str],
) -> Result<Vec<Finding>, XtaskError> {
    let (facts, _) = read_tree(root)?;
    let crates = crates_of(&facts);
    let mut findings = Vec::new();
    let mut checked = 0;
    for dir in &crates.0 {
        let name = if dir.is_empty() { "." } else { dir.as_str() };
        if exempt.contains(&name) || (!only.is_empty() && !only.contains(&name)) {
            continue;
        }
        let prefix = prefix_of(dir);
        for path in crates
            .files(&facts, dir, &prefix)
            .filter(|path| path.ends_with(".rs"))
        {
            let text = facts
                .text(path)
                .ok_or_else(|| XtaskError::Environment(format!("{path}: invalid UTF-8")))?;
            let source = Source {
                path,
                text,
                tokens: rustlex::tokens(text),
            };
            module_findings(&source, modules, &mut findings);
            checked += 1;
        }
    }
    for name in only {
        let dir = if *name == "." { "" } else { *name };
        if !crates.0.contains(dir) || !root.join(manifest_path(dir)).is_file() {
            return Err(XtaskError::Usage(format!("unknown crate {name}")));
        }
    }
    if checked == 0 {
        return Err(XtaskError::Environment(
            "no Rust files matched the OS policy".into(),
        ));
    }
    findings.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    Ok(findings
        .into_iter()
        .map(|f| finding(f.code, format!("{}:{}", f.path, f.line), f.text))
        .collect())
}

fn inspect(facts: &Facts, exempt: &[&str]) -> Report {
    let crates = crates_of(facts);
    let mut findings = Vec::new();
    let mut watchdogs = 0;
    let workspace = facts
        .text("Cargo.toml")
        .and_then(|text| toml::parse(text).ok());
    for key in ["patch", "replace"] {
        if let Some(entry) = workspace.as_ref().and_then(|root| root.entry(key)) {
            findings.push(finding(
                CODE_STD,
                format!("Cargo.toml:{}", entry.line),
                format!(
                    "`[{key}]` in the workspace manifest puts another crate in the place of one \
                     that this check reads"
                ),
            ));
        }
    }
    for dir in &crates.0 {
        let prefix = prefix_of(dir);
        let confined =
            !exempt.contains(&dir.as_str()) && dir != "tools" && !dir.starts_with("tools/");
        let mut out = Vec::new();
        // The roots say where modules lie, in a tool as well; what is
        // wrong with the manifest of a tool is not the business of this
        // check.
        let mut of_targets = Vec::new();
        let roots = target_findings(facts, &crates, dir, &mut of_targets);
        if confined {
            out.append(&mut of_targets);
        }
        let mut sources = Vec::new();
        for path in crates
            .files(facts, dir, &prefix)
            .filter(|path| path.ends_with(".rs"))
        {
            match facts.text(path) {
                Some(text) => sources.push(Source {
                    path,
                    text,
                    tokens: rustlex::tokens(text),
                }),
                None if confined => out.push(found(
                    CODE_SOURCE,
                    path,
                    1,
                    "the file is not UTF-8; this check cannot read it",
                )),
                None => {}
            }
        }
        let marks: Vec<Marks> = sources
            .iter()
            .map(|source| marks(source.text, &code_of(&source.tokens)))
            .collect();
        // The modules of a root and of a file named by `#[path]` lie
        // beside it.
        let mut beside = roots.clone();
        for (source, marks) in sources.iter().zip(&marks) {
            for reach in reaches(source, marks, &roots) {
                if let Target::Named(file) = reach.target {
                    beside.insert(file);
                }
            }
        }
        let reached: Vec<Vec<Reach>> = sources
            .iter()
            .zip(&marks)
            .map(|(source, marks)| reaches(source, marks, &beside))
            .collect();
        // Shipping code: the roots, and every file that shipping code
        // reaches by a declaration that is not under exactly
        // `#[cfg(test)]`. Each round adds a file or is the last.
        let mut shipping = roots.clone();
        loop {
            let before = shipping.len();
            for (source, reached) in sources.iter().zip(&reached) {
                if shipping.contains(source.path) {
                    for reach in reached.iter().filter(|reach| !reach.exact) {
                        shipping.extend(reach.files());
                    }
                }
            }
            if shipping.len() == before {
                break;
            }
        }
        let into_raw = sources.iter().any(defines_into_raw);
        for (source, marks) in sources.iter().zip(&marks) {
            let rest = source
                .path
                .strip_prefix(prefix.as_str())
                .unwrap_or(source.path);
            // Declared in test code. For `extern crate std` that is enough
            // in a file that shipping code does not reach: a declaration
            // under `cfg(any(test, ..))` in shipping code makes the file
            // shipping code, and one in test code is compiled for tests
            // only.
            let declared = reached
                .iter()
                .flatten()
                .any(|reach| reach.test && reach.covers(source.path));
            let place = Place {
                exact: !shipping.contains(source.path)
                    && (rest.starts_with("tests/") || rest.starts_with("benches/") || declared),
                test: rest.starts_with("tests/") || declared,
                into_raw,
            };
            if confined && roots.contains(source.path) && !has_no_std(source, marks) {
                out.push(found(
                    CODE_STD,
                    source.path,
                    1,
                    format!(
                        "a target of {} begins here without `#![no_std]`",
                        called(dir)
                    ),
                ));
            }
            watchdogs += source_findings(&crates, dir, source, marks, place, confined, &mut out);
        }
        out.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
        findings.extend(
            out.into_iter()
                .map(|f| finding(f.code, format!("{}:{}", f.path, f.line), f.text)),
        );
    }
    Report {
        watchdogs,
        findings,
    }
}

// A grouped import can hide the std prefix from a token-by-token scan.
// Resolve declarations first, then inspect qualified paths outside them.
fn module_findings(source: &Source, modules: &[&str], out: &mut Vec<Found>) {
    let text = source.text;
    let code = code_of(&source.tokens);
    let lines = Lines::of(text);
    let uses = uses_of(text, &code);
    let mut report = |offset, reason: String| {
        out.push(found(CODE_SOURCE, source.path, lines.line(offset), reason))
    };
    for offset in uses.unreadable {
        report(offset, "cannot parse import".into());
    }
    for path in uses.paths {
        let [first, rest @ ..] = path.segments.as_slice() else {
            continue;
        };
        if plain(first) != "std" {
            continue;
        }
        match rest.first().map(|name| plain(name)) {
            Some(name) if modules.contains(&name) => {
                report(path.leaf.start, format!("restricted import of std::{name}"))
            }
            None if path.glob || path.alias.is_some() => report(
                path.leaf.start,
                "cannot audit a glob or alias of std".into(),
            ),
            _ => {}
        }
    }
    let mut declarations = uses.decls.iter().peekable();
    for (at, token) in code.iter().enumerate() {
        if word(text, token) != Some("std") {
            continue;
        }
        let offset = token.span.start;
        while declarations.peek().is_some_and(|span| span.end <= offset) {
            declarations.next();
        }
        if declarations.peek().is_some_and(|span| span.start <= offset) {
            continue;
        }
        if is_name(text, code.get(at + 1).copied(), "as") {
            report(offset, "cannot audit an alias of std".into());
        } else if is_mark(text, code.get(at + 1).copied(), "::")
            && let Some(name) = code.get(at + 2).and_then(|token| word(text, token))
            && modules.contains(&name)
        {
            report(offset, format!("restricted path std::{name}"));
        }
    }
}

/// The findings of `cargo xtask lint-os` on the tree in `facts`.
pub fn check(facts: &Facts) -> Vec<Finding> {
    report(facts).findings
}

/// What `cargo xtask lint-os` prints on the tree below `root`.
pub fn report_of(root: &Path) -> Result<Report, XtaskError> {
    let (facts, _) = read_tree(root)?;
    Ok(report(&facts))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    /// The findings on a tree of the given files, one line each. A manifest
    /// given as the empty text is that of a package and nothing else.
    fn lines(files: &[(&str, &str)]) -> Vec<String> {
        check(&facts(files))
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    /// A tree of the given files below a workspace manifest.
    fn facts(files: &[(&str, &str)]) -> Facts {
        let mut facts = Facts::default();
        facts
            .files
            .insert("Cargo.toml".to_string(), b"[workspace]\n".to_vec());
        for (path, text) in files {
            let text = if path.ends_with("Cargo.toml") && text.is_empty() {
                "[package]\nname = \"x\"\n"
            } else {
                text
            };
            facts
                .files
                .insert((*path).to_string(), text.as_bytes().to_vec());
        }
        facts
    }

    /// The findings on the library `lib` of the engine crate `crates/a`.
    fn engine(lib: &str) -> Vec<String> {
        lines(&[("crates/a/Cargo.toml", ""), ("crates/a/src/lib.rs", lib)])
    }

    /// The findings on a confined library that begins with `#![no_std]`
    /// and goes on with `rest`, which so begins on line 2.
    fn confined(rest: &str) -> Vec<String> {
        engine(&format!("#![no_std]\n{rest}"))
    }

    const NONE: [&str; 0] = [];

    // ---- OS002 ----

    // spec: rules:never-broken:9
    // CLAUDE.md, "Rules that are never broken", rule 8: "All nondeterminism
    // goes through `pdf-env`. No other crate touches the file system, the
    // clock, threads, randomness or helper processes directly." Phase plan
    // E0, 6.7: `lint-os` "checks only that every crate under `crates/`
    // except `pdf-env` ... has `#![no_std]`". Rejecting and accepting
    // fixture of OS002.
    #[test]
    fn an_engine_library_without_no_std_is_os002() {
        assert_eq!(
            engine("pub fn f() {}\n"),
            ["OS002 crates/a/src/lib.rs:1: a target of crates/a begins here without `#![no_std]`"]
        );
        assert_eq!(engine("//! Doc.\n#![no_std]\npub fn f() {}\n"), NONE);
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8, as above. The attribute must be written out: one
    // under `cfg_attr`, in a comment, in a string or inside a module does
    // not make the crate `no_std` in every build.
    #[test]
    fn no_std_must_be_written_out_at_the_top_of_the_root() {
        for lib in [
            "#![cfg_attr(not(test), no_std)]\n",
            "// #![no_std]\n",
            "const A: &str = \"#![no_std]\";\n",
            "mod m {\n    #![no_std]\n}\n",
            "#[no_std]\nmod m {}\n",
            "#![no_std_extra]\n",
            "#![no_std(x)]\n",
        ] {
            let found = engine(lib);
            assert_eq!(found.len(), 1, "{lib}: {found:?}");
            assert!(
                found[0].starts_with("OS002 crates/a/src/lib.rs:1: a target of"),
                "{found:?}"
            );
        }
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: "every crate under `crates/`
    // except `pdf-env` (and later `pdf-simd`, `ffi`)", and "Tools
    // are ordinary programs and are exempt from the OS ban". A crate that
    // only resembles an exempt one, the root package, a member elsewhere
    // and a package inside `pdf-env` are confined.
    #[test]
    fn the_three_named_crates_and_the_tools_are_exempt_and_nothing_else() {
        let lib = "extern crate std;\nextern \"C\" { fn f(); }\npub fn g() {}\n";
        for dir in [
            "crates/pdf-env",
            "crates/pdf-simd",
            "crates/ffi",
            "tools",
            "tools/a",
            "tools/a/b",
        ] {
            let manifest = format!("{dir}/Cargo.toml");
            let path = format!("{dir}/src/lib.rs");
            assert_eq!(lines(&[(&manifest, ""), (&path, lib)]), NONE, "{dir}");
        }
        for dir in [
            "crates/pdf-env2",
            "crates/pdf-env/inner",
            "crates/tools",
            "engine/a",
            "toolsx/a",
        ] {
            let manifest = format!("{dir}/Cargo.toml");
            let path = format!("{dir}/src/lib.rs");
            let found = lines(&[(&manifest, ""), (&path, "pub fn g() {}\n")]);
            assert_eq!(
                found,
                [format!(
                    "OS002 {path}:1: a target of {dir} begins here without `#![no_std]`"
                )],
                "{dir}"
            );
        }
        let mut facts = Facts::default();
        facts.files.insert(
            "Cargo.toml".to_string(),
            b"[workspace]\n\n[package]\nname = \"x\"\n".to_vec(),
        );
        facts
            .files
            .insert("src/lib.rs".to_string(), b"pub fn g() {}\n".to_vec());
        let found: Vec<String> = check(&facts).iter().map(ToString::to_string).collect();
        assert_eq!(
            found,
            ["OS002 src/lib.rs:1: a target of the root package begins here without `#![no_std]`"]
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. Every root that Cargo finds by itself is a target
    // that ships or runs with the crate: the library, the programs and the
    // examples. A module file and the roots of tests and benchmarks (which
    // are programs with `std` in any case) need no attribute.
    #[test]
    fn every_root_cargo_finds_needs_no_std() {
        let found = lines(&[
            ("crates/a/Cargo.toml", ""),
            ("crates/a/src/lib.rs", "#![no_std]\nmod m;\n"),
            ("crates/a/src/m.rs", "pub fn f() {}\n"),
            ("crates/a/src/main.rs", "fn main() {}\n"),
            ("crates/a/src/bin/b.rs", "fn main() {}\n"),
            ("crates/a/src/bin/c/main.rs", "fn main() {}\n"),
            ("crates/a/src/bin/c/part.rs", "pub fn f() {}\n"),
            ("crates/a/examples/e.rs", "fn main() {}\n"),
            ("crates/a/examples/d/main.rs", "fn main() {}\n"),
            ("crates/a/tests/t.rs", "#[test]\nfn t() {}\n"),
            ("crates/a/benches/b.rs", "fn main() {}\n"),
        ]);
        let roots: Vec<&str> = found
            .iter()
            .map(|line| {
                assert!(line.starts_with("OS002 ") && line.contains(":1: a target of crates/a"));
                line.split(':').next().unwrap()
            })
            .collect();
        assert_eq!(
            roots,
            [
                "OS002 crates/a/examples/d/main.rs",
                "OS002 crates/a/examples/e.rs",
                "OS002 crates/a/src/bin/b.rs",
                "OS002 crates/a/src/bin/c/main.rs",
                "OS002 crates/a/src/main.rs",
            ]
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. A root that the manifest moves with `path` is a
    // root all the same; one that the check cannot find in the crate, or
    // that hides below `tests/` (where `std` is allowed), is rejected.
    #[test]
    fn a_root_moved_by_the_manifest_needs_no_std() {
        let manifest = "[package]\nname = \"x\"\n\n[lib]\npath = \"src/other.rs\"\n\n[[bin]]\nname = \"p\"\npath = \"prog/p.rs\"\n\n[[example]]\nname = \"e\"\npath = \"ex/e.rs\"\n";
        let found = lines(&[
            ("crates/a/Cargo.toml", manifest),
            ("crates/a/src/other.rs", "pub fn f() {}\n"),
            ("crates/a/prog/p.rs", "fn main() {}\n"),
            ("crates/a/ex/e.rs", "fn main() {}\n"),
        ]);
        assert_eq!(
            found,
            [
                "OS002 crates/a/ex/e.rs:1: a target of crates/a begins here without `#![no_std]`",
                "OS002 crates/a/prog/p.rs:1: a target of crates/a begins here without `#![no_std]`",
                "OS002 crates/a/src/other.rs:1: a target of crates/a begins here without `#![no_std]`",
            ]
        );
        for (path, line) in [
            ("../b/src/lib.rs", 5),
            ("/abs/lib.rs", 5),
            ("src/missing.rs", 5),
            ("tests/lib.rs", 5),
            ("benches/lib.rs", 5),
            ("src/lib.txt", 5),
        ] {
            let manifest = format!("[package]\nname = \"x\"\n\n[lib]\npath = \"{path}\"\n");
            let found = lines(&[
                ("crates/a/Cargo.toml", &manifest),
                ("crates/a/tests/lib.rs", "#![no_std]\n"),
                ("crates/a/benches/lib.rs", "#![no_std]\n"),
                ("crates/a/abs/lib.rs", "#![no_std]\n"),
                ("crates/a/src/lib.txt", "#![no_std]\n"),
                ("crates/b/Cargo.toml", ""),
                ("crates/b/src/lib.rs", "#![no_std]\n"),
            ]);
            assert_eq!(
                found,
                [format!(
                    "OS002 crates/a/Cargo.toml:{line}: the target path `{path}` names no Rust \
                     file of crates/a outside `tests/` and `benches/`"
                )],
                "{path}"
            );
        }
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. A manifest that cannot be read hides its targets.
    #[test]
    fn an_unreadable_manifest_of_an_engine_crate_is_os002() {
        assert_eq!(
            lines(&[
                ("crates/a/Cargo.toml", "[package\n"),
                ("crates/a/src/lib.rs", "#![no_std]\n")
            ]),
            ["OS002 crates/a/Cargo.toml:1: the manifest of crates/a cannot be read"]
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: "has no `extern crate std`
    // outside `#[cfg(test)]`". Rejecting and accepting fixture; the name
    // may be raw or renamed, and only the exact attribute permits it.
    #[test]
    fn extern_crate_std_outside_cfg_test_is_os002() {
        let at = |line: usize| {
            [format!(
                "OS002 crates/a/src/lib.rs:{line}: `extern crate std` outside `#[cfg(test)]`"
            )]
        };
        assert_eq!(confined("extern crate std;\n"), at(2));
        assert_eq!(confined("\nextern crate std as other;\n"), at(3));
        assert_eq!(confined("extern crate r#std;\n"), at(2));
        assert_eq!(confined("#[macro_use]\nextern crate std;\n"), at(3));
        assert_eq!(
            confined("#[cfg(any(test, feature = \"std\"))]\nextern crate std;\n"),
            at(3)
        );
        assert_eq!(confined("#[cfg(not(test))]\nextern crate std;\n"), at(3));
        assert_eq!(
            confined("#[cfg_attr(test, macro_use)]\nextern crate std;\n"),
            at(3)
        );
        assert_eq!(
            confined("#[cfg(test)]\nfn f() {}\nextern crate std;\n"),
            at(4)
        );
        assert_eq!(confined("mod m {\n    extern crate std;\n}\n"), at(3));
        assert_eq!(confined("#[cfg(test)]\nextern crate std;\n"), NONE);
        assert_eq!(
            confined("#[cfg(test)]\n#[macro_use]\nextern crate std;\n"),
            NONE
        );
        assert_eq!(
            confined("#[macro_use]\n#[cfg(test)]\nextern crate std;\n"),
            NONE
        );
        assert_eq!(
            confined(
                "#[cfg(test)]\nmod tests {\n    extern crate std;\n    use std::vec::Vec;\n}\n"
            ),
            NONE
        );
        assert_eq!(confined("extern crate alloc;\nextern crate core;\n"), NONE);
        assert_eq!(
            confined("// extern crate std;\nconst A: &str = \"extern crate std;\";\n"),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7, as above. A file is test code
    // as a whole when it is below `tests/` or `benches/`, when it begins
    // with `#![cfg(test)]`, or when it is the file of `#[cfg(test)] mod
    // name;`, at either place the compiler looks, with the files below it.
    #[test]
    fn extern_crate_std_is_accepted_in_files_that_are_test_code() {
        let std = "extern crate std;\n";
        assert_eq!(
            lines(&[
                ("crates/a/Cargo.toml", ""),
                (
                    "crates/a/src/lib.rs",
                    "#![no_std]\n#[cfg(test)]\nmod tests;\n#[cfg(test)]\npub(crate) mod more;\nmod inner;\n"
                ),
                ("crates/a/src/tests.rs", std),
                (
                    "crates/a/src/more/mod.rs",
                    "extern crate std;\nmod deeper;\n"
                ),
                ("crates/a/src/more/deeper.rs", std),
                ("crates/a/src/inner.rs", "#[cfg(test)]\nmod checks;\n"),
                ("crates/a/src/inner/checks.rs", std),
                (
                    "crates/a/src/whole.rs",
                    "#![cfg(test)]\nextern crate std;\nmod part;\n"
                ),
                ("crates/a/src/whole/part.rs", std),
                ("crates/a/src/m/mod.rs", "#[cfg(test)]\nmod x;\n"),
                ("crates/a/src/m/x.rs", std),
                (
                    "crates/a/src/bin/tool/main.rs",
                    "#![no_std]\n#[cfg(test)]\nmod t;\n"
                ),
                ("crates/a/src/bin/tool/t.rs", std),
                (
                    "crates/a/examples/e/main.rs",
                    "#![no_std]\n#[cfg(test)]\nmod t;\n"
                ),
                ("crates/a/examples/e/t.rs", std),
                ("crates/a/tests/t.rs", std),
                ("crates/a/benches/b.rs", std),
            ]),
            NONE
        );
        assert_eq!(
            lines(&[
                ("crates/a/Cargo.toml", ""),
                (
                    "crates/a/src/lib.rs",
                    "#![no_std]\nmod tests;\n#[cfg(test)]\nmod other;\nmod m {\n    #[cfg(test)]\n    mod x;\n}\n#[cfg(test)]\nmod t {\n}\n#[cfg(any(test, feature = \"f\"))]\nmod loose;\n"
                ),
                ("crates/a/src/tests.rs", std),
                ("crates/a/src/inner/other.rs", std),
                // Not the file of `m::x`, which would be `m/x.rs`.
                ("crates/a/src/x.rs", std),
                // Below a module with a body; read as shipping code.
                ("crates/a/src/t/y.rs", std),
                // Test code, but not under exactly `#[cfg(test)]`.
                ("crates/a/src/loose.rs", std),
                ("crates/a/examples/e.rs", "#![no_std]\nextern crate std;\n"),
            ]),
            [
                "OS002 crates/a/examples/e.rs:2: `extern crate std` outside `#[cfg(test)]`",
                "OS002 crates/a/src/inner/other.rs:1: `extern crate std` outside `#[cfg(test)]`",
                "OS002 crates/a/src/loose.rs:1: `extern crate std` outside `#[cfg(test)]`",
                "OS002 crates/a/src/t/y.rs:1: `extern crate std` outside `#[cfg(test)]`",
                "OS002 crates/a/src/tests.rs:1: `extern crate std` outside `#[cfg(test)]`",
                "OS002 crates/a/src/x.rs:1: `extern crate std` outside `#[cfg(test)]`",
            ]
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8: "No other crate touches the file system, the
    // clock ...". A `no_std` crate may still be built with a crate that has
    // `std`; the plan's text does not name this, the strict reading rejects
    // a dependency by path on anything but an engine crate or one of the
    // three exempt crates. Dev-dependencies are test code and may be tools.
    #[test]
    fn a_dependency_on_a_tool_is_os002() {
        let lib = ("crates/a/src/lib.rs", "#![no_std]\n");
        let others = [
            ("crates/b/Cargo.toml", ""),
            ("crates/b/src/lib.rs", "#![no_std]\n"),
            ("crates/pdf-env/Cargo.toml", ""),
            ("tools/t/Cargo.toml", ""),
        ];
        let with = |manifest: &str| {
            let mut files = vec![("crates/a/Cargo.toml", manifest), lib];
            files.extend(others);
            lines(&files)
        };
        let text = |line: usize, key: &str, path: &str| {
            format!(
                "OS002 crates/a/Cargo.toml:{line}: the dependency `{key}` of crates/a has the path `{path}`, which is neither an engine crate nor `pdf-env`, `pdf-simd` or `ffi`"
            )
        };
        assert_eq!(
            with(
                "[package]\nname = \"a\"\n\n[dependencies]\nb = { path = \"../b\" }\npdf-env = { path = \"../pdf-env\" }\nouter = \"1\"\nother = { version = \"1\" }\n\n[dev-dependencies]\nt = { path = \"../../tools/t\" }\n"
            ),
            NONE
        );
        assert_eq!(
            with("[package]\nname = \"a\"\n\n[dependencies]\nt = { path = \"../../tools/t\" }\n"),
            [text(5, "t", "../../tools/t")]
        );
        assert_eq!(
            with(
                "[package]\nname = \"a\"\n\n[build-dependencies]\nkit = { path = \"../../tools/t\", package = \"t\" }\n\n[target.'cfg(unix)'.dependencies.u]\npath = \"../../tools/t/\"\n"
            ),
            [
                text(5, "kit", "../../tools/t"),
                text(8, "u", "../../tools/t/"),
            ]
        );
        // A path that names no crate of the tree, or leaves it.
        assert_eq!(
            with(
                "[package]\nname = \"a\"\n\n[dependencies]\nx = { path = \"../nothing\" }\ny = { path = \"../../../y\" }\nz = { path = \"/z\" }\nw = { path = \"../b/src\" }\nv = { path = \"/../b\" }\n"
            ),
            [
                text(5, "x", "../nothing"),
                text(6, "y", "../../../y"),
                text(7, "z", "/z"),
                text(8, "w", "../b/src"),
                text(9, "v", "/../b"),
            ]
        );
        // Inherited from the workspace: the path is read from the root.
        let mut facts = Facts::default();
        for (path, text) in [
            (
                "Cargo.toml",
                "[workspace]\n\n[workspace.dependencies]\nt = { path = \"tools/t\" }\nb = { path = \"crates/b\" }\n",
            ),
            (
                "crates/a/Cargo.toml",
                "[package]\nname = \"a\"\n\n[dependencies]\nt = { workspace = true }\nb.workspace = true\n",
            ),
            lib,
            ("crates/b/Cargo.toml", "[package]\nname = \"b\"\n"),
            ("crates/b/src/lib.rs", "#![no_std]\n"),
            ("tools/t/Cargo.toml", "[package]\nname = \"t\"\n"),
        ] {
            facts
                .files
                .insert(path.to_string(), text.as_bytes().to_vec());
        }
        let found: Vec<String> = check(&facts).iter().map(ToString::to_string).collect();
        assert_eq!(found, [text(5, "t", "tools/t")]);
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8: "No other crate touches the file system, the
    // clock ...". A build script is an ordinary program with `std`; the
    // plan's text does not name it, the strict reading rejects it.
    #[test]
    fn a_build_script_of_an_engine_crate_is_os002() {
        let lib = ("crates/a/src/lib.rs", "#![no_std]\n");
        let text =
            "crates/a has a build script, an ordinary program that `no_std` does not confine";
        assert_eq!(
            lines(&[
                ("crates/a/Cargo.toml", ""),
                lib,
                ("crates/a/build.rs", "fn main() {}\n")
            ]),
            [format!("OS002 crates/a/build.rs:1: {text}")]
        );
        let named = "[package]\nname = \"x\"\nbuild = \"gen.rs\"\n";
        assert_eq!(
            lines(&[("crates/a/Cargo.toml", named), lib]),
            [format!("OS002 crates/a/Cargo.toml:3: {text}")]
        );
        let on = "[package]\nname = \"x\"\nbuild = true\n";
        assert_eq!(
            lines(&[("crates/a/Cargo.toml", on), lib]),
            [format!("OS002 crates/a/Cargo.toml:3: {text}")]
        );
        let off = "[package]\nname = \"x\"\nbuild = false\n";
        assert_eq!(
            lines(&[
                ("crates/a/Cargo.toml", off),
                lib,
                ("crates/a/build.rs", "fn main() {}\n")
            ]),
            NONE
        );
        assert_eq!(
            lines(&[
                ("tools/a/Cargo.toml", ""),
                ("tools/a/build.rs", "fn main() {}\n")
            ]),
            NONE
        );
    }

    // ---- OS001 ----

    fn os001(line: usize, text: &str) -> [String; 1] {
        [format!("OS001 crates/a/src/lib.rs:{line}: {text}")]
    }

    const ADDRESS: &str = "an address differs from run to run";

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: "uses none of the few
    // nondeterminism sources that exist without `std`: `{:p}` formatting".
    // Rejecting and accepting fixture of OS001.
    #[test]
    fn a_pointer_placeholder_is_os001() {
        let text = format!("a `{{:p}}` placeholder prints an address; {ADDRESS}");
        for spec in [
            "{:p}", "{0:p}", "{name:p}", "{:#p}", "{:>12p}", "{:1$p}", "{{{:p}}}", "{} {:p}",
            "{:p }",
        ] {
            let lib = format!(
                "\npub fn f(x: &u8) -> alloc::string::String {{ alloc::format!(\"{spec}\", x) }}\n"
            );
            assert_eq!(confined(&lib), os001(3, &text), "{spec}");
        }
        assert_eq!(confined("const A: &str = r#\"{:p}\"#;\n"), os001(2, &text));
        for spec in [
            "{}", "{:?}", "{p}", "{:p<5}", "{{:p}}", "{:x}", ":p", "{p:>3}", "{:p", "{:.p$}",
        ] {
            let lib = format!("const A: &str = \"{spec}\";\n");
            assert_eq!(confined(&lib), NONE, "{spec}");
        }
        assert_eq!(confined("// {:p}\n/// {:p}\npub fn f() {}\n"), NONE);
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: "`core::arch`". The name is
    // rejected wherever it stands, so that no import, glob or raw
    // spelling brings it in unseen.
    #[test]
    fn core_arch_is_os001_however_it_is_reached() {
        let text = "`arch`: `core::arch` reaches the processor";
        assert_eq!(
            confined("use core::arch::x86_64::_rdtsc;\n"),
            os001(2, text)
        );
        assert_eq!(confined("use core::{arch as a, fmt};\n"), os001(2, text));
        assert_eq!(
            confined("use core::*;\n\npub fn f() { arch::x(); }\n"),
            os001(4, text)
        );
        assert_eq!(
            confined("pub fn f() { ::core::r#arch::x(); }\n"),
            os001(2, text)
        );
        assert_eq!(
            confined(
                "#[cfg(target_arch = \"x86_64\")]\npub fn f() {}\n// core::arch\npub const A: &str = \"core::arch\";\npub fn search() {}\n"
            ),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: "`extern` blocks, `#[link]`".
    // A function with a foreign calling convention is not a block.
    #[test]
    fn an_extern_block_and_a_link_attribute_are_os001() {
        let block = "an `extern` block declares what only the linker supplies";
        assert_eq!(
            confined("extern \"C\" {\n    fn clock() -> u64;\n}\n"),
            os001(2, block)
        );
        assert_eq!(confined("extern {\n}\n"), os001(2, block));
        assert_eq!(confined("\nextern r\"C\" {}\n"), os001(3, block));
        let found = confined("#[link(name = \"c\")]\nextern \"C\" {}\n");
        assert_eq!(
            found,
            [
                "OS001 crates/a/src/lib.rs:2: `#[link]` names a library outside the crate",
                &format!("OS001 crates/a/src/lib.rs:3: {block}"),
            ]
        );
        assert_eq!(
            confined("#[cfg_attr(unix, link(name = \"c\"))]\npub fn f() {}\n"),
            os001(2, "`#[link]` names a library outside the crate")
        );
        assert_eq!(
            confined(
                "pub extern \"C\" fn f() {}\npub fn link() {}\npub type F = extern \"C\" fn();\nextern crate alloc;\n#[doc = \"link\"]\npub fn g() {}\n"
            ),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: "`include!` outside the
    // crate". Each of the three including macros and `#[path]` may name
    // one plain string inside the crate and nothing else.
    #[test]
    fn an_include_that_leaves_the_crate_is_os001() {
        for (call, what) in [
            ("include!(\"../../b/src/x.rs\");", "`include!`"),
            (
                "const A: &str = include_str!(\"../../../docs/plan.md\");",
                "`include_str!`",
            ),
            (
                "const A: &[u8] = include_bytes!(\"/etc/hosts\");",
                "`include_bytes!`",
            ),
            (
                "const A: &[u8] = core::include_bytes!(\"..\\\\x\");",
                "`include_bytes!`",
            ),
            ("const A: &str = include_str!(\"C:/x\");", "`include_str!`"),
        ] {
            let found = confined(&format!("{call}\n"));
            assert_eq!(found.len(), 1, "{call}: {found:?}");
            assert!(
                found[0].starts_with(&format!("OS001 crates/a/src/lib.rs:2: {what} names `"))
                    && found[0].ends_with("`, which is not a file of crates/a"),
                "{found:?}"
            );
        }
        assert_eq!(
            confined("const A: &str = include_str!(concat!(\"a\", \"b\"));\n"),
            os001(2, "`include_str!` of what is not one plain string")
        );
        assert_eq!(
            confined("const A: &str = include_str!(\"a\", \"b\");\n"),
            os001(2, "`include_str!` of what is not one plain string")
        );
        assert_eq!(
            confined("#[path = \"../../b/src/m.rs\"]\nmod m;\n"),
            os001(
                2,
                "`#[path]` names `../../b/src/m.rs`, which is not a Rust file of crates/a"
            )
        );
        assert_eq!(
            confined("#[path = \"data.txt\"]\nmod m;\n"),
            os001(
                2,
                "`#[path]` names `data.txt`, which is not a Rust file of crates/a"
            )
        );
        assert_eq!(
            confined(
                "include!(\"gen.rs\");\nconst A: &str = include_str!(\"../data/a.txt\");\nconst B: &[u8] = include_bytes! [r\"b.bin\"];\n#[path = \"other/m.rs\"]\nmod m;\npub fn include() {}\npub fn path() {}\nm!(x, path = \"/etc\");\n#[cfg(path = \"/x\")]\npub fn f() {}\n"
            ),
            NONE
        );
        // A package inside the crate is another crate.
        assert_eq!(
            lines(&[
                ("crates/a/Cargo.toml", ""),
                (
                    "crates/a/src/lib.rs",
                    "#![no_std]\nconst A: &str = include_str!(\"../inner/x.txt\");\n"
                ),
                ("crates/a/inner/Cargo.toml", ""),
            ]),
            os001(
                2,
                "`include_str!` names `../inner/x.txt`, which is not a file of crates/a"
            )
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. Strict reading, where the plan's list is silent:
    // `env!` and `option_env!` read the environment of the build, which is
    // not an input the engine was given.
    #[test]
    fn the_environment_of_the_build_is_os001() {
        let text = "the environment of the build is not an input of the engine";
        assert_eq!(
            confined("const A: &str = env!(\"HOME\");\n"),
            os001(2, &format!("`env!`: {text}"))
        );
        assert_eq!(
            confined("const A: Option<&str> = core::option_env!(\"HOME\");\n"),
            os001(2, &format!("`option_env!`: {text}"))
        );
        assert_eq!(
            confined("pub fn f(env: &u8) -> u8 { *env }\npub mod env {}\n"),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. A `use` that gives one of the macros, or
    // `core::ptr`, another name would let it be called unseen.
    #[test]
    fn a_use_that_renames_a_checked_name_is_os001() {
        let text = |name: &str| {
            format!("`use` of `{name}` gives another name to what this check looks for")
        };
        assert_eq!(confined("use core::env as e;\n"), os001(2, &text("env")));
        assert_eq!(
            confined("\nuse core::{fmt, include_str as inc};\n"),
            os001(3, &text("include_str"))
        );
        assert_eq!(
            confined("use ::core::include_bytes;\n"),
            os001(2, &text("include_bytes"))
        );
        assert_eq!(confined("use core::include;\n"), os001(2, &text("include")));
        assert_eq!(
            confined("use core::option_env as o;\n"),
            os001(2, &text("option_env"))
        );
        assert_eq!(confined("use core::{ptr as p};\n"), os001(2, &text("ptr")));
        assert_eq!(confined("use core::ptr::*;\n"), os001(2, &text("ptr")));
        assert_eq!(
            confined(
                "use alloc::vec::Vec;\nuse crate::env::Thing;\nuse pdf_env::path;\nuse super::ptr;\n"
            ),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. Strict reading: `{:p}` is one way to an address,
    // and safe code has others; an address differs from run to run.
    #[test]
    fn an_address_by_other_means_is_os001() {
        let word = |name: &str| format!("`{name}`: {ADDRESS}");
        assert_eq!(
            confined("pub fn f(x: &u8) -> usize { x as *const u8 as usize }\n"),
            os001(2, &word("*const"))
        );
        assert_eq!(
            confined("pub fn f(x: &mut u8) -> usize { x as *mut u8 as usize }\n"),
            os001(2, &word("*mut"))
        );
        assert_eq!(
            confined("pub fn f(x: u8) -> usize { (&raw const x) as usize }\n"),
            os001(2, &word("&raw"))
        );
        assert_eq!(
            confined("pub fn f(x: u8) -> usize { (&&raw const x).len() }\n"),
            os001(2, &word("&raw"))
        );
        assert_eq!(
            confined("pub fn f(x: &u8) -> usize { core::ptr::from_ref(x).is_null() as usize }\n"),
            os001(2, &word("ptr"))
        );
        assert_eq!(confined("m!(core::ptr);\n"), os001(2, &word("ptr")));
        assert_eq!(
            confined("use core::*;\npub fn f() -> bool { ptr::null::<u8>().is_null() }\n"),
            os001(3, &word("ptr"))
        );
        for name in [
            "as_ptr",
            "as_mut_ptr",
            "into_raw",
            "addr_of",
            "addr_of_mut",
            "NonNull",
            "expose_provenance",
        ] {
            assert_eq!(
                confined(&format!("\npub fn f() {{ x.{name}(); }}\n")),
                os001(3, &word(name)),
                "{name}"
            );
        }
        assert_eq!(
            confined(
                "pub fn f(a: u8, b: u8, ptr: u8, raw: &u8) -> u8 { a * const { 2 } * b * ptr * *raw }\npub const X: u8 = 1;\npub fn g(x: &mut u8) -> &mut u8 { &mut *x }\npub fn h(raw: u8) -> u8 { let r = &raw; let s = &&raw; **s + *r }\n"
            ),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8: "threads" go through `pdf-env`. Strict reading:
    // atomics and spinning are shared state and waiting that the
    // simulator schedules only when they come from `pdf-env`.
    #[test]
    fn atomics_and_spinning_are_os001() {
        let text = |name: &str| {
            format!(
                "`{name}`: shared state and waiting go through `pdf-env`, where the simulator sees them"
            )
        };
        assert_eq!(
            confined("use core::sync::atomic::AtomicU8;\n"),
            os001(2, &text("atomic"))
        );
        assert_eq!(
            confined("pub fn f() { core::hint::spin_loop(); }\n"),
            os001(2, &text("spin_loop"))
        );
        assert_eq!(
            confined("use alloc::sync::Arc;\npub fn atomically() {}\n"),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. Test code of an engine crate is not excused from
    // OS001, and every finding of a file is reported, in order; a file
    // that is not UTF-8 cannot be shown to be clean.
    #[test]
    fn every_file_of_an_engine_crate_is_read_and_tests_are_not_excused() {
        let mut facts = Facts::default();
        for (path, bytes) in [
            ("Cargo.toml", &b"[workspace]\n"[..]),
            ("crates/a/Cargo.toml", b"[package]\nname = \"x\"\n"),
            ("crates/a/src/lib.rs", b"#![no_std]\n#[cfg(test)]\nmod tests {\n    extern \"C\" {}\n    const A: &str = \"{:p}\";\n}\n"),
            ("crates/a/src/bad.rs", b"\xff\xfe"),
            ("crates/a/tests/t.rs", b"use core::arch;\n"),
            ("crates/a/benches/b.rs", b"use core::arch;\n"),
            ("tools/t/Cargo.toml", b"[package]\nname = \"t\"\n"),
            ("tools/t/src/bad.rs", b"\xff\xfe"),
        ] {
            facts.files.insert(path.to_string(), bytes.to_vec());
        }
        let found: Vec<String> = check(&facts).iter().map(ToString::to_string).collect();
        assert_eq!(
            found,
            [
                "OS001 crates/a/benches/b.rs:1: `arch`: `core::arch` reaches the processor",
                "OS001 crates/a/src/bad.rs:1: the file is not UTF-8; this check cannot read it",
                "OS001 crates/a/src/lib.rs:4: an `extern` block declares what only the linker supplies",
                &format!(
                    "OS001 crates/a/src/lib.rs:5: a `{{:p}}` placeholder prints an address; {ADDRESS}"
                ),
                "OS001 crates/a/tests/t.rs:1: `arch`: `core::arch` reaches the processor",
            ]
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: "`{:p}` formatting". A brace,
    // a colon or the letter written as an escape is the same placeholder
    // to the compiler; a raw string has no escapes.
    #[test]
    fn a_pointer_placeholder_written_with_escapes_is_os001() {
        let text = format!("a `{{:p}}` placeholder prints an address; {ADDRESS}");
        for spec in [
            r"\x7b:p}",
            r"{:\x70}",
            r"\u{7b}\u{3A}\u{70}\u{7D}",
            r"{\x3ap}",
            r"\\{:p}",
            "{:\\\n      p}",
            r"{:p\n}",
            r"{:p\t}",
            r"\u{7_b}:p}",
            r"{\t{:p}}",
        ] {
            let lib = format!("const A: &str = \"{spec}\";\n");
            assert_eq!(confined(&lib), os001(2, &text), "{spec}");
        }
        for spec in [
            r"\x7b:q}",
            r"\\x7b:p}",
            r"\u{7b",
            r"\x7",
            r"\u{110000}:p}",
            r"{:\u{71}}",
        ] {
            let lib = format!("const A: &str = \"{spec}\";\n");
            assert_eq!(confined(&lib), NONE, "{spec}");
        }
        assert_eq!(confined("const A: &str = r\"\\x7b:p}\";\n"), NONE);
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. A `use` declaration that cannot be read could
    // hide a renaming; the compiler rejects it too, so nothing is lost.
    #[test]
    fn a_use_that_cannot_be_read_is_os001() {
        assert_eq!(
            confined("\nuse core::{fmt;\n"),
            os001(3, "a `use` declaration that this check cannot read")
        );
    }

    // ---- OS003 ----

    fn os003(path: &str, line: usize, name: &str) -> String {
        format!(
            "OS003 {path}:{line}: `{name}` in test code: no test sleeps or reads the real clock"
        )
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development", conventions: "No test sleeps,
    // reads the real clock or depends on real thread timing." Rejecting
    // and accepting fixture of OS003: a test of a tool crate. The same
    // names in code that ships are the tool's own business.
    #[test]
    fn a_test_that_sleeps_or_reads_the_clock_is_os003() {
        let path = "tools/a/src/lib.rs";
        let lib = "\
use std::time::Instant;
pub fn wait() { std::thread::sleep(D); }
#[test]
fn t() {
    std::thread::sleep(D);
    let a = Instant::now();
    let b = std::time::SystemTime::now();
    let c = std::time::UNIX_EPOCH.elapsed();
    std::thread::park_timeout(D);
    std::thread::sleep_ms(1);
    std::thread::sleep_until(a);
}
";
        assert_eq!(
            lines(&[("tools/a/Cargo.toml", ""), (path, lib)]),
            [
                os003(path, 5, "sleep"),
                os003(path, 6, "Instant"),
                os003(path, 7, "SystemTime"),
                os003(path, 8, "UNIX_EPOCH"),
                os003(path, 9, "park_timeout"),
                os003(path, 10, "sleep_ms"),
                os003(path, 11, "sleep_until"),
            ]
        );
        let good = "\
use std::time::Instant;
pub fn wait() { std::thread::sleep(D); }
#[test]
fn t() {
    sim.sleep(D);
    fn sleep() {}
    let asleep = \"sleep Instant\"; // sleep
    let fixed = std::time::UNIX_EPOCH + D;
    let later = std::time::UNIX_EPOCH.checked_add(D);
}
";
        assert_eq!(lines(&[("tools/a/Cargo.toml", ""), (path, good)]), NONE);
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "No test sleeps, reads the real clock", as above. What
    // counts as test code: an item under `#[test]` or an attribute path
    // ending in `test`, under a `cfg` naming `test` (but not
    // `cfg(not(test))`), a block or file with `#![cfg(test)]`, a file
    // below `tests/`, and the file of a `#[cfg(test)] mod name;`.
    // Benchmarks measure time and are not tests.
    #[test]
    fn test_code_is_found_by_attribute_and_by_place() {
        let path = "crates/pdf-env/src/lib.rs";
        let one = |text: &str| lines(&[("crates/pdf-env/Cargo.toml", ""), (path, text)]);
        for (text, line) in [
            ("#[test]\nfn t() { thread::sleep(D); }\n", 2),
            (
                "#[cfg(test)]\nmod tests {\n    fn help() {\n        thread::sleep(D);\n    }\n}\n",
                4,
            ),
            ("#[cfg(test)]\nuse std::thread::sleep;\n", 2),
            (
                "#[cfg(all(test, unix))]\nfn help() { thread::sleep(D); }\n",
                2,
            ),
            ("#[sim::test]\n#[inline]\nfn t() { thread::sleep(D); }\n", 3),
            (
                "mod m {\n    #![cfg(test)]\n    fn help() { thread::sleep(D); }\n}\n",
                3,
            ),
            ("#![cfg(test)]\n\nfn help() { thread::sleep(D); }\n", 3),
            (
                "#[test]\nfn t() -> Result<[u8; 2], ()> { thread::sleep(D); }\n",
                2,
            ),
        ] {
            assert_eq!(one(text), [os003(path, line, "sleep")], "{text}");
        }
        for text in [
            "#[cfg(not(test))]\nfn real() { thread::sleep(D); }\n",
            "#[cfg(unix)]\nfn real() { thread::sleep(D); }\n",
            "#[test]\nfn t() {}\nfn real() { thread::sleep(D); }\n",
            "#[cfg(test)]\nuse a::b;\nfn real() { thread::sleep(D); }\n",
            "#[cfg(test)]\nmod tests {}\nfn real() { thread::sleep(D); }\n",
            "mod m {\n    #![cfg(test)]\n}\nfn real() { thread::sleep(D); }\n",
            "#[doc = \"test\"]\nfn real() { thread::sleep(D); }\n",
            "#[cfg_attr(test, inline)]\nfn real() { thread::sleep(D); }\n",
        ] {
            assert_eq!(one(text), NONE, "{text}");
        }
        assert_eq!(
            lines(&[
                ("tools/a/Cargo.toml", ""),
                (
                    "tools/a/src/lib.rs",
                    "#[cfg(test)]\nmod tests;\nmod real;\n"
                ),
                ("tools/a/src/tests.rs", "fn help() { thread::sleep(D); }\n"),
                ("tools/a/src/real.rs", "fn real() { thread::sleep(D); }\n"),
                ("tools/a/tests/t.rs", "fn help() { thread::sleep(D); }\n"),
                (
                    "tools/a/tests/common/mod.rs",
                    "fn help() { thread::sleep(D); }\n"
                ),
                (
                    "tools/a/benches/b.rs",
                    "fn main() { let t = Instant::now(); }\n"
                ),
                ("tools/a/examples/e.rs", "fn main() { thread::sleep(D); }\n"),
                ("crates/a/Cargo.toml", ""),
                (
                    "crates/a/src/lib.rs",
                    "#![no_std]\n#[test]\nfn t() { thread::sleep(D); }\n"
                ),
            ]),
            [
                os003("crates/a/src/lib.rs", 3, "sleep"),
                os003("tools/a/src/tests.rs", 1, "sleep"),
                os003("tools/a/tests/common/mod.rs", 1, "sleep"),
                os003("tools/a/tests/t.rs", 1, "sleep"),
            ]
        );
    }

    // ---- fix round after the review of step A13 ----

    fn one_crate(lib: &str, file: &str, text: &str) -> Vec<String> {
        lines(&[
            ("crates/a/Cargo.toml", ""),
            ("crates/a/src/lib.rs", lib),
            (file, text),
        ])
    }

    /// The findings on the library `lib` of the tool crate `tools/a`.
    fn tool(lib: &str) -> Vec<String> {
        lines(&[("tools/a/Cargo.toml", ""), ("tools/a/src/lib.rs", lib)])
    }

    const TOOL: &str = "tools/a/src/lib.rs";

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: "has no `extern crate std`
    // outside `#[cfg(test)]`". A macro can supply the name (`extern crate
    // $k as s;` with `e!(std)` compiles in a `no_std` crate, rustc 1.100.1),
    // so only `alloc` and `core`, written out, may follow.
    #[test]
    fn extern_crate_of_anything_but_alloc_or_core_is_os002() {
        let at = |line: usize| {
            [format!(
                "OS002 crates/a/src/lib.rs:{line}: `extern crate` of what is not written as `alloc` or `core`, outside `#[cfg(test)]`"
            )]
        };
        assert_eq!(
            confined(
                "macro_rules! e {\n    ($k:ident) => {\n        extern crate $k as s;\n    };\n}\ne!(std);\n"
            ),
            at(4)
        );
        assert_eq!(confined("extern crate self as me;\n"), at(2));
        assert_eq!(confined("extern crate other;\n"), at(2));
        assert_eq!(confined("m!(extern crate);\n"), at(2));
        assert_eq!(confined("#[cfg(test)]\nextern crate other;\n"), NONE);
        assert_eq!(
            confined("extern crate r#alloc;\nextern crate core as c;\n"),
            NONE
        );
        assert_eq!(
            lines(&[("tools/a/Cargo.toml", ""), (TOOL, "extern crate other;\n")]),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7, as above. A file is test code
    // for `extern crate std` only if every way to it is a declaration under
    // exactly `#[cfg(test)]`: `#[path]`, `include!` and a second `mod` of
    // the same name under `#[cfg(not(test))]` (which compiles, rustc
    // 1.100.1) make it shipping code, with the modules it declares.
    #[test]
    fn a_file_that_shipping_code_reaches_is_shipping_code() {
        let std = "extern crate std;\n";
        let at = |file: &str| {
            [format!(
                "OS002 {file}:1: `extern crate std` outside `#[cfg(test)]`"
            )]
        };
        let x = "crates/a/tests/x.rs";
        assert_eq!(
            one_crate("#![no_std]\n#[path = \"../tests/x.rs\"]\nmod x;\n", x, std),
            at(x)
        );
        let b = "crates/a/benches/x.rs";
        assert_eq!(
            one_crate("#![no_std]\ninclude!(\"../benches/x.rs\");\n", b, std),
            at(b)
        );
        let t = "crates/a/src/t.rs";
        assert_eq!(
            one_crate(
                "#![no_std]\n#[cfg(test)]\nmod t;\n#[cfg(not(test))]\n#[path = \"t.rs\"]\nmod t;\n",
                t,
                std
            ),
            at(t)
        );
        // The modules of a file named by `#[path]` lie beside it.
        assert_eq!(
            lines(&[
                ("crates/a/Cargo.toml", ""),
                (
                    "crates/a/src/lib.rs",
                    "#![no_std]\n#[path = \"../tests/x.rs\"]\nmod x;\n"
                ),
                (x, "mod y;\n"),
                ("crates/a/tests/y.rs", std),
            ]),
            at("crates/a/tests/y.rs")
        );
        // Reached under exactly `#[cfg(test)]` only: test code.
        assert_eq!(
            one_crate(
                "#![no_std]\n#[cfg(test)]\n#[path = \"../tests/x.rs\"]\nmod x;\n",
                x,
                std
            ),
            NONE
        );
        assert_eq!(
            one_crate(
                "#![no_std]\n#[path = \"x/t.rs\"]\n#[cfg(test)]\nmod t;\n",
                "crates/a/src/x/t.rs",
                std
            ),
            NONE
        );
        assert_eq!(
            one_crate(
                "#![no_std]\n#[cfg(test)]\ninclude!(\"../benches/x.rs\");\n",
                b,
                std
            ),
            NONE
        );
        assert_eq!(
            one_crate(
                "#![no_std]\n#[cfg(test)]\nmod t {\n    include!(\"body.rs\");\n}\n",
                "crates/a/src/body.rs",
                std
            ),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7. A file that Cargo builds as a
    // program of its own is shipping code even where another root declares
    // it as a test module.
    #[test]
    fn a_root_that_is_also_a_test_module_is_shipping_code() {
        assert_eq!(
            lines(&[
                ("crates/a/Cargo.toml", ""),
                ("crates/a/src/lib.rs", "#![no_std]\n"),
                (
                    "crates/a/src/bin/tool.rs",
                    "#![no_std]\n#[cfg(test)]\nmod t;\n"
                ),
                ("crates/a/src/bin/t.rs", "#![no_std]\nextern crate std;\n"),
            ]),
            ["OS002 crates/a/src/bin/t.rs:2: `extern crate std` outside `#[cfg(test)]`"]
        );
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development": "No test sleeps, reads the real
    // clock". A module file named by `#[path]` under `#[cfg(test)]` is test
    // code.
    #[test]
    fn a_module_file_named_by_path_under_cfg_test_is_test_code() {
        let sleeps = "fn help() { std::thread::sleep(D); }\n";
        assert_eq!(
            lines(&[
                ("tools/a/Cargo.toml", ""),
                (TOOL, "#[cfg(test)]\n#[path = \"x/t.rs\"]\nmod t;\n"),
                ("tools/a/src/x/t.rs", sleeps),
            ]),
            [os003("tools/a/src/x/t.rs", 1, "sleep")]
        );
        assert_eq!(
            lines(&[
                ("tools/a/Cargo.toml", ""),
                (TOOL, "#[path = \"x/t.rs\"]\nmod t;\n"),
                ("tools/a/src/x/t.rs", sleeps),
            ]),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: "`include!` outside the
    // crate". Only `.rs` files are read by this check, so `include!`, which
    // brings in code, must name one; the two macros that bring in data may
    // name any file of the crate.
    #[test]
    fn an_include_of_what_is_not_a_rust_file_is_os001() {
        assert_eq!(
            confined("include!(\"gen.txt\");\n"),
            os001(
                2,
                "`include!` names `gen.txt`, which is not a Rust file; this check reads only `.rs` files"
            )
        );
        assert_eq!(
            confined(
                "include!(\"gen.rs\");\nconst A: &str = include_str!(\"gen.txt\");\nconst B: &[u8] = include_bytes!(\"gen\");\n"
            ),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. An example links the dev-dependencies, so in a
    // crate with an example they are held to the rule of the dependencies.
    #[test]
    fn a_dev_dependency_on_a_tool_is_os002_when_the_crate_has_an_example() {
        let dev =
            "[package]\nname = \"a\"\n\n[dev-dependencies]\nt = { path = \"../../tools/t\" }\n";
        let listed = format!("{dev}\n[[example]]\nname = \"e\"\npath = \"ex/e.rs\"\n");
        let with = |manifest: &str, example: &str| {
            lines(&[
                ("crates/a/Cargo.toml", manifest),
                ("crates/a/src/lib.rs", "#![no_std]\n"),
                (example, "#![no_std]\n"),
                ("tools/t/Cargo.toml", ""),
            ])
        };
        let text = "OS002 crates/a/Cargo.toml:5: the dependency `t` of crates/a has the path `../../tools/t`, which is neither an engine crate nor `pdf-env`, `pdf-simd` or `ffi`";
        assert_eq!(with(dev, "crates/a/src/m.rs"), NONE);
        assert_eq!(with(dev, "crates/a/examples/e.rs"), [text]);
        assert_eq!(with(dev, "crates/a/examples/d/main.rs"), [text]);
        assert_eq!(with(&listed, "crates/a/ex/e.rs"), [text]);
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8, as above: a file in `examples` is an example though
    // the manifest lists none, so its dev-dependencies are held to the rule.
    #[test]
    fn a_file_in_examples_is_an_example_without_an_example_table() {
        assert_eq!(
            lines(&[
                (
                    "crates/a/Cargo.toml",
                    "[package]\nname = \"a\"\n\n[dev-dependencies]\nt = { path = \"../../tools/t\" }\n"
                ),
                ("crates/a/src/lib.rs", "#![no_std]\n"),
                ("crates/a/examples/e.rs", "#![no_std]\n"),
                ("tools/t/Cargo.toml", ""),
            ]),
            [
                "OS002 crates/a/Cargo.toml:5: the dependency `t` of crates/a has the path `../../tools/t`, which is neither an engine crate nor `pdf-env`, `pdf-simd` or `ffi`"
            ]
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. Strict reading (addresses): a `use` of anything
    // below `core::ptr` brings in a name this check does not know.
    #[test]
    fn a_use_below_core_ptr_is_os001() {
        let text = "`use` of `ptr` gives another name to what this check looks for";
        assert_eq!(confined("use core::ptr::from_ref;\n"), os001(2, text));
        assert_eq!(
            confined("use alloc::{vec::Vec, ptr::{from_ref as f}};\n"),
            os001(2, text)
        );
        assert_eq!(
            confined("use core::{\n    fmt,\n    ptr::{self, from_mut},\n};\n"),
            [
                format!("OS001 crates/a/src/lib.rs:4: {text}"),
                format!("OS001 crates/a/src/lib.rs:4: {text}"),
            ]
        );
        assert_eq!(
            confined("use crate::ptr::Thing;\nuse super::ptr::x;\nuse self::ptr::y;\n"),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. Strict reading (addresses): the methods that turn
    // a pointer into a number, as a call or a path; a field or a function
    // of ours with such a name is no address.
    #[test]
    fn the_methods_that_give_an_address_are_os001_as_calls_and_paths() {
        for name in ["addr", "with_addr", "expose_provenance"] {
            let text = format!("`{name}`: {ADDRESS}");
            assert_eq!(
                confined(&format!("\npub fn f() {{ x.{name}(); }}\n")),
                os001(3, &text),
                "{name}"
            );
            assert_eq!(
                confined(&format!("\npub fn f() {{ T::{name}(x); }}\n")),
                os001(3, &text),
                "{name}"
            );
            assert_eq!(
                confined(&format!(
                    "pub struct S {{ pub {name}: u32 }}\npub fn {name}(s: &S, {name}: u32) -> u32 {{ s.{name} + {name} }}\n"
                )),
                NONE,
                "{name}"
            );
        }
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. Strict reading (addresses): further names that
    // give a pointer, wherever they stand.
    #[test]
    fn more_names_that_give_an_address_are_os001() {
        for name in ["as_ptr_range", "as_mut_ptr_range", "raw_get"] {
            assert_eq!(
                confined(&format!("\npub fn f() {{ x.{name}(); }}\n")),
                os001(3, &format!("`{name}`: {ADDRESS}")),
                "{name}"
            );
        }
        assert_eq!(
            confined("use core::cell::UnsafeCell;\n"),
            os001(2, &format!("`UnsafeCell`: {ADDRESS}"))
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. `m!(env)` with `$n!("HOME")` in the macro reads the
    // environment of the build (compiles, rustc 1.100.1) without the name
    // standing before a `!`; a macro named by a metavariable is rejected.
    #[test]
    fn a_macro_named_by_a_metavariable_is_os001() {
        assert_eq!(
            confined(
                "macro_rules! m {\n    ($n:ident) => {\n        $n!(\"HOME\")\n    };\n}\npub const H: &str = m!(env);\n"
            ),
            os001(
                4,
                "`$n!`: a macro named by a metavariable is chosen where this check does not look"
            )
        );
        assert_eq!(
            confined(
                "macro_rules! m {\n    ($a:expr, $b:expr) => {\n        $a != $b && !$a && $crate::k!($a)\n    };\n}\n"
            ),
            NONE
        );
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "No test sleeps, reads the real clock". The epoch under
    // another name: its import in test code, and `elapsed` of the new name.
    #[test]
    fn the_epoch_under_another_name_is_os003() {
        assert_eq!(
            tool(
                "use std::time::UNIX_EPOCH as E;\n#[test]\nfn t() {\n    let a = E.elapsed();\n}\n"
            ),
            [os003(TOOL, 4, "E")]
        );
        assert_eq!(
            tool(
                "#[cfg(test)]\nmod tests {\n    use std::time::{\n        Duration,\n        UNIX_EPOCH as E,\n    };\n}\n"
            ),
            [os003(TOOL, 5, "UNIX_EPOCH")]
        );
        assert_eq!(
            tool(
                "use std::time::UNIX_EPOCH;\n#[test]\nfn t() {\n    let a = UNIX_EPOCH + D;\n    let b = E.elapsed();\n}\n"
            ),
            NONE
        );
        assert_eq!(
            tool(
                "#[cfg(test)]\nmod tests {\n    use crate::UNIX_EPOCH;\n    use other::time::UNIX_EPOCH as F;\n    fn t() { F.elapsed(); }\n}\n"
            ),
            [os003(TOOL, 4, "UNIX_EPOCH")]
        );
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "No test sleeps, reads the real clock or depends on real
    // thread timing." A wait with a limit in real time is a sleep.
    #[test]
    fn a_wait_with_a_limit_in_real_time_is_os003() {
        assert_eq!(
            tool(
                "#[test]\nfn t() {\n    rx.recv_timeout(D);\n    cv.wait_timeout(g, D);\n    cv.wait_timeout_while(g, D, f);\n    std::thread::park_timeout_ms(1);\n}\n"
            ),
            [
                os003(TOOL, 3, "recv_timeout"),
                os003(TOOL, 4, "wait_timeout"),
                os003(TOOL, 5, "wait_timeout_while"),
                os003(TOOL, 6, "park_timeout_ms"),
            ]
        );
        assert_eq!(
            tool(
                "#[cfg(test)]\nmod tests {\n    fn recv_timeout() {}\n    fn wait_timeout() {}\n    fn wait_timeout_while() {}\n    fn park_timeout_ms() {}\n}\npub fn real() { rx.recv_timeout(D); }\n"
            ),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. Strict reading (addresses): `into_raw` of `Box`,
    // `Rc` and `Arc` gives a pointer; a crate that defines a function of
    // that name is taken to call its own.
    #[test]
    fn into_raw_passes_in_a_crate_that_defines_it() {
        let calls = "#![no_std]\nmod m;\npub fn f(x: m::T) -> u32 { x.into_raw() }\n";
        let defines =
            "pub struct T(u32);\nimpl T {\n    pub fn into_raw(self) -> u32 { self.0 }\n}\n";
        assert_eq!(one_crate(calls, "crates/a/src/m.rs", defines), NONE);
        assert_eq!(
            confined("pub fn f(b: B) { let _ = alloc::boxed::Box::into_raw(b); }\n"),
            os001(2, &format!("`into_raw`: {ADDRESS}"))
        );
        // What another crate defines does not excuse this one.
        assert_eq!(
            lines(&[
                ("crates/a/Cargo.toml", ""),
                (
                    "crates/a/src/lib.rs",
                    "#![no_std]\npub fn f(x: T) -> u32 { x.into_raw() }\n"
                ),
                ("crates/b/Cargo.toml", ""),
                ("crates/b/src/lib.rs", "#![no_std]\npub fn into_raw() {}\n"),
            ]),
            os001(2, &format!("`into_raw`: {ADDRESS}"))
        );
        assert_eq!(
            confined("pub fn fn_into_raw() {}\npub fn f(x: T) -> u32 { x.into_raw() }\n"),
            os001(3, &format!("`into_raw`: {ADDRESS}"))
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8: "threads". `atomic` is the module only as a
    // segment of a path or in a `use`; a field or parameter of that name
    // is not shared state.
    #[test]
    fn atomic_is_os001_only_as_a_path_segment_or_in_a_use() {
        let text = "`atomic`: shared state and waiting go through `pdf-env`, where the simulator sees them";
        assert_eq!(
            confined(
                "pub struct S { pub atomic: bool }\npub fn f(atomic: bool) -> S { S { atomic } }\n"
            ),
            NONE
        );
        assert_eq!(
            confined("pub fn f() { core::sync::atomic::fence(O); }\n"),
            os001(2, text)
        );
        assert_eq!(confined("use core::sync::{atomic as a};\n"), os001(2, text));
        assert_eq!(
            confined("use core::sync::*;\n\npub fn f() { atomic::fence(O); }\n"),
            os001(4, text)
        );
        assert_eq!(
            confined("pub fn f() { m!(sync::atomic); }\n"),
            os001(2, text)
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. Strict reading (addresses): `fmt::Pointer` is the
    // trait behind `{:p}`; a type of ours named `Pointer` is not.
    #[test]
    fn pointer_is_os001_only_as_the_trait_of_fmt() {
        let text = format!("`Pointer`: {ADDRESS}");
        assert_eq!(
            confined(
                "pub struct Pointer(u32);\npub fn f(p: Pointer) -> Pointer { Pointer(p.0) }\nuse crate::fmt::Pointer as P;\npub fn g() { x.Pointer(); other::Pointer(1); }\n"
            ),
            NONE
        );
        assert_eq!(
            confined("impl core::fmt::Pointer for S {}\n"),
            os001(2, &text)
        );
        assert_eq!(
            confined("use core::fmt::{\n    Display,\n    Pointer as P,\n};\n"),
            os001(4, &text)
        );
        assert_eq!(
            confined("use alloc::fmt as f;\n\nimpl f::Pointer for S {}\n"),
            os001(4, &text)
        );
        assert_eq!(
            confined("use core::fmt::*;\n\nimpl Pointer for S {}\n"),
            os001(4, &text)
        );
        assert_eq!(
            confined(
                "use other::fmt as f;\nuse other::fmt::*;\nimpl f::Pointer for S {}\nimpl Pointer for T {}\n"
            ),
            NONE
        );
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "No test sleeps, reads the real clock". The names are the
    // real ones only as `thread::sleep`, `time::Instant`, `time::SystemTime`
    // or when the file imports them from `std`; a sleep of the simulator, a
    // field and a type of ours pass.
    #[test]
    fn a_sleep_and_a_clock_of_our_own_pass() {
        assert_eq!(
            tool(
                "#[test]\nfn t() {\n    sim::sleep(D);\n    let s = S { sleep: 1 };\n    let i = Instant::new(3);\n    let w: SystemTime = clock.wall();\n    park_timeout(D);\n}\n"
            ),
            NONE
        );
        assert_eq!(
            tool(
                "#[cfg(test)]\nmod tests {\n    use crate::time::Instant;\n    use sim::thread::sleep;\n    use sim::time::*;\n    use sim::thread::*;\n    use sim::time as st;\n    use sim::thread as th;\n    fn t() { sleep(D); let a = Instant::now(); st::Instant::now(); th::sleep(D); }\n}\n"
            ),
            NONE
        );
        assert_eq!(
            tool(
                "use std::time::{Instant as I, SystemTime};\nuse std::thread::sleep as nap;\n#[test]\nfn t() {\n    nap(D);\n    let a = I::now();\n    let b = SystemTime::now();\n    let c = time::Instant::now();\n    thread::sleep(D);\n    x.nap(D);\n    other::nap(D);\n    fn nap() {}\n    time::sleep(D);\n    thread::Instant::now();\n}\n"
            ),
            [
                os003(TOOL, 5, "nap"),
                os003(TOOL, 6, "I"),
                os003(TOOL, 7, "SystemTime"),
                os003(TOOL, 8, "Instant"),
                os003(TOOL, 9, "sleep"),
            ]
        );
        assert_eq!(
            tool(
                "use std::time::*;\nuse std::thread::*;\n#[test]\nfn t() {\n    sleep(D);\n    let a = Instant::now();\n}\n"
            ),
            [os003(TOOL, 5, "sleep"), os003(TOOL, 6, "Instant")]
        );
        assert_eq!(
            tool(
                "use std::time as clock;\nuse std::thread as th;\n#[test]\nfn t() {\n    th::sleep(D);\n    let a = clock::SystemTime::now();\n}\n"
            ),
            [os003(TOOL, 5, "sleep"), os003(TOOL, 6, "SystemTime")]
        );
        // The import itself, where it stands in test code.
        assert_eq!(
            tool(
                "#[cfg(test)]\nmod tests {\n    use std::time::{Duration, Instant};\n    use std::thread::*;\n    use std::time::*;\n    use std::thread::park_timeout as p;\n    use std::time;\n    use std::thread::spawn;\n}\n"
            ),
            [
                os003(TOOL, 3, "Instant"),
                os003(TOOL, 4, "thread::*"),
                os003(TOOL, 5, "time::*"),
                os003(TOOL, 6, "park_timeout"),
            ]
        );
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "No test sleeps, reads the real clock". What counts as
    // test code: the item of an outer attribute on a field, a variant or a
    // match arm ends at the `,` on its level; an item that begins with a
    // keyword goes on to its `;` or `}` (`fn f<A, B>`).
    #[test]
    fn an_attribute_on_a_field_or_an_arm_holds_to_the_comma() {
        assert_eq!(
            tool("pub struct S {\n    #[cfg(test)]\n    a: u8,\n    b: std::time::Instant,\n}\n"),
            NONE
        );
        assert_eq!(
            tool(
                "fn f(x: u8) {\n    match x {\n        #[cfg(test)]\n        1 => help(),\n        _ => std::thread::sleep(D),\n    }\n}\n"
            ),
            NONE
        );
        assert_eq!(
            tool("pub struct S {\n    #[cfg(test)]\n    a: std::time::Instant,\n    b: u8,\n}\n"),
            [os003(TOOL, 3, "Instant")]
        );
        for item in [
            "fn f<A, B>() { std::thread::sleep(D); }",
            "impl<A, B> S<A, B> { fn f() { std::thread::sleep(D); } }",
            "trait T<A, B> { fn f() { std::thread::sleep(D); } }",
            "struct S<A, B>(A, B, std::thread::sleep);",
            "enum E<A, B> { V(std::thread::sleep) }",
            "union U<A, B> { a: std::thread::sleep }",
            "type T = Map<u8, std::thread::sleep>;",
            "static X: Map<u8, std::thread::sleep> = Map::new();",
            "const X: Map<u8, std::thread::sleep> = Map::new();",
            "let x = f::<u8, std::thread::sleep>();",
        ] {
            assert_eq!(
                tool(&format!("#[cfg(test)]\n{item}\n")),
                [os003(TOOL, 2, "sleep")],
                "{item}"
            );
        }
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "No test sleeps, reads the real clock". What counts as
    // test code: a `cfg` whose `test` stands under a `not` is not test
    // code; `cfg(any(test, feature = "x"))` is (and is not the exact
    // `#[cfg(test)]` that permits `extern crate std`).
    #[test]
    fn a_negated_test_in_a_cfg_is_not_test_code() {
        let real = "fn real() { std::thread::sleep(D); }\n";
        for cfg in [
            "not(any(test, loom))",
            "all(unix, not(test))",
            "not(all(not(unix), any(loom, test)))",
            "feature = \"test\"",
            "any(not(test), not(not(not(test))))",
        ] {
            assert_eq!(tool(&format!("#[cfg({cfg})]\n{real}")), NONE, "{cfg}");
        }
        for cfg in [
            "not(not(test))",
            "any(test, feature = \"x\")",
            "all(not(unix), test)",
            "all(not(any(a, b)), any(c, test))",
        ] {
            assert_eq!(
                tool(&format!("#[cfg({cfg})]\n{real}")),
                [os003(TOOL, 2, "sleep")],
                "{cfg}"
            );
        }
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. A finding on a `use` stands on the line of the
    // name, so that it can be found in a declaration of many lines.
    #[test]
    fn a_finding_on_a_use_stands_on_the_line_of_the_name() {
        assert_eq!(
            confined("use core::{\n    fmt,\n    env as e,\n};\n"),
            os001(
                4,
                "`use` of `env` gives another name to what this check looks for"
            )
        );
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "No test sleeps, reads the real clock". The modules of a
    // root that the manifest moves, and of a file named by `#[path]`, lie
    // beside that file, as the compiler reads them.
    #[test]
    fn the_modules_of_a_moved_root_lie_beside_it() {
        let sleeps = "fn help() { std::thread::sleep(D); }\n";
        for manifest in [
            "[package]\nname = \"a\"\n\n[lib]\npath = \"x/core.rs\"\n",
            "[package]\nname = \"a\"\n\n[[bin]]\nname = \"p\"\npath = \"x/core.rs\"\n",
            "[package]\nname = \"a\"\n\n[[example]]\nname = \"p\"\npath = \"x/core.rs\"\n",
        ] {
            assert_eq!(
                lines(&[
                    ("tools/a/Cargo.toml", manifest),
                    ("tools/a/x/core.rs", "#[cfg(test)]\nmod t;\n"),
                    ("tools/a/x/t.rs", sleeps),
                    ("tools/a/x/core/t.rs", sleeps),
                ]),
                [os003("tools/a/x/t.rs", 1, "sleep")],
                "{manifest}"
            );
        }
        assert_eq!(
            lines(&[
                ("tools/a/Cargo.toml", ""),
                (TOOL, "#[path = \"d/x.rs\"]\nmod m;\nmod n;\n"),
                ("tools/a/src/d/x.rs", "#[cfg(test)]\nmod c;\n"),
                ("tools/a/src/d/c.rs", sleeps),
                ("tools/a/src/d/x/c.rs", sleeps),
                ("tools/a/src/n.rs", "#[cfg(test)]\nmod c;\n"),
                ("tools/a/src/n/c.rs", sleeps),
                ("tools/a/src/c.rs", sleeps),
            ]),
            [
                os003("tools/a/src/d/c.rs", 1, "sleep"),
                os003("tools/a/src/n/c.rs", 1, "sleep"),
            ]
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. A `use` that cannot be read is reported and does
    // not hide what the other declarations of the file rename.
    #[test]
    fn one_unreadable_use_does_not_hide_the_others() {
        assert_eq!(
            confined("use core::option_env as o;\nuse core::{fmt;\nuse core::env as e;\n"),
            [
                "OS001 crates/a/src/lib.rs:2: `use` of `option_env` gives another name to what this check looks for",
                "OS001 crates/a/src/lib.rs:3: a `use` declaration that this check cannot read",
                "OS001 crates/a/src/lib.rs:4: `use` of `env` gives another name to what this check looks for",
            ]
        );
        // `use<..>` in a bound is no declaration.
        assert_eq!(
            confined(
                "pub fn f<'a>(x: &'a u8) -> impl Sized + use<'a> { x }\nuse core::env as e;\n"
            ),
            os001(
                3,
                "`use` of `env` gives another name to what this check looks for"
            )
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. `[patch]` and `[replace]` of the workspace put
    // another crate in the place of one this check has read.
    #[test]
    fn a_patch_or_replace_table_of_the_workspace_is_os002() {
        let mut facts = Facts::default();
        facts.files.insert(
            "Cargo.toml".to_string(),
            b"[workspace]\n\n[patch.crates-io]\nx = { path = \"x\" }\n\n[replace]\n\"y:1.0.0\" = { path = \"y\" }\n".to_vec(),
        );
        let found: Vec<String> = check(&facts).iter().map(ToString::to_string).collect();
        let text = |line: usize, key: &str| {
            format!(
                "OS002 Cargo.toml:{line}: `[{key}]` in the workspace manifest puts another crate in the place of one that this check reads"
            )
        };
        assert_eq!(found, [text(3, "patch"), text(6, "replace")]);
        // The same tables in the manifest of a member are ignored by Cargo.
        assert_eq!(
            lines(&[
                (
                    "crates/a/Cargo.toml",
                    "[package]\nname = \"a\"\n\n[patch.crates-io]\nx = { path = \"x\" }\n"
                ),
                ("crates/a/src/lib.rs", "#![no_std]\n"),
            ]),
            NONE
        );
    }
    // ---- cases that the mutants of the fix round asked for ----

    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development": "No test sleeps, reads the real
    // clock". The item of an attribute on the last field, which no comma
    // follows, ends with the block it stands in.
    #[test]
    fn an_attribute_on_the_last_field_ends_with_the_block() {
        assert_eq!(
            tool(
                "pub struct S {\n    #[cfg(test)]\n    a: u8\n}\npub fn f() { std::thread::sleep(D); }\n"
            ),
            NONE
        );
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development": "No test sleeps, reads the real
    // clock". Only `#[path]`, `include!` and `mod name;` declare a file: a
    // variable `path`, a field `include` and a module `t` beside `tx.rs` do
    // not make another file test code; a module under `cfg(any(test, ..))`
    // is test code.
    #[test]
    fn only_a_declaration_makes_a_file_test_code() {
        let sleeps = "pub fn f() { std::thread::sleep(D); }\n";
        assert_eq!(
            lines(&[
                ("tools/a/Cargo.toml", ""),
                (
                    TOOL,
                    "mod t;\n#[cfg(test)]\nmod u {\n    fn f(mut s: S) { let path = \"t.rs\"; s.include = (\"t.rs\"); }\n}\n"
                ),
                ("tools/a/src/t.rs", sleeps),
            ]),
            NONE
        );
        assert_eq!(
            lines(&[
                ("tools/a/Cargo.toml", ""),
                (TOOL, "#[cfg(test)]\nmod t;\nmod tx;\n"),
                ("tools/a/src/tx.rs", sleeps),
            ]),
            NONE
        );
        assert_eq!(
            lines(&[
                ("tools/a/Cargo.toml", ""),
                (TOOL, "#[cfg(any(test, feature = \"x\"))]\nmod t;\n"),
                ("tools/a/src/t.rs", sleeps),
            ]),
            [os003("tools/a/src/t.rs", 1, "sleep")]
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: "has no `extern crate std`
    // outside `#[cfg(test)]`". Shipping code reaches a file through a
    // `mod.rs` and through a chain of files in any order.
    #[test]
    fn shipping_code_reaches_a_file_through_other_files() {
        let finding =
            ["OS002 crates/a/src/t.rs:1: `extern crate std` outside `#[cfg(test)]`".to_string()];
        assert_eq!(
            lines(&[
                ("crates/a/Cargo.toml", ""),
                (
                    "crates/a/src/lib.rs",
                    "#![no_std]\nmod a;\n#[cfg(test)]\nmod t;\n"
                ),
                ("crates/a/src/a/mod.rs", "#[path = \"../t.rs\"]\nmod t;\n"),
                ("crates/a/src/t.rs", "extern crate std;\n"),
            ]),
            finding
        );
        // `a.rs` is read before `z.rs`, which makes it shipping code.
        assert_eq!(
            lines(&[
                ("crates/a/Cargo.toml", ""),
                (
                    "crates/a/src/lib.rs",
                    "#![no_std]\nmod z;\n#[cfg(test)]\nmod t;\n"
                ),
                ("crates/a/src/z.rs", "#[path = \"a.rs\"]\nmod a;\n"),
                ("crates/a/src/a.rs", "#[path = \"t.rs\"]\nmod t;\n"),
                ("crates/a/src/t.rs", "extern crate std;\n"),
            ]),
            finding
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. What is found in and around a `use`: `use<..>` in
    // a bound hides nothing after it; a declaration that cannot be read is
    // reported where it goes wrong; a tool may import what it likes.
    #[test]
    fn a_use_is_read_for_what_it_is() {
        assert_eq!(
            confined(
                "pub fn f<'a>(x: &'a u8) -> impl Sized + use<'a> { core::ptr::null::<u8>(); x }\n"
            ),
            os001(2, &format!("`ptr`: {ADDRESS}"))
        );
        assert_eq!(
            confined("use core::{\n    fmt;\n"),
            os001(3, "a `use` declaration that this check cannot read")
        );
        assert_eq!(
            tool("use core::ptr;\nuse core::env as e;\nuse core::{fmt;\n"),
            NONE
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8. `Pointer` is the trait of `fmt` under a name that
    // a `use` gives to `std::fmt` as well; a `Pointer` of another crate, a
    // parameter called `fmt` and a path of our own beside `fmt::*` pass.
    #[test]
    fn pointer_is_told_from_its_namesakes() {
        assert_eq!(
            confined("use std::fmt as f;\nimpl f::Pointer for S {}\n"),
            os001(3, &format!("`Pointer`: {ADDRESS}"))
        );
        assert_eq!(
            confined("use pdf_x::Pointer;\npub fn f(fmt: Pointer) {}\n"),
            NONE
        );
        assert_eq!(
            confined("use core::fmt::*;\npub fn f(x: my::Pointer) {}\n"),
            NONE
        );
    }
    // ---- the watchdog exemption (ruling after the fix round) ----

    const MARK: &str = "// os003: watchdog: a run that hangs must fail its test";

    /// The findings on a test of a tool whose body is `body`, which begins
    /// on line 3.
    fn in_test(body: &str) -> Vec<String> {
        tool(&format!("#[test]\nfn t() {{\n{body}}}\n"))
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development": "No test sleeps, reads the real
    // clock or depends on real thread timing." A wait whose limit only
    // turns a hang into a failure does none of these (phase plan E0, 6.7,
    // "watchdog"): with the marker on the line above it is no finding.
    #[test]
    fn a_marked_watchdog_is_no_finding() {
        assert_eq!(
            in_test("    r.recv_timeout(D);\n"),
            [os003(TOOL, 3, "recv_timeout")]
        );
        assert_eq!(
            in_test(&format!("    {MARK}\n    r.recv_timeout(D);\n")),
            NONE
        );
    }
    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development": "No test sleeps, reads the real
    // clock or depends on real thread timing." A marker says why the wait
    // is a watchdog; without a reason it is no marker.
    #[test]
    fn a_marker_without_a_reason_is_no_marker() {
        for marker in ["// os003: watchdog:", "// os003: watchdog:   "] {
            assert_eq!(
                in_test(&format!("    {marker}\n    r.recv_timeout(D);\n")),
                [os003(TOOL, 4, "recv_timeout")],
                "{marker:?}"
            );
        }
    }
    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development": "No test sleeps, reads the real
    // clock or depends on real thread timing." The marker is a line of its
    // own directly above: not after code on that line, and with no blank
    // line and no other code between.
    #[test]
    fn a_marker_that_is_not_the_line_directly_above_is_no_marker() {
        let wait = |line: usize| [os003(TOOL, line, "recv_timeout")];
        assert_eq!(
            in_test(&format!("    f(); {MARK}\n    r.recv_timeout(D);\n")),
            wait(4)
        );
    }
    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development": "No test sleeps, reads the real
    // clock or depends on real thread timing." The marker stands above the
    // statement that holds the wait, which may begin lines before the call
    // and after a `;`, a `{` or a `}`.
    #[test]
    fn a_marker_stands_above_the_statement_of_the_wait() {
        assert_eq!(
            in_test(&format!(
                "    f();\n    {MARK}\n    let v = result\n        .recv_timeout(D);\n"
            )),
            NONE
        );
        assert_eq!(
            in_test(&format!(
                "    if a {{ b }}\n    {MARK}\n    match pair\n        .wait_timeout(D)\n    {{\n        _ => {{}}\n    }}\n"
            )),
            NONE
        );
    }
    fn stale(line: usize) -> String {
        format!("OS003 {TOOL}:{line}: watchdog marker with nothing to mark")
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development": "No test sleeps, reads the real
    // clock or depends on real thread timing." A marker that excuses no
    // wait is a finding, so that none is left behind: above other code,
    // outside test code, with a blank line or a statement between, and
    // inside the statement.
    #[test]
    fn a_marker_with_nothing_to_mark_is_os003() {
        assert_eq!(in_test(&format!("    {MARK}\n    f();\n")), [stale(3)]);
        assert_eq!(tool(&format!("{MARK}\npub fn f() {{}}\n")), [stale(1)]);
        assert_eq!(
            tool(&format!(
                "pub fn f() {{\n    {MARK}\n    r.recv_timeout(D);\n}}\n"
            )),
            [stale(2)]
        );
        let wait = |line: usize| os003(TOOL, line, "recv_timeout");
        assert_eq!(
            in_test(&format!("    {MARK}\n\n    r.recv_timeout(D);\n")),
            [stale(3), wait(5)]
        );
        assert_eq!(
            in_test(&format!("    {MARK}\n    f();\n    r.recv_timeout(D);\n")),
            [stale(3), wait(5)]
        );
        assert_eq!(
            in_test(&format!(
                "    let v = result\n        {MARK}\n        .recv_timeout(D);\n"
            )),
            [stale(4), wait(5)]
        );
        // A marker that is used is none of these, and one excuses every
        // wait of the statements that begin on the line below it.
        assert_eq!(
            in_test(&format!(
                "    {MARK}\n    a.recv_timeout(D); b.recv_timeout(D);\n    {MARK}\n    c.wait_timeout(D);\n"
            )),
            NONE
        );
    }
    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development": "No test sleeps, reads the real
    // clock or depends on real thread timing." The marker excuses a wait
    // with a limit and nothing else: a sleep and a reading of the clock
    // under it are findings as before, and the marker has nothing to mark.
    #[test]
    fn a_marker_excuses_only_a_wait_with_a_limit() {
        for (call, name) in [
            ("std::thread::sleep(D);", "sleep"),
            ("let t = std::time::Instant::now();", "Instant"),
            ("let t = std::time::SystemTime::now();", "SystemTime"),
            ("let t = std::time::UNIX_EPOCH.elapsed();", "UNIX_EPOCH"),
        ] {
            assert_eq!(
                in_test(&format!("    {MARK}\n    {call}\n")),
                [stale(3), os003(TOOL, 4, name)],
                "{call}"
            );
        }
        for call in [
            "r.recv_timeout(D);",
            "c.wait_timeout(g, D);",
            "c.wait_timeout_while(g, D, f);",
            "std::thread::park_timeout(D);",
            "std::thread::park_timeout_ms(1);",
        ] {
            assert_eq!(in_test(&format!("    {call}\n")).len(), 1, "{call}");
            assert_eq!(
                in_test(&format!("    {MARK}\n    {call}\n")),
                NONE,
                "{call}"
            );
        }
    }
    // spec: none - the ruling on the watchdog exemption (phase plan E0,
    // 6.7, OS003): the run states how many markers it accepted, so that
    // the number stands in the output of the gate. A marker with nothing
    // to mark is not accepted; the count is over every file and crate.
    #[test]
    fn a_report_counts_the_watchdog_markers_it_accepted() {
        let count = |files: &[(&str, &str)]| report(&facts(files)).watchdogs;
        let one = format!("#[test]\nfn t() {{\n    {MARK}\n    r.recv_timeout(D);\n}}\n");
        let three = format!(
            "#[test]\nfn t() {{\n    {MARK}\n    a.recv_timeout(D); b.recv_timeout(D);\n    {MARK}\n    c.wait_timeout(D);\n    {MARK}\n    f();\n}}\n"
        );
        assert_eq!(
            count(&[("tools/a/Cargo.toml", ""), (TOOL, "pub fn f() {}\n")]),
            0
        );
        assert_eq!(count(&[("tools/a/Cargo.toml", ""), (TOOL, &one)]), 1);
        // Two of the three markers excuse a wait, one of them two waits.
        let files = [
            ("crates/b/Cargo.toml", ""),
            ("crates/b/src/lib.rs", "#![no_std]\n"),
            ("crates/b/tests/t.rs", one.as_str()),
            ("tools/a/Cargo.toml", ""),
            (TOOL, three.as_str()),
        ];
        let report = report(&facts(&files));
        assert_eq!(report.watchdogs, 3);
        assert_eq!(report.findings, check(&facts(&files)));
        assert_eq!(
            report
                .findings
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            [stale(7)]
        );
    }
    // spec: none - the ruling on the watchdog exemption (phase plan E0,
    // 6.7, OS003): "`cargo xtask lint-os` prints ... the count of watchdog
    // markers accepted (e.g. \"1 watchdog\")". The line is printed by every
    // run, with none as well.
    #[test]
    fn a_report_prints_the_count_of_watchdogs_as_one_line() {
        let report = |watchdogs| Report {
            watchdogs,
            findings: Vec::new(),
        };
        assert_eq!(report(1).lines(), ["1 watchdog"]);
        assert_eq!(report(0).lines(), ["0 watchdog"]);
        assert_eq!(report(12).lines(), ["12 watchdog"]);
    }
    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development": "No test sleeps, reads the real
    // clock or depends on real thread timing." Where the statement of a
    // marked wait begins: a `)` does not end a statement; the first token
    // may stand on a line of its own, be the first of the file, or be a
    // string of several lines, whose first line counts.
    #[test]
    fn the_statement_of_a_marked_wait_begins_at_its_first_token() {
        assert_eq!(
            in_test(&format!(
                "    {MARK}\n    let v = h(a)\n        .recv_timeout(D);\n"
            )),
            NONE
        );
        assert_eq!(
            in_test(&format!(
                "    {MARK}\n    result\n        .recv_timeout(D);\n"
            )),
            NONE
        );
        assert_eq!(
            in_test(&format!("    {MARK}\n    \"a\nb\".wait_timeout(D);\n")),
            NONE
        );
        let first = format!("{MARK}\nconst\nX: T = r.recv_timeout(D);\n");
        assert_eq!(
            lines(&[("tools/a/Cargo.toml", ""), ("tools/a/tests/t.rs", &first)]),
            NONE
        );
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development": "No test sleeps, reads the real
    // clock or depends on real thread timing." A marker excuses what would
    // be a finding: the definition of a function with the name of a wait
    // is none, so the marker above it has nothing to mark. A wait that the
    // file imports by name is one, and the marker excuses it. The epoch
    // under the name of a wait is still a reading of the clock.
    #[test]
    fn a_marker_excuses_only_what_would_be_a_finding() {
        assert_eq!(
            in_test(&format!("    {MARK}\n    fn recv_timeout() {{}}\n")),
            [stale(3)]
        );
        let imported = "use std::thread::park_timeout;\n#[test]\nfn t() {\n";
        assert_eq!(
            tool(&format!("{imported}    park_timeout(D);\n}}\n")),
            [os003(TOOL, 4, "park_timeout")]
        );
        assert_eq!(
            tool(&format!("{imported}    {MARK}\n    park_timeout(D);\n}}\n")),
            NONE
        );
        for name in ["park_timeout", "recv_timeout"] {
            let epoch = format!("use std::time::UNIX_EPOCH as {name};\n#[test]\nfn t() {{\n");
            assert_eq!(
                tool(&format!(
                    "{epoch}    {MARK}\n    let e = {name}.elapsed();\n}}\n"
                )),
                [stale(4), os003(TOOL, 5, name)]
            );
        }
    }

    /// The files each declaration of the file `path`, whose text is
    /// `text`, brings in, in order.
    fn reached(path: &str, text: &str) -> Vec<Vec<String>> {
        let source = Source {
            path,
            text,
            tokens: rustlex::tokens(text),
        };
        let marks = marks(text, &code_of(&source.tokens));
        reaches(&source, &marks, &BTreeSet::new())
            .iter()
            .map(Reach::files)
            .collect()
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: the files of a crate are those
    // its roots reach by `mod`, `#[path]` and `include!`; the first token of
    // a file may begin a declaration, `include_str!` brings in no Rust, and
    // `path =` names a file only inside an attribute.
    #[test]
    fn mod_and_include_reach_files_from_the_first_token_on() {
        assert_eq!(
            reached(
                "s/lib.rs",
                "mod a;\ninclude_str!(\"b.rs\");\ninclude!(\"c.rs\");\n"
            ),
            [
                vec!["s/a.rs".to_string(), "s/a/mod.rs".to_string()],
                vec!["s/c.rs".to_string()],
            ]
        );
        assert_eq!(
            reached(
                "s/lib.rs",
                "let path = \"x.rs\";\nlet y = \"y.rs\";\n#[path = \"p.rs\"]\nmod m;\n"
            ),
            [
                vec!["s/p.rs".to_string()],
                vec!["s/m.rs".to_string(), "s/m/mod.rs".to_string()],
            ]
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: OS001 accepts `into_raw` where
    // the crate defines `fn into_raw`, which may be the first tokens of a
    // file.
    #[test]
    fn fn_into_raw_is_found_at_the_start_of_a_file() {
        for (text, expected) in [("fn into_raw() {}\n", true), ("fn other() {}\n", false)] {
            let source = Source {
                path: "s/lib.rs",
                text,
                tokens: rustlex::tokens(text),
            };
            assert_eq!(defines_into_raw(&source), expected, "{text}");
        }
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8, as above: `#![no_std]` may follow other inner
    // attributes.
    #[test]
    fn no_std_may_follow_another_inner_attribute() {
        assert_eq!(
            engine("#![allow(unused)]\n#![no_std]\npub fn f() {}\n"),
            NONE
        );
    }

    // spec: none - the placeholders of a string are read as the compiler
    // reads the string (Rust Reference, "Tokens", "Character escapes"): a
    // `\` at the end of a line drops the line feed and the white space
    // after it.
    #[test]
    fn a_line_continuation_drops_the_white_space_after_it() {
        assert_eq!(unescaped("a\\\n   b"), "ab");
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development": "No test sleeps, reads the real
    // clock or depends on real thread timing." Only the clocks of
    // `std::time` and the waits of `std::thread` become bare names by
    // import: a glob of the one brings in none of the other, and another
    // name of `std` is none.
    #[test]
    fn imports_make_bare_only_the_names_of_their_own_module() {
        let test = |imported: &str, body: &str| {
            tool(&format!("{imported}\n#[test]\nfn t() {{\n{body}}}\n"))
        };
        assert_eq!(
            test("use std::thread::*;", "    let _ = Instant::now();\n"),
            NONE
        );
        assert_eq!(test("use std::time::*;", "    sleep(D);\n"), NONE);
        assert_eq!(
            test("use std::vec::Vec;", "    let v: Vec<u8> = Vec::new();\n"),
            NONE
        );
    }

    // spec: rules:tdd:6
    // CLAUDE.md, "Test-driven development", as above: a `use` declaration
    // ends with its `;`; a name directly after it is no part of it.
    #[test]
    fn a_name_directly_after_a_use_is_outside_it() {
        assert_eq!(
            in_test("    use std::thread::sleep;sleep(D);\n"),
            [os003(TOOL, 3, "sleep"), os003(TOOL, 3, "sleep")]
        );
    }

    // spec: rules:never-broken:9
    // CLAUDE.md, rule 8; phase plan E0, 6.7: `&raw mut` gives an address as
    // `&raw const` does; `raw mut` without the `&` before it is none.
    #[test]
    fn raw_mut_after_an_ampersand_is_os001() {
        assert_eq!(
            confined("pub fn f(mut x: u8) -> usize { (&raw mut x) as usize }\n"),
            os001(2, &format!("`&raw`: {ADDRESS}"))
        );
        assert_eq!(confined("pub fn f() { m!(x raw mut y) }\n"), NONE);
    }
}
