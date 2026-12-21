//! What a build of the rewritten copy says, and which mutants its errors
//! blame. Phase plan E0, 6.10, "The build loop": the build runs with
//! `--message-format=json`; each error is mapped by its primary span in
//! the copy to the innermost mutant text that contains it, else to the
//! innermost site, else to the function around it, else it is an error of
//! the environment.

use super::files;
use super::metadata::Package;
use super::schema::Rewrite;
use std::collections::{BTreeMap, BTreeSet};
use testkit::json::{self, Document, Node, Value};
use testkit::rustlex::{self, Span};

/// One error of the compiler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    /// The file of its primary span, relative to the workspace when it
    /// lies in it; empty when the error has no span.
    pub file: String,
    /// The bytes of its primary span in that file.
    pub span: Span,
    /// The message of the compiler.
    pub message: String,
}

/// A program the build made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Executable {
    /// The directory of its package, relative to the workspace (empty for
    /// a package at the root).
    pub package: String,
    /// The first kind of its target (`lib`, `bin`, `test`, ...).
    pub kind: String,
    /// The name of its target.
    pub target: String,
    /// The program, as cargo names it.
    pub path: String,
}

/// What one build said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The errors, in the order of the output.
    pub faults: Vec<Fault>,
    /// The roots, relative to the workspace, of the targets that were
    /// compiled.
    pub compiled: BTreeSet<String>,
    /// Whether cargo said the build succeeded.
    pub success: bool,
    /// The test programs (`profile.test`), in the order of the output.
    pub tests: Vec<Executable>,
    /// The programs of `bin` targets built as such, which integration
    /// tests find through `CARGO_BIN_EXE_<name>`.
    pub binaries: Vec<Executable>,
}

/// What the output `text` of `cargo build --message-format=json` in the
/// workspace `workspace` (an absolute path) says.
///
/// # Errors
///
/// A line that is not a JSON object with a `reason`, or output without
/// `build-finished`, which means cargo stopped before its end.
pub fn outcome(text: &[u8], workspace: &str) -> Result<Outcome, String> {
    let mut found = Outcome::default();
    let mut finished = false;
    for (number, line) in text.split(|&byte| byte == b'\n').enumerate() {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let fail = |what: &str| format!("cargo build, line {}: {what}", number + 1);
        let value = json::parse(line).map_err(|_| fail("not JSON"))?;
        let document = Document::strict(value).map_err(|_| fail("a name twice"))?;
        match string(document.get("reason")) {
            Some("compiler-message") => {
                let message = document.get("message");
                let level = string(message.and_then(|node| node.get("level")));
                if !level.is_some_and(|level| level.starts_with("error")) {
                    continue;
                }
                let text = string(message.and_then(|node| node.get("message"))).unwrap_or_default();
                let primary = message
                    .and_then(|node| node.get("spans"))
                    .and_then(|node| node.elements())
                    .and_then(|mut spans| {
                        spans.find(|span| {
                            matches!(
                                span.get("is_primary").map(|node| node.value()),
                                Some(Value::Bool(true))
                            )
                        })
                    });
                let (file, span) = primary
                    .map_or((String::new(), Span { start: 0, end: 0 }), |span| {
                        call_site(span, workspace)
                    });
                found.faults.push(Fault {
                    file,
                    span,
                    message: text.to_string(),
                });
            }
            Some("compiler-artifact") => {
                if let Some(path) =
                    string(document.get("target").and_then(|node| node.get("src_path")))
                {
                    found.compiled.insert(relative(path, workspace));
                }
                if let Some(program) = executable(&document, workspace) {
                    let test = matches!(
                        document
                            .get("profile")
                            .and_then(|node| node.get("test"))
                            .map(|node| node.value()),
                        Some(Value::Bool(true))
                    );
                    if test {
                        found.tests.push(program);
                    } else if program.kind == "bin" {
                        found.binaries.push(program);
                    }
                }
            }
            Some("build-finished") => {
                finished = true;
                found.success = matches!(
                    document.get("success").map(|node| node.value()),
                    Some(Value::Bool(true))
                );
            }
            Some(_) => {}
            None => return Err(fail("no `reason`")),
        }
    }
    if !finished {
        return Err("cargo build: the output ends before `build-finished`".to_string());
    }
    Ok(found)
}

/// The program of a `compiler-artifact` line, when it made one.
fn executable(document: &Document<'_>, workspace: &str) -> Option<Executable> {
    let target = document.get("target");
    let manifest = relative(string(document.get("manifest_path"))?, workspace);
    Some(Executable {
        package: files::folder(&manifest).to_string(),
        kind: string(
            target
                .and_then(|node| node.get("kind"))
                .and_then(|node| node.elements())?
                .next(),
        )?
        .to_string(),
        target: string(target.and_then(|node| node.get("name")))?.to_string(),
        path: string(document.get("executable"))?.to_string(),
    })
}

/// The place of `span` in the code of the workspace: an error inside a
/// macro is reported at the macro, so the expansion is followed out to
/// the outermost call that lies in the workspace.
fn call_site(span: Node<'_, '_>, workspace: &str) -> (String, Span) {
    let place = |node: Node<'_, '_>| {
        let number = |name: &str| match node.get(name).map(|node| node.value()) {
            Some(Value::Number(json::Number::Int(value))) => usize::try_from(*value).ok(),
            _ => None,
        };
        let file = string(node.get("file_name")).map(|file| relative(file, workspace))?;
        Some((
            file,
            Span {
                start: number("byte_start")?,
                end: number("byte_end")?,
            },
        ))
    };
    let mut best = place(span).unwrap_or((String::new(), Span { start: 0, end: 0 }));
    let mut at = span;
    while let Some(outer) = at
        .get("expansion")
        .and_then(|expansion| expansion.get("span"))
    {
        if let Some(found) = place(outer).filter(|(file, _)| inside(file)) {
            best = found;
        }
        at = outer;
    }
    best
}

/// `path` relative to `workspace` when it lies in it, else as it is.
fn relative(path: &str, workspace: &str) -> String {
    path.strip_prefix(workspace)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(path)
        .to_string()
}

/// Whether the path, made relative by [`relative`], lies in the workspace.
fn inside(path: &str) -> bool {
    !path.starts_with('/') && !path.starts_with('<') && !path.contains(':')
}

/// The text of a string value.
fn string<'d>(node: Option<Node<'d, '_>>) -> Option<&'d str> {
    match node?.value() {
        Value::String(text) => Some(text),
        _ => None,
    }
}

/// What an error blames (plan 6.10, "The build loop").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// The innermost mutant whose own text contains the error: unviable.
    Own(u32),
    /// The mutants of the innermost site that contains the error.
    Site(Vec<u32>),
    /// The mutants of the innermost function that contains the error, to
    /// be searched by bisection.
    Function(Vec<u32>),
    /// Nothing of the copy: an error of the environment.
    Outside,
}

/// What the error at `span` of the copy `copy` blames.
pub fn cause(copy: &Rewrite, span: Span) -> Cause {
    let holds = |outer: Span| outer.start <= span.start && span.end <= outer.end;
    let innermost = |spans: &mut dyn Iterator<Item = Span>| {
        spans
            .filter(|outer| holds(*outer))
            .min_by_key(|outer| outer.end - outer.start)
    };
    let mutants = &copy.mutants;
    if let Some(local) = mutants
        .iter()
        .filter_map(|mutant| Some((mutant.local, mutant.text?)))
        .filter(|(_, text)| holds(*text))
        .min_by_key(|(_, text)| text.end - text.start)
        .map(|(local, _)| local)
    {
        return Cause::Own(local);
    }
    if let Some(site) = innermost(&mut mutants.iter().map(|mutant| mutant.site)) {
        return Cause::Site(
            mutants
                .iter()
                .filter(|mutant| mutant.site == site)
                .map(|mutant| mutant.local)
                .collect(),
        );
    }
    let functions = rustlex::items(&copy.text)
        .map(|items| {
            items
                .functions
                .iter()
                .map(|function| function.span)
                .collect::<Vec<Span>>()
        })
        .unwrap_or_default();
    if let Some(function) = innermost(&mut functions.into_iter()) {
        let within: Vec<u32> = mutants
            .iter()
            .filter(|mutant| function.start <= mutant.site.start && mutant.site.end <= function.end)
            .map(|mutant| mutant.local)
            .collect();
        if !within.is_empty() {
            return Cause::Function(within);
        }
    }
    Cause::Outside
}

/// The most rounds of the build loop (plan 6.10, "The build loop"): a
/// backstop, since a round without progress already stops the loop (as
/// built in A19a sub-step 3b, (9)).
const ROUNDS: u32 = 128;

/// The packages a focused round builds (plan 6.10, as built in A19a
/// sub-step 3b, (3)): by name, each package with a target whose root
/// reaches one of `files` (`roots` gives the roots by file). Empty, the
/// whole workspace is built.
pub fn focus(
    files: &BTreeSet<String>,
    roots: &BTreeMap<String, Vec<String>>,
    packages: &[Package],
) -> Vec<String> {
    let reached: BTreeSet<&String> = files
        .iter()
        .filter_map(|file| roots.get(file))
        .flatten()
        .collect();
    let mut names: Vec<String> = packages
        .iter()
        .filter(|package| {
            package
                .targets
                .iter()
                .any(|target| reached.contains(&target.path))
        })
        .map(|package| package.name.clone())
        .collect();
    names.sort_unstable();
    names
}

/// The search of one function's mutants for the one that breaks it
/// (plan 6.10, "The build loop": bisection).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Search {
    /// The file of the function.
    file: String,
    /// Every mutant of the function when the search began and not
    /// removed since: those not active are written back.
    all: Vec<u32>,
    /// The mutants among which the culprit lies.
    candidates: Vec<u32>,
    /// Whether the second half of the candidates is active, the first
    /// having built without the error.
    second: bool,
}

impl Search {
    /// The mutants active in this round.
    fn active(&self) -> &[u32] {
        let (first, second) = self.candidates.split_at(self.candidates.len() / 2);
        if self.second { second } else { first }
    }
}

/// How the build loop found that a mutant does not build (plan 6.10,
/// "The build loop": counted `unviable`, and also `searched` or `site`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Removal {
    /// An error lay in its own text.
    Text,
    /// A search of its function found it, alone or with the other half.
    Search,
    /// An error lay in its site outside every own text.
    Site,
}

/// The state of the build loop.
#[derive(Debug, Clone, Default)]
pub struct Loop {
    /// The mutants found unviable by their own text, by file.
    pub unviable: Vec<(String, u32)>,
    /// The number of mutants removed with their site.
    pub site: usize,
    /// The number of mutants removed by a search.
    pub searched: usize,
    /// The mutants a search narrowed to alone, by file.
    pub culprits: Vec<(String, u32)>,
    /// The mutants removed for good, by file.
    removed: BTreeMap<String, BTreeSet<u32>>,
    /// How each mutant removed for good was found, by file and number.
    how: BTreeMap<(String, u32), Removal>,
    searches: Vec<Search>,
    rounds: u32,
}

impl Loop {
    /// The mutants to write back in the next build, by file: those
    /// removed and those a search leaves inactive.
    pub fn written_back(&self) -> BTreeMap<String, BTreeSet<u32>> {
        let mut back = self.removed.clone();
        for search in &self.searches {
            let active = search.active();
            back.entry(search.file.clone())
                .or_default()
                .extend(search.all.iter().filter(|local| !active.contains(local)));
        }
        // mutant-equivalent: (delete) no set is empty here: a file is in
        // `removed` only with a removal the cache keeps or a site, and an
        // open search has two candidates or more, so one is not active.
        back.retain(|_, locals| !locals.is_empty());
        back
    }

    /// How each mutant removed for good was found, by file and number.
    pub fn removals(&self) -> &BTreeMap<(String, u32), Removal> {
        &self.how
    }

    /// The files of the searches still open.
    pub fn searching(&self) -> BTreeSet<String> {
        self.searches
            .iter()
            .map(|search| search.file.clone())
            .collect()
    }

    /// Removes the one mutant a search narrowed to, `local` of `file`.
    fn found_alone(&mut self, file: &str, local: u32) {
        if self.remove(file, &[local], Removal::Search) > 0 {
            self.culprits.push((file.to_string(), local));
            self.searched += 1;
        }
    }

    /// Writes the mutants of `file` removed at site level in again.
    fn put_back_sites(&mut self, file: &str) {
        let sites: Vec<u32> = self
            .how
            .iter()
            .filter(|((other, _), how)| other == file && **how == Removal::Site)
            .map(|((_, local), _)| *local)
            .collect();
        if let Some(removed) = self.removed.get_mut(file) {
            removed.retain(|local| !sites.contains(local));
        }
        self.how
            .retain(|(other, local), _| other != file || !sites.contains(local));
        self.site = self.site.saturating_sub(sites.len());
    }

    /// Removes `locals` of `file` for good, found `how`; gives how many
    /// were not removed before (an error is reported once per compilation
    /// of its crate, and `--tests` compiles a library twice).
    fn remove(&mut self, file: &str, locals: &[u32], how: Removal) -> usize {
        let removed = self.removed.entry(file.to_string()).or_default();
        let mut new = 0;
        for &local in locals {
            if removed.insert(local) {
                self.how.insert((file.to_string(), local), how);
                new += 1;
            }
        }
        for search in &mut self.searches {
            if search.file == file {
                // mutant-equivalent: (delete) a local removed for good is
                // written back anyway, and no later copy has it, so no
                // later error names it.
                search.all.retain(|local| !locals.contains(local));
                search.candidates.retain(|local| !locals.contains(local));
            }
        }
        new
    }

    /// Takes in the build of a round: `outcome`, made of the copies
    /// `copies` (by path; the copies of [`Loop::written_back`]), whose
    /// files the roots `roots` (by path) reach. Gives whether the loop is
    /// done: the build succeeded with no search left and nothing written
    /// back that it did not have.
    ///
    /// # Errors
    ///
    /// An error outside every mutant, naming its file, line and message;
    /// a build that fails without an error; and a loop that has used its
    /// [`ROUNDS`].
    pub fn round(
        &mut self,
        outcome: &Outcome,
        copies: &BTreeMap<String, Rewrite>,
        roots: &BTreeMap<String, Vec<String>>,
    ) -> Result<bool, String> {
        self.rounds += 1;
        let before = self.written_back();
        let state = (self.removed.clone(), self.searches.clone());
        let how_before = self.how.clone();
        if outcome.faults.is_empty() && !outcome.success {
            return Err("the build fails without an error message".to_string());
        }
        let mut seen = vec![false; self.searches.len()];
        let mut found: Vec<(String, Vec<u32>)> = Vec::new();
        let mut sites: Vec<(String, Vec<u32>)> = Vec::new();
        for fault in &outcome.faults {
            let outside = |line: String| {
                format!(
                    "the build fails outside every mutant: {}{line}: {}",
                    fault.file, fault.message
                )
            };
            let Some(copy) = copies.get(&fault.file) else {
                return Err(outside(format!(" at byte {}", fault.span.start)));
            };
            match cause(copy, fault.span) {
                Cause::Own(local) => {
                    if self.remove(&fault.file, &[local], Removal::Text) > 0 {
                        self.unviable.push((fault.file.clone(), local));
                    }
                }
                Cause::Site(locals) => sites.push((fault.file.clone(), locals)),
                Cause::Function(within) => {
                    let searching = self.searches.iter().position(|search| {
                        search.file == fault.file
                            && within.iter().any(|local| search.all.contains(local))
                    });
                    match searching {
                        Some(index) => {
                            if let Some(flag) = seen.get_mut(index) {
                                *flag = true;
                            }
                        }
                        None => {
                            if !found.contains(&(fault.file.clone(), within.clone())) {
                                found.push((fault.file.clone(), within));
                            }
                        }
                    }
                }
                Cause::Outside => {
                    let line = copy
                        .text
                        .get(..fault.span.start)
                        .map_or(0, |before| before.matches('\n').count())
                        + 1;
                    return Err(outside(format!(":{line}")));
                }
            }
        }
        // An error in a site of a function that a search covers, or that
        // one starts in this round, is evidence for that search: the
        // culprit may break code around it as well, and a removal here
        // would happen only while the cache of unviable mutants is cold
        // (plan 6.10, as changed in step A20).
        for (file, locals) in sites {
            let covers = |all: &[u32]| locals.iter().any(|local| all.contains(local));
            let searching = self
                .searches
                .iter()
                .position(|search| search.file == file && covers(&search.all));
            if let Some(index) = searching {
                if let Some(flag) = seen.get_mut(index) {
                    *flag = true;
                }
            } else if !found
                .iter()
                .any(|(other, within)| *other == file && covers(within))
            {
                self.site += self.remove(&file, &locals, Removal::Site);
            }
        }
        let reached = |file: &str| {
            roots
                .get(file)
                .is_some_and(|list| list.iter().all(|root| outcome.compiled.contains(root)))
        };
        let mut done = Vec::new();
        let mut together = Vec::new();
        for (index, search) in self.searches.iter_mut().enumerate() {
            let active = search.active().to_vec();
            if seen.get(index).copied().unwrap_or(false) {
                search.candidates = active;
                search.second = false;
            } else if reached(&search.file) {
                if search.second {
                    // Both halves together: none of them alone.
                    together.push((search.file.clone(), search.candidates.clone()));
                    search.candidates.clear();
                } else {
                    search.second = true;
                }
            }
            if let [local] = search.candidates[..] {
                done.push((search.file.clone(), local));
                search.candidates.clear();
            }
        }
        self.searches.retain(|search| !search.candidates.is_empty());
        for (file, locals) in together {
            self.searched += self.remove(&file, &locals, Removal::Search);
        }
        for (file, local) in done {
            self.found_alone(&file, local);
        }
        for (file, within) in found {
            if let [local] = within[..] {
                self.found_alone(&file, local);
            } else {
                self.searches.push(Search {
                    file,
                    all: within.clone(),
                    candidates: within,
                    second: false,
                });
            }
        }
        // A site's error may have been that of a mutant the cache keeps (a
        // moved value is reported at its first use only, which may lie in
        // a site); a warm run skips that mutant at once and never sees the
        // site fail, so the site is built again (plan 6.10, as changed in
        // step A20).
        let cached: BTreeSet<String> = self
            .how
            .iter()
            .filter(|(key, how)| **how != Removal::Site && !how_before.contains_key(*key))
            .map(|((file, _), _)| file.clone())
            .collect();
        for file in &cached {
            self.put_back_sites(file);
        }
        // The build that succeeded must be that of the final copies.
        if outcome.success && self.searches.is_empty() && self.written_back() == before {
            return Ok(true);
        }
        let searched = || {
            let open: Vec<String> = self
                .searches
                .iter()
                .map(|search| format!("{} {:?}", search.file, search.candidates))
                .collect();
            open.join(", ")
        };
        if (&self.removed, &self.searches) == (&state.0, &state.1) {
            return Err(format!(
                "a round of the build loop changed nothing; searched: {}",
                searched()
            ));
        }
        if self.rounds >= ROUNDS {
            return Err(format!(
                "the build still fails after {ROUNDS} rounds; searched: {}",
                searched()
            ));
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutants::exclude::Exclusions;
    use crate::mutants::schema::{self, Crate};
    use std::collections::BTreeMap;

    /// A compiler message of `level` with one primary span, inside the
    /// macro call `call` when one is given.
    fn message(
        level: &str,
        file: &str,
        at: (usize, usize),
        call: Option<(&str, usize, usize)>,
    ) -> String {
        let expansion = call.map_or("null".to_string(), |(file, start, end)| {
            format!(
                r#"{{"span":{{"file_name":"{file}","byte_start":{start},"byte_end":{end},"is_primary":false,"expansion":null}},"macro_decl_name":"twice!","def_site_span":null}}"#
            )
        });
        format!(
            r#"{{"reason":"compiler-message","package_id":"p","manifest_path":"/w/Cargo.toml","target":{{"kind":["lib"],"src_path":"/w/src/lib.rs"}},"message":{{"rendered":"r","$message_type":"diagnostic","children":[],"level":"{level}","message":"m {level}","spans":[{{"file_name":"{file}","byte_start":{},"byte_end":{},"is_primary":false,"expansion":null}},{{"file_name":"{file}","byte_start":{},"byte_end":{},"is_primary":true,"expansion":{expansion}}}],"code":null}}}}"#,
            at.0 + 100,
            at.1 + 100,
            at.0,
            at.1
        )
    }

    const FINISHED: &str = r#"{"reason":"build-finished","success":false}"#;

    fn fault(file: &str, start: usize, end: usize, message: &str) -> Fault {
        Fault {
            file: file.to_string(),
            span: Span { start, end },
            message: message.to_string(),
        }
    }

    // spec: none - phase plan E0, 6.10, "The build loop": the build runs
    // with `--message-format=json` and each error is mapped by its primary
    // span; warnings and notes are not errors (the build has
    // `--cap-lints=warn`). The shape of the messages is that of cargo
    // 1.100.1's output, captured on a crate with two errors.
    #[test]
    fn the_errors_of_a_build_are_read_by_their_primary_span() {
        let text = [
            message("warning", "src/lib.rs", (74, 75), None),
            message("error", "src/lib.rs", (85, 86), None),
            message("failure-note", "src/lib.rs", (1, 2), None),
            r#"{"reason":"compiler-artifact","target":{"kind":["lib"],"src_path":"/w/crates/a/src/lib.rs"},"fresh":false}"#.to_string(),
            FINISHED.to_string(),
            String::new(),
        ]
        .join("\n");
        assert_eq!(
            outcome(text.as_bytes(), "/w"),
            Ok(Outcome {
                faults: vec![fault("src/lib.rs", 85, 86, "m error")],
                compiled: ["crates/a/src/lib.rs".to_string()].into(),
                success: false,
                ..Outcome::default()
            })
        );
        let done = r#"{"reason":"build-finished","success":true}"#;
        assert!(outcome(done.as_bytes(), "/w").unwrap().success);
    }

    // spec: none - phase plan E0, 6.10, "Tests and `mutants-tests.tsv`"
    // and "The environment of a test": each test program of the build is
    // asked for its tests, and an integration test finds the programs of
    // its package as `CARGO_BIN_EXE_<name>`. The lines are those of cargo
    // 1.100.1's `build --tests --message-format=json`, captured on a crate
    // with a lib, a bin and an integration test, shortened.
    #[test]
    fn the_programs_of_a_build_are_its_tests_and_binaries() {
        let artifact = |kind: &str, name: &str, test: bool, executable: &str| {
            format!(
                r#"{{"reason":"compiler-artifact","package_id":"path+file:///w/crates/p#p@1.2.3","manifest_path":"/w/crates/p/Cargo.toml","target":{{"kind":["{kind}"],"crate_types":["lib"],"name":"{name}","src_path":"/w/crates/p/src/lib.rs","test":true}},"profile":{{"opt_level":"0","test":{test}}},"filenames":[],"executable":{executable},"fresh":true}}"#
            )
        };
        let text = [
            artifact("lib", "p", false, "null"),
            artifact("bin", "p-bin", false, r#""/w/target/debug/p-bin""#),
            artifact("bin", "p-bin", true, r#""/w/target/debug/build/p/1/out/p_bin-1""#),
            artifact("test", "show", true, r#""/w/target/debug/build/p/2/out/show-2""#),
            artifact("lib", "p", true, r#""/w/target/debug/build/p/3/out/p-3""#),
            r#"{"reason":"compiler-artifact","manifest_path":"/w/Cargo.toml","target":{"kind":["lib"],"name":"r","src_path":"/w/src/lib.rs"},"profile":{"test":true},"executable":"/w/target/r-4"}"#.to_string(),
            r#"{"reason":"build-finished","success":true}"#.to_string(),
        ]
        .join("\n");
        let program = |package: &str, kind: &str, target: &str, path: &str| Executable {
            package: package.to_string(),
            kind: kind.to_string(),
            target: target.to_string(),
            path: path.to_string(),
        };
        let found = outcome(text.as_bytes(), "/w").unwrap();
        assert_eq!(
            found.tests,
            [
                program(
                    "crates/p",
                    "bin",
                    "p-bin",
                    "/w/target/debug/build/p/1/out/p_bin-1"
                ),
                program(
                    "crates/p",
                    "test",
                    "show",
                    "/w/target/debug/build/p/2/out/show-2"
                ),
                program("crates/p", "lib", "p", "/w/target/debug/build/p/3/out/p-3"),
                program("", "lib", "r", "/w/target/r-4"),
            ]
        );
        assert_eq!(
            found.binaries,
            [program("crates/p", "bin", "p-bin", "/w/target/debug/p-bin")]
        );
    }

    // spec: none - phase plan E0, 6.10, "The build loop": an error inside
    // a macro is reported at the macro's definition; the code it blames
    // is the call in the workspace, and a path outside the workspace stays
    // absolute so that it maps to no copy.
    #[test]
    fn an_error_in_a_macro_is_placed_at_its_call() {
        let text = format!(
            "{}\n{FINISHED}",
            message(
                "error",
                "src/lib.rs",
                (39, 40),
                Some(("/w/src/m.rs", 131, 145))
            )
        );
        assert_eq!(
            outcome(text.as_bytes(), "/w").unwrap().faults,
            [fault("src/m.rs", 131, 145, "m error")]
        );
        // A call outside the workspace (the standard library's macros)
        // leaves the place where it was.
        let text = format!(
            "{}\n{FINISHED}",
            message(
                "error",
                "/w/src/a.rs",
                (9, 12),
                Some(("/rustlib/src/macros.rs", 1, 2))
            )
        );
        assert_eq!(
            outcome(text.as_bytes(), "/w").unwrap().faults,
            [fault("src/a.rs", 9, 12, "m error")]
        );
        let text = format!(
            "{}\n{FINISHED}",
            message("error", "/elsewhere/x.rs", (9, 12), None)
        );
        assert_eq!(
            outcome(text.as_bytes(), "/w").unwrap().faults[0].file,
            "/elsewhere/x.rs"
        );
    }

    // spec: none - phase plan E0, 6.10, "The build loop": an error
    // without a span (a linker error, a missing crate) names no code, so
    // it lies outside any function and stops the run.
    #[test]
    fn an_error_without_a_span_names_no_file() {
        let text = format!(
            "{}\n{FINISHED}",
            r#"{"reason":"compiler-message","message":{"level":"error","message":"linking failed","spans":[]}}"#
        );
        assert_eq!(
            outcome(text.as_bytes(), "/w").unwrap().faults,
            [fault("", 0, 0, "linking failed")]
        );
    }

    // spec: none - phase plan E0, 6.10: output the loop cannot read is an
    // error of the environment, never a build without errors.
    #[test]
    fn output_that_cannot_be_read_is_an_error() {
        assert_eq!(
            outcome(b"warning: something", "/w"),
            Err("cargo build, line 1: not JSON".to_string())
        );
        assert_eq!(
            outcome(b"{\"success\":true}", "/w"),
            Err("cargo build, line 1: no `reason`".to_string())
        );
        let cut = message("error", "src/lib.rs", (1, 2), None);
        assert_eq!(
            outcome(cut.as_bytes(), "/w"),
            Err("cargo build: the output ends before `build-finished`".to_string())
        );
    }

    // spec: none - phase plan E0, 6.10, "The build loop": "the innermost
    // mutant `text` span containing it -> that mutant ...; else the
    // innermost `site` span -> all of the site's mutants ...; else, an
    // error inside a function -> bisection of that function's mutants;
    // else ... an environment error".
    #[test]
    fn an_error_blames_the_innermost_text_then_site_then_function() {
        let source = "struct Flag(bool);\nfn f(a: u32, b: u32) -> Flag { Flag(a < b) }\n";
        let copy = schema::rewrite(source, &Crate::default(), &Exclusions::default()).unwrap();
        let at = |needle: &str| {
            let start = copy.text.find(needle).unwrap();
            Span {
                start,
                end: start + needle.len(),
            }
        };
        assert_eq!(cause(&copy, at("(a) > (b)")), Cause::Own(1));
        assert_eq!(cause(&copy, at("(a) == (b)")), Cause::Own(2));
        assert_eq!(
            cause(&copy, at("else { a < b }")),
            Cause::Site(vec![0, 1, 2])
        );
        assert_eq!(cause(&copy, at("Flag((")), Cause::Function(vec![0, 1, 2]));
        assert_eq!(cause(&copy, at("struct Flag")), Cause::Outside);
        // A function without mutants has nothing to search.
        let plain = schema::rewrite(
            "fn g() -> Flag { Flag(h()) }\n",
            &Crate::default(),
            &Exclusions::default(),
        )
        .unwrap();
        assert!(plain.mutants.is_empty());
        assert_eq!(cause(&plain, at_in(&plain.text, "h()")), Cause::Outside);
        // A deleted statement adds no text of its own, so no error is its
        // own, not even one at the first byte of the copy.
        let deleted =
            schema::rewrite("fn g() { h(); }", &Crate::default(), &Exclusions::default()).unwrap();
        assert_eq!(
            cause(&deleted, Span { start: 0, end: 0 }),
            Cause::Function(vec![0, 1])
        );
    }

    const LIB: &str = "src/lib.rs";
    const SOURCE: &str = "struct Flag(bool);\nfn f(a: u32, b: u32) -> Flag { Flag(a < b) }\n\
                          fn g(c: u32, d: u32) -> Flag { Flag(c > d) }\n";
    /// An error in the own text of a mutant of `g`: it keeps the crate
    /// from compiling while `f` is searched.
    const IN_G: &str = "(c) == (d)";

    /// The copies of the round of `state`.
    fn copies(state: &Loop) -> BTreeMap<String, Rewrite> {
        let none = BTreeSet::new();
        let removed = state.written_back();
        let copy = schema::rewrite_without(
            SOURCE,
            &Crate::default(),
            &Exclusions::default(),
            removed.get(LIB).unwrap_or(&none),
        )
        .unwrap();
        [(LIB.to_string(), copy)].into()
    }

    fn roots() -> BTreeMap<String, Vec<String>> {
        [(LIB.to_string(), vec![LIB.to_string()])].into()
    }

    /// A round of `state` whose build reports an error at the first
    /// `needle` of the copy, or none; with the root compiled or not.
    fn round(state: &mut Loop, needle: Option<&str>, compiled: bool) -> Result<bool, String> {
        let copies = copies(state);
        let faults: Vec<Fault> = needle
            .map(|needle| Fault {
                file: LIB.to_string(),
                span: at_in(&copies[LIB].text, needle),
                message: "e".to_string(),
            })
            .into_iter()
            .collect();
        let outcome = Outcome {
            success: faults.is_empty() && compiled,
            faults,
            compiled: if compiled {
                [LIB.to_string()].into()
            } else {
                BTreeSet::new()
            },
            ..Outcome::default()
        };
        state.round(&outcome, &copies, &roots())
    }

    /// The mutants of `f` (0, 1 and 2) written back.
    fn back(state: &Loop) -> Vec<u32> {
        state
            .written_back()
            .get(LIB)
            .map(|locals| locals.iter().copied().filter(|local| *local < 3).collect())
            .unwrap_or_default()
    }

    // spec: none - phase plan E0, 6.10, "The build loop": an error in a
    // mutant's own text removes that mutant, "counted `unviable`", and the
    // loop builds again until the build succeeds.
    #[test]
    fn an_error_in_a_mutants_text_removes_it() {
        let mut state = Loop::default();
        assert_eq!(round(&mut state, Some("(a) > (b)"), false), Ok(false));
        assert_eq!(back(&state), [1]);
        assert_eq!(state.unviable, [(LIB.to_string(), 1)]);
        assert_eq!((state.site, state.searched), (0, 0));
        assert_eq!(removals(&state), [(1, Removal::Text)]);
        assert_eq!(round(&mut state, None, true), Ok(true));
    }

    // spec: none - phase plan E0, 6.10, "The build loop": with `--tests`
    // cargo compiles a library twice, for its dependants and as its own
    // unit tests, and reports each error once per compilation; a mutant is
    // counted once however often its error is reported. (Two rounds since
    // step A20: a removal by own text puts back the sites of its file.)
    #[test]
    fn an_error_reported_twice_counts_once() {
        let mut state = Loop::default();
        let twice = |state: &mut Loop, needle: &str| {
            let copies = copies(state);
            let fault = Fault {
                file: LIB.to_string(),
                span: at_in(&copies[LIB].text, needle),
                message: "e".to_string(),
            };
            let outcome = Outcome {
                faults: vec![fault.clone(), fault],
                compiled: BTreeSet::new(),
                success: false,
                ..Outcome::default()
            };
            state.round(&outcome, &copies, &roots())
        };
        assert_eq!(twice(&mut state, "(a) > (b)"), Ok(false));
        assert_eq!(state.unviable, [(LIB.to_string(), 1)]);
        assert_eq!(twice(&mut state, "else { c > d }"), Ok(false));
        assert_eq!(state.site, 3);
    }

    // spec: none - phase plan E0, 6.10, "The build loop": an error in a
    // site outside any own text removes all of the site's mutants,
    // "counted `site`, not cached".
    #[test]
    fn an_error_in_a_site_removes_the_site() {
        let mut state = Loop::default();
        assert_eq!(round(&mut state, Some("else { a < b }"), false), Ok(false));
        assert_eq!(back(&state), [0, 1, 2]);
        assert!(state.unviable.is_empty());
        assert_eq!((state.site, state.searched), (3, 0));
        assert_eq!(
            removals(&state),
            [(0, Removal::Site), (1, Removal::Site), (2, Removal::Site)]
        );
    }

    // spec: none - phase plan E0, 6.10, "The build loop": an error in a
    // function outside every site is found by bisection of the function's
    // mutants ("counted `searched`, not cached"); a half is cleared only
    // by a build that reached the code.
    #[test]
    fn an_error_in_a_function_is_found_by_bisection() {
        let mut state = Loop::default();
        let body = Some("Flag((");
        assert_eq!(state.searching(), BTreeSet::new());
        assert_eq!(round(&mut state, body, false), Ok(false));
        assert_eq!(state.searching(), [LIB.to_string()].into());
        // The first half [0] alone.
        assert_eq!(back(&state), [1, 2]);
        assert_eq!(round(&mut state, None, true), Ok(false));
        // It built without the error, so the second half [1, 2].
        assert_eq!(back(&state), [0]);
        assert_eq!(round(&mut state, body, false), Ok(false));
        assert_eq!(back(&state), [0, 2]);
        // Without the error, but the root was not compiled for an error
        // in `g`: nothing learnt about `f`.
        assert_eq!(round(&mut state, Some(IN_G), false), Ok(false));
        assert_eq!(back(&state), [0, 2]);
        assert_eq!(round(&mut state, None, true), Ok(false));
        assert_eq!(back(&state), [0, 1]);
        assert_eq!(round(&mut state, body, false), Ok(false));
        // [2] is the one: it alone stays written back.
        assert_eq!(back(&state), [2]);
        assert_eq!((state.site, state.searched), (0, 1));
        assert_eq!(state.unviable.len(), 1);
        // Found alone: it broke the build by itself.
        assert_eq!(state.culprits, [(LIB.to_string(), 2)]);
        assert_eq!(removals(&state).get(..1), Some(&[(2, Removal::Search)][..]));
        assert_eq!(state.searching(), BTreeSet::new());
        assert_eq!(round(&mut state, None, true), Ok(true));
    }

    // spec: none - phase plan E0, 6.10, "The build loop", as changed in
    // step A20: a removal that the cache keeps (own text, or a search
    // narrowed to one) puts back the mutants of its file removed at site
    // level before, since the error in the site may have been its own
    // (a moved value is reported at its first use only); a warm run skips
    // that mutant at once and never sees the site fail. A site that fails
    // by itself fails again and is removed again.
    #[test]
    fn a_cached_removal_puts_back_the_sites_of_its_file() {
        let mut state = Loop::default();
        assert_eq!(round(&mut state, Some("else { a < b }"), false), Ok(false));
        assert_eq!(state.site, 3);
        assert_eq!(round(&mut state, Some(IN_G), false), Ok(false));
        assert_eq!(back(&state), Vec::<u32>::new());
        assert_eq!(state.site, 0);
        assert_eq!(removals(&state), [(5, Removal::Text)]);
        // The site fails by itself: it is removed again, for good.
        assert_eq!(round(&mut state, Some("else { a < b }"), false), Ok(false));
        assert_eq!(back(&state), [0, 1, 2]);
        assert_eq!(state.site, 3);
        assert_eq!(round(&mut state, None, true), Ok(true));
    }

    // spec: none - phase plan E0, 6.10, "The build loop", as changed in
    // step A20: a search that narrows to one mutant puts back the sites of
    // its file as well.
    #[test]
    fn a_search_that_finds_a_mutant_puts_back_the_sites_of_its_file() {
        let mut state = Loop::default();
        assert_eq!(round(&mut state, Some("else { c > d }"), false), Ok(false));
        assert_eq!(state.site, 3);
        let body = Some("Flag((");
        assert_eq!(round(&mut state, body, false), Ok(false));
        assert_eq!(state.site, 3);
        // The first half [0] alone, and the error stays: [0] is the one.
        assert_eq!(round(&mut state, body, false), Ok(false));
        assert_eq!(state.culprits, [(LIB.to_string(), 0)]);
        assert_eq!(state.site, 0);
        assert_eq!(removals(&state), [(0, Removal::Search)]);
        assert_eq!(round(&mut state, None, true), Ok(true));
    }

    // spec: none - phase plan E0, 6.10, "The build loop", as changed in
    // step A20: an error in a site of a function that a search covers, or
    // that one starts in the same round, is evidence for that search and
    // removes nothing by itself. Otherwise the culprit's second error
    // removes a viable site, and does so only when the cache of unviable
    // mutants is cold.
    #[test]
    fn an_error_in_a_site_of_a_searched_function_joins_the_search() {
        let mut state = Loop::default();
        let copies = copies(&state);
        let fault = |needle: &str| Fault {
            file: LIB.to_string(),
            span: at_in(&copies[LIB].text, needle),
            message: "e".to_string(),
        };
        let outcome = Outcome {
            faults: vec![fault("Flag(("), fault("else { a < b }")],
            compiled: BTreeSet::new(),
            success: false,
            ..Outcome::default()
        };
        assert_eq!(state.round(&outcome, &copies, &roots()), Ok(false));
        assert_eq!(state.site, 0);
        assert_eq!(state.searching(), [LIB.to_string()].into());
        // The first half [0] alone, and the error shows only in the site.
        assert_eq!(back(&state), [1, 2]);
        assert_eq!(round(&mut state, Some("else { a < b }"), false), Ok(false));
        assert_eq!((state.site, state.searched), (0, 1));
        assert_eq!(state.culprits, [(LIB.to_string(), 0)]);
        assert_eq!(removals(&state), [(0, Removal::Search)]);
        assert_eq!(round(&mut state, None, true), Ok(true));
    }

    // spec: none - phase plan E0, 6.10, "The build loop": "If the error
    // goes away only with both halves written back, remove every mutant
    // still in the searched set."
    #[test]
    fn an_error_of_two_halves_together_removes_both() {
        let mut state = Loop::default();
        assert_eq!(round(&mut state, Some("Flag(("), false), Ok(false));
        assert_eq!(round(&mut state, None, true), Ok(false));
        // The second half built without the error as well; the copies
        // change, so one more build decides.
        assert_eq!(round(&mut state, None, true), Ok(false));
        assert_eq!(back(&state), [0, 1, 2]);
        assert_eq!(state.searching(), BTreeSet::new());
        assert_eq!(state.searched, 3);
        assert_eq!(
            removals(&state),
            [
                (0, Removal::Search),
                (1, Removal::Search),
                (2, Removal::Search)
            ]
        );
        assert!(state.culprits.is_empty());
        assert_eq!(round(&mut state, None, true), Ok(true));
    }

    // spec: none - phase plan E0, 6.10, "The build loop": "outside any
    // function -> environment error naming the file, line and message";
    // a build that fails without an error, or an error in a file that has
    // no copy, is one as well.
    #[test]
    fn an_error_outside_the_mutants_stops_the_run() {
        let mut state = Loop::default();
        assert_eq!(
            round(&mut state, Some("struct Flag"), false),
            Err("the build fails outside every mutant: src/lib.rs:1: e".to_string())
        );
        let mut state = Loop::default();
        assert_eq!(
            round(&mut state, None, false),
            Err("the build fails without an error message".to_string())
        );
        let mut state = Loop::default();
        let outcome = Outcome {
            faults: vec![fault("src/other.rs", 0, 1, "x")],
            ..Outcome::default()
        };
        assert_eq!(
            state.round(&outcome, &copies(&Loop::default()), &roots()),
            Err("the build fails outside every mutant: src/other.rs at byte 0: x".to_string())
        );
    }

    // spec: none - phase plan E0, 6.10, "The build loop": the rounds are
    // bounded (128, as built in A19a sub-step 3b, (9)); "reaching the
    // bound is an environment error that names the mutants still failing".
    #[test]
    fn the_loop_stops_after_its_rounds() {
        let mut state = Loop::default();
        assert_eq!(round(&mut state, Some("Flag(("), false), Ok(false));
        state.rounds = ROUNDS - 2;
        assert_eq!(round(&mut state, Some(IN_G), false), Ok(false));
        assert_eq!(
            round(&mut state, Some("(c) < (d)"), false),
            Err(format!(
                "the build still fails after {ROUNDS} rounds; searched: src/lib.rs [0, 1, 2]"
            ))
        );
    }

    // spec: none - phase plan E0, 6.10, as built in A19a sub-step 3b, (9):
    // every round must remove a mutant, narrow a search or end the loop;
    // a round that changes nothing would repeat itself to the bound, so it
    // is an environment error at once, naming the open searches.
    #[test]
    fn a_round_that_changes_nothing_stops_the_run() {
        let mut state = Loop::default();
        assert_eq!(round(&mut state, Some("Flag(("), false), Ok(false));
        // A build that succeeds yet never compiles the searched root.
        let outcome = Outcome {
            success: true,
            ..Outcome::default()
        };
        assert_eq!(
            state.round(&outcome, &copies(&state), &roots()),
            Err(
                "a round of the build loop changed nothing; searched: src/lib.rs [0, 1, 2]"
                    .to_string()
            )
        );
    }

    // spec: none - phase plan E0, 6.10, as built in A19a sub-step 3b, (3):
    // while a search is open, the build is limited to the packages whose
    // targets reach a searched file; with none open, the whole workspace.
    #[test]
    fn a_focused_round_builds_the_packages_of_the_searched_files() {
        use crate::mutants::metadata::Target;
        let package = |name: &str, roots: &[&str]| Package {
            name: name.to_string(),
            dir: name.to_string(),
            targets: roots
                .iter()
                .map(|root| Target {
                    kinds: vec!["lib".to_string()],
                    path: root.to_string(),
                })
                .collect(),
            depends: Vec::new(),
            variables: Vec::new(),
        };
        let packages = [
            package("a", &["a/lib.rs", "a/main.rs"]),
            package("b", &["b/lib.rs"]),
            package("c", &["c/lib.rs"]),
        ];
        let roots: BTreeMap<String, Vec<String>> = [
            ("a/m.rs", vec!["a/main.rs"]),
            ("shared.rs", vec!["b/lib.rs", "c/lib.rs"]),
            ("b/lib.rs", vec!["b/lib.rs"]),
        ]
        .into_iter()
        .map(|(file, roots)| {
            (
                file.to_string(),
                roots.into_iter().map(str::to_string).collect(),
            )
        })
        .collect();
        let files = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        assert!(focus(&files(&[]), &roots, &packages).is_empty());
        assert_eq!(focus(&files(&["a/m.rs"]), &roots, &packages), ["a"]);
        assert_eq!(
            focus(&files(&["shared.rs", "b/lib.rs"]), &roots, &packages),
            ["b", "c"]
        );
    }

    /// The removed mutants of `LIB` with how each was found, the one of
    /// `IN_G` (in `g`, outside the searches) last.
    fn removals(state: &Loop) -> Vec<(u32, Removal)> {
        let mut found: Vec<(u32, Removal)> = state
            .removals()
            .iter()
            .filter(|((file, _), _)| file == LIB)
            .map(|((_, local), how)| (*local, *how))
            .collect();
        found.sort_by_key(|(local, how)| (*how == Removal::Text, *local));
        found
    }

    fn at_in(text: &str, needle: &str) -> Span {
        let start = text.find(needle).unwrap();
        Span {
            start,
            end: start + needle.len(),
        }
    }

    // spec: none - phase plan E0, 6.10, "The build loop": a primary span
    // whose place cannot be read names no code, like an error without a
    // span.
    #[test]
    fn a_primary_span_without_its_bytes_names_no_file() {
        let text = format!(
            "{}\n{FINISHED}",
            r#"{"reason":"compiler-message","message":{"level":"error","message":"m","spans":[{"file_name":"src/lib.rs","is_primary":true,"expansion":null}]}}"#
        );
        assert_eq!(
            outcome(text.as_bytes(), "/w").unwrap().faults,
            [fault("", 0, 0, "m")]
        );
    }

    /// A copy of `text` whose mutants are that of `h` (a negation, with an
    /// own text) at each of `places`: its own text, then its site.
    fn made(text: &str, places: &[(Option<Span>, Span)]) -> Rewrite {
        let model = schema::rewrite(H, &Crate::default(), &Exclusions::default())
            .unwrap()
            .mutants
            .remove(0);
        let mutants = places
            .iter()
            .zip(0..)
            .map(|(&(own, site), local)| schema::Mutant {
                local,
                text: own,
                site,
                ..model.clone()
            })
            .collect();
        Rewrite {
            text: text.to_string(),
            mutants,
            count: 0,
            ids: Vec::new(),
        }
    }

    /// A function with one mutant, a negation with an own text.
    const H: &str = "fn h(a: Flag) -> Flag { Flag(!a.0) }\n";

    // spec: none - phase plan E0, 6.10, "The build loop": "the innermost
    // mutant `text` span containing it", "else the innermost `site` span".
    #[test]
    fn the_innermost_of_nested_spans_is_blamed() {
        let nested = schema::rewrite(
            "fn f(a: u32) -> u32 { g(a + 1) * 2 }\n",
            &Crate::default(),
            &Exclusions::default(),
        )
        .unwrap();
        // The sites of `* 2`, `a + 1` and `1` nest; the error lies in the
        // last.
        assert_eq!(
            cause(&nested, at_in(&nested.text, "else { 1 }")),
            Cause::Site(vec![6, 7])
        );
        let text = "fn h() { abc }\n";
        let inner = at_in(text, "b");
        let outer = Span { start: 0, end: 14 };
        let copy = made(text, &[(Some(outer), outer), (Some(inner), outer)]);
        assert_eq!(cause(&copy, inner), Cause::Own(1));
    }

    // spec: none - phase plan E0, 6.10, "The build loop": "an error inside
    // a function -> bisection of that function's mutants": every mutant
    // whose site lies in the function, up to its first and last byte.
    #[test]
    fn a_function_holds_the_sites_at_its_ends() {
        let text = "fn h() { x }\n";
        let copy = made(
            text,
            &[
                (None, Span { start: 0, end: 2 }),
                (None, Span { start: 11, end: 12 }),
            ],
        );
        assert_eq!(cause(&copy, at_in(text, "x")), Cause::Function(vec![0, 1]));
    }

    /// A round of `state` on the copy of `H` alone, with errors at the
    /// first of each of `needles`.
    fn round_of_h(state: &mut Loop, needles: &[&str]) -> Result<bool, String> {
        let copy = schema::rewrite_without(
            H,
            &Crate::default(),
            &Exclusions::default(),
            state.written_back().get(LIB).unwrap_or(&BTreeSet::new()),
        )
        .unwrap();
        let faults = needles
            .iter()
            .map(|needle| Fault {
                file: LIB.to_string(),
                span: at_in(&copy.text, needle),
                message: "e".to_string(),
            })
            .collect();
        let outcome = Outcome {
            faults,
            ..Outcome::default()
        };
        state.round(&outcome, &[(LIB.to_string(), copy)].into(), &roots())
    }

    // spec: none - phase plan E0, 6.10, "The build loop": a function with
    // one mutant needs no search, its mutant is the one; it is counted
    // once, as unviable when its own text failed in the same round.
    #[test]
    fn a_function_of_one_mutant_is_found_at_once() {
        let mut state = Loop::default();
        assert_eq!(round_of_h(&mut state, &["Flag(("]), Ok(false));
        assert_eq!(state.culprits, [(LIB.to_string(), 0)]);
        assert_eq!((state.searched, state.searching()), (1, BTreeSet::new()));
        let mut state = Loop::default();
        assert_eq!(round_of_h(&mut state, &["a.0", "Flag(("]), Ok(false));
        assert_eq!(state.unviable, [(LIB.to_string(), 0)]);
        assert!(state.culprits.is_empty());
        assert_eq!(state.searched, 0);
    }

    // spec: none - phase plan E0, 6.10, "The build loop": an error in
    // another function of a searched file starts a search of its own, and
    // an error in a site of another function is that site's.
    #[test]
    fn a_search_covers_only_its_own_function() {
        let mut state = Loop::default();
        assert_eq!(round(&mut state, Some("Flag(("), false), Ok(false));
        assert_eq!(round(&mut state, Some("Flag((if __m(3)"), false), Ok(false));
        assert_eq!(state.searches.len(), 2);
        assert!(state.culprits.is_empty());
        let mut state = Loop::default();
        assert_eq!(round(&mut state, Some("Flag(("), false), Ok(false));
        assert_eq!(round(&mut state, Some("else { c > d }"), false), Ok(false));
        assert_eq!(state.site, 3);
        // The same, in one round.
        let mut state = Loop::default();
        let copies = copies(&state);
        let fault = |needle: &str| Fault {
            file: LIB.to_string(),
            span: at_in(&copies[LIB].text, needle),
            message: "e".to_string(),
        };
        let outcome = Outcome {
            faults: vec![fault("Flag(("), fault("else { c > d }")],
            ..Outcome::default()
        };
        assert_eq!(state.round(&outcome, &copies, &roots()), Ok(false));
        assert_eq!(state.site, 3);
    }

    // spec: none - phase plan E0, 6.10, "The build loop": a mutant of a
    // searched function found unviable by its own text leaves the search;
    // the next half is taken from those left.
    #[test]
    fn a_removal_leaves_the_search() {
        let mut state = Loop::default();
        assert_eq!(round(&mut state, Some("Flag(("), false), Ok(false));
        assert_eq!(back(&state), [1, 2]);
        assert_eq!(round(&mut state, Some("(a) <= (b)"), false), Ok(false));
        assert_eq!(state.unviable, [(LIB.to_string(), 0)]);
        assert_eq!(back(&state), [0, 2]);
    }

    // spec: none - phase plan E0, 6.10, "The build loop": an error whose
    // place lies beyond the copy is still reported, on its first line.
    #[test]
    fn an_error_beyond_the_copy_is_reported_on_line_1() {
        let mut state = Loop::default();
        let outcome = Outcome {
            faults: vec![fault(LIB, 10_000, 10_000, "x")],
            ..Outcome::default()
        };
        assert_eq!(
            state.round(&outcome, &copies(&state), &roots()),
            Err("the build fails outside every mutant: src/lib.rs:1: x".to_string())
        );
    }

    // spec: none - phase plan E0, 6.10, "The build loop": the bound holds
    // for every round past it, not only the one that reaches it.
    #[test]
    fn a_round_past_the_bound_stops_the_run() {
        let mut state = Loop {
            rounds: ROUNDS,
            ..Loop::default()
        };
        assert_eq!(
            round(&mut state, Some("Flag(("), false),
            Err(format!(
                "the build still fails after {ROUNDS} rounds; searched: src/lib.rs [0, 1, 2]"
            ))
        );
    }

    // spec: none - phase plan E0, 6.10, as built in A19a sub-step 3b, (3):
    // the packages of a focused round are named in order, whatever the
    // order of the packages.
    #[test]
    fn a_focused_round_names_its_packages_in_order() {
        use crate::mutants::metadata::Target;
        let package = |name: &str| Package {
            name: name.to_string(),
            dir: name.to_string(),
            targets: vec![Target {
                kinds: vec!["lib".to_string()],
                path: format!("{name}/lib.rs"),
            }],
            depends: Vec::new(),
            variables: Vec::new(),
        };
        let roots: BTreeMap<String, Vec<String>> = [(
            "s.rs".to_string(),
            vec!["z/lib.rs".to_string(), "a/lib.rs".to_string()],
        )]
        .into();
        let files = ["s.rs".to_string()].into();
        assert_eq!(
            focus(&files, &roots, &[package("z"), package("a")]),
            ["a", "z"]
        );
    }
}
