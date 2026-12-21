//! `xtask deps`: the dependency gate (phase plan E0, 2.1, `DP001` to
//! `DP007`; decision U18). It compares `Cargo.lock` with the list in
//! `docs/dependencies.md` in both directions, holds every row of the list
//! to the fields the rules demand, and reads the manifests for default
//! features, licences, `publish`, `links` and build scripts.
//!
//! An **external crate** is a package of the lock file whose name is not the
//! name of a workspace member. That is at least every package with a
//! `source` line, and also a path dependency from outside the workspace.
//!
//! [`check`] is pure: it judges [`DepsFacts`], which [`facts`] gathers.

use crate::deplist::{self, DepList, LIST_FILE};
use crate::error::{Finding, XtaskError};
use crate::lock::{self, LOCK_FILE, Lock};
use crate::manifest::{self, Build, Declaration, Kind, Manifest, Setting, Workspace};
use crate::process::{environment, finding};
use crate::spdx;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use testkit::rustlex::{self, Literal, TokenKind};

/// The file that says which workspace packages are core and which are
/// pure.
pub const LAYERS_FILE: &str = "tools/xtask/layers.tsv";
/// The header line of [`LAYERS_FILE`].
pub const LAYERS_HEADER: &str = "crate\tlayer\tpure\tparses";
/// The tool `DP003` asks for, as its row in the table of tools names it.
pub const DENY_TOOL: &str = "cargo-deny";
/// Crates whose only purpose is to compile C or C++ from a build script.
pub const COMPILER_CRATES: [&str; 3] = ["cc", "cmake", "cxx-build"];
/// Program names that are a C or C++ compiler or drive one.
pub const COMPILER_PROGRAMS: [&str; 12] = [
    "cc", "c++", "gcc", "g++", "clang", "clang++", "cl", "cl.exe", "cmake", "make", "CC", "CXX",
];

/// A build script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    /// Where it is.
    pub path: String,
    /// Its text; `None` when it could not be read.
    pub text: Option<String>,
}

/// A package whose manifest was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// `package.name`.
    pub name: String,
    /// Where the manifest is: relative to the root for a member.
    pub manifest_path: String,
    /// What the gate reads of it.
    pub manifest: Manifest,
    /// Its build script, if it has one.
    pub build_script: Option<Script>,
}

/// An external crate of the lock file and what was found of it on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct External {
    /// `name` in the lock file.
    pub name: String,
    /// `version` in the lock file.
    pub version: String,
    /// Its manifest, or why there is none to read.
    pub package: Result<Package, String>,
}

/// What a workspace package is to the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    /// Built by every user of the engine: no external crate with default
    /// features.
    Core,
    /// Built only by those who ask for it.
    Optional,
    /// A tool of this repository; nothing that ships depends on it.
    Tool,
}

/// What a crate marked in the column `parses` of [`LAYERS_FILE`] reads
/// from outside (CLAUDE.md, rule 9: "Parsers and decoders … have a fuzz
/// target from the first commit").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parses {
    /// It parses a format.
    Parser,
    /// It decodes a format.
    Decoder,
}

impl Parses {
    /// The mark as the file writes it.
    #[must_use]
    pub fn mark(self) -> &'static str {
        match self {
            Self::Parser => "parser",
            Self::Decoder => "decoder",
        }
    }
}

/// One row of [`LAYERS_FILE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    /// The 1-based line.
    pub line: usize,
    /// The package name.
    pub name: String,
    /// Its layer.
    pub kind: LayerKind,
    /// Marked `yes` in the column `pure`: `pdf-env` may not be in its
    /// normal dependency closure (`LY001`, phase plan E1, 6.12).
    pub pure: bool,
    /// Marked `parser` or `decoder` in the column `parses`: it needs a fuzz
    /// target, and no reason excuses it (`TK001`, rule 9).
    pub parses: Option<Parses>,
}

/// What is known of the installed `cargo-deny`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deny {
    /// No such program on `PATH`.
    Missing,
    /// It is there and its version could not be read.
    Unreadable(String),
    /// The version it prints.
    Version(String),
}

/// A Rust source file of a workspace member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// Its path relative to the root.
    pub path: String,
    /// Its text.
    pub text: String,
}

/// Everything the gate judges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepsFacts {
    /// The lock file.
    pub lock: Lock,
    /// The `[workspace]` section of the root manifest.
    pub workspace: Workspace,
    /// The workspace members.
    pub members: Vec<Package>,
    /// The external crates of the lock file.
    pub externals: Vec<External>,
    /// `docs/dependencies.md`.
    pub list: DepList,
    /// [`LAYERS_FILE`].
    pub layers: Vec<Layer>,
    /// The members' source files. Gathered only when the lock file has an
    /// external crate.
    pub sources: Vec<Source>,
    /// For each phase a row of the list names: the text of its plan file,
    /// `None` when the file does not exist.
    pub plans: Vec<(String, Option<String>)>,
    /// The installed `cargo-deny`. Looked for only when the lock file has an
    /// external crate.
    pub deny: Deny,
    /// The crate list of [`PLAN_FILE`] section 2, each name with its line,
    /// as [`parse_order`] reads it; `None` when the file does not exist.
    pub order: Option<Vec<(usize, String)>>,
}

/// What a run prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The number of external crates in the lock file.
    pub external: usize,
    /// The number of packages in the lock file.
    pub packages: usize,
    /// The findings.
    pub findings: Vec<Finding>,
}

impl Report {
    /// The two lines every run prints, findings or not.
    pub fn lines(&self) -> Vec<String> {
        vec![
            format!("external crates: {}", self.external),
            format!("packages: {}", self.packages),
        ]
    }
}

/// The facts with what several checks ask of them.
struct View<'a> {
    facts: &'a DepsFacts,
    /// The names of the workspace members.
    names: BTreeSet<&'a str>,
    /// The external crates of the lock file, in its order.
    external: Vec<&'a lock::Package>,
}

impl<'a> View<'a> {
    fn new(facts: &'a DepsFacts) -> View<'a> {
        let names: BTreeSet<&str> = facts.members.iter().map(|m| m.name.as_str()).collect();
        let external = facts
            .lock
            .packages
            .iter()
            .filter(|package| !names.contains(package.name.as_str()))
            .collect();
        View {
            facts,
            names,
            external,
        }
    }

    /// The declaration in `[workspace.dependencies]` that `declaration`
    /// inherits from.
    fn inherited(&self, declaration: &Declaration) -> Option<&'a Declaration> {
        self.facts
            .workspace
            .declarations
            .iter()
            .find(|other| other.key == declaration.key)
    }

    /// The package a member's declaration names.
    fn package_of(&self, declaration: &'a Declaration) -> &'a str {
        match self.inherited(declaration) {
            Some(shared) if declaration.inherited => shared.package.as_str(),
            _ => declaration.package.as_str(),
        }
    }
}

/// Judges the facts.
pub fn check(facts: &DepsFacts) -> Report {
    let view = View::new(facts);
    let mut findings = Vec::new();
    both_directions(&view, &mut findings);
    pinned_deny(&view, &mut findings);
    rows(&view, &mut findings);
    default_features(&view, &mut findings);
    layers(&view, &mut findings);
    pure(&view, &mut findings);
    order(&view, &mut findings);
    modules(&view, &mut findings);
    licences(&view, &mut findings);
    duplicates_and_c(&view, &mut findings);
    Report {
        external: view.external.len(),
        packages: facts.lock.packages.len(),
        findings,
    }
}

/// `DP001` and `DP002`: the lock file against the list, and the list against
/// the lock file.
fn both_directions(view: &View, findings: &mut Vec<Finding>) {
    let rows = &view.facts.list.crates;
    for package in &view.external {
        if !rows
            .iter()
            .any(|row| row.name == package.name && row.version == package.version)
        {
            findings.push(finding(
                "DP001",
                format!("{LOCK_FILE}:{}", package.line),
                format!(
                    "`{} {}` is in the lock file and has no row in {LIST_FILE}",
                    package.name, package.version
                ),
            ));
        }
    }
    for row in rows {
        if !view
            .external
            .iter()
            .any(|package| row.name == package.name && row.version == package.version)
        {
            findings.push(finding(
                "DP002",
                format!("{LIST_FILE}:{}", row.line),
                format!(
                    "`{} {}` has a row and is no external crate of the lock file",
                    row.name, row.version
                ),
            ));
        }
    }
}

/// `DP003`: an external crate while `cargo-deny` is not installed at its
/// pinned version.
fn pinned_deny(view: &View, findings: &mut Vec<Finding>) {
    let Some(first) = view.external.first() else {
        return;
    };
    let pinned = view
        .facts
        .list
        .tool_version(DENY_TOOL)
        .filter(|version| !version.is_empty());
    let text = match (pinned, &view.facts.deny) {
        (None, _) => format!("{LIST_FILE} pins no version of `{DENY_TOOL}`"),
        (Some(pinned), Deny::Missing) => {
            format!("`{DENY_TOOL}` is not installed (pinned: {pinned})")
        }
        (Some(_), Deny::Unreadable(reason)) => {
            format!("the version of `{DENY_TOOL}` cannot be read: {reason}")
        }
        (Some(pinned), Deny::Version(version)) if version == pinned => return,
        (Some(pinned), Deny::Version(version)) => {
            format!("`{DENY_TOOL}` is {version}, not the pinned {pinned}")
        }
    };
    findings.push(finding(
        "DP003",
        format!("{LOCK_FILE}:{}", first.line),
        format!("an external crate is in the lock file and {text}"),
    ));
}

/// The phase of a `Plan` cell `<phase> <section>`.
fn plan_phase(cell: &str) -> Option<&str> {
    let (phase, section) = cell.split_once(' ')?;
    let word = |text: &str, extra: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    (word(phase, "") && word(section, ".")).then_some(phase)
}

/// `DP004`: every row carries a reason class, the eight fields, the plan
/// section and the approval.
fn rows(view: &View, findings: &mut Vec<Finding>) {
    for row in &view.facts.list.crates {
        let mut add = |text: String| {
            findings.push(finding(
                "DP004",
                format!("{LIST_FILE}:{}", row.line),
                format!("`{}`: {text}", row.name),
            ));
        };
        match row.class.as_str() {
            "1" | "2" => {}
            "3" if !row.estimate.is_empty() => {}
            "3" => {
                add("reason class 3 without an estimate of the effort to write it here".to_string())
            }
            other => add(format!("the reason class {other:?} is not 1, 2 or 3")),
        }
        for (name, value) in [
            ("Needed for", &row.needed_for),
            ("Why not written here", &row.why_not),
            ("Licence", &row.licence),
            ("Tree", &row.tree),
            ("Size and build time", &row.size),
            ("Unsafe or non-Rust code", &row.unsafe_code),
            ("Maintainer", &row.maintainer),
            ("Removal", &row.removal),
        ] {
            if value.is_empty() {
                add(format!("the field \"{name}\" is empty"));
            }
        }
        match plan_phase(&row.plan) {
            None => add(format!(
                "the plan section {:?} is not `<phase> <section>`",
                row.plan
            )),
            Some(phase) => {
                let text = view
                    .facts
                    .plans
                    .iter()
                    .find(|(name, _)| name == phase)
                    .and_then(|(_, text)| text.as_deref());
                match text {
                    None => add(format!("docs/phases/{phase}-plan.md does not exist")),
                    Some(text) if !text.contains(row.name.as_str()) => {
                        add(format!(
                            "docs/phases/{phase}-plan.md does not name the crate"
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
        if !crate::process::is_date(&row.approved) {
            add(format!(
                "the approval date {:?} is not a date YYYY-MM-DD",
                row.approved
            ));
        }
        if row.decision.is_empty() {
            add("the field \"Decision\" is empty".to_string());
        }
    }
}

/// `DP005`, first part: an external dependency declared without
/// `default-features = false`.
fn default_features(view: &View, findings: &mut Vec<Finding>) {
    let without = |path: &str, declaration: &Declaration, package: &str| {
        finding(
            "DP005",
            format!("{path}:{}", declaration.line),
            format!(
                "the external dependency `{package}` is declared without `default-features = false`"
            ),
        )
    };
    for declaration in &view.facts.workspace.declarations {
        let package = declaration.package.as_str();
        if !view.names.contains(package) && declaration.default_features != Some(false) {
            findings.push(without("Cargo.toml", declaration, package));
        }
    }
    for member in &view.facts.members {
        for declaration in &member.manifest.declarations {
            let package = view.package_of(declaration);
            if view.names.contains(package) {
                continue;
            }
            if !declaration.inherited {
                if declaration.default_features != Some(false) {
                    findings.push(without(&member.manifest_path, declaration, package));
                }
            } else if view.inherited(declaration).is_none() {
                findings.push(finding(
                    "DP005",
                    format!("{}:{}", member.manifest_path, declaration.line),
                    format!(
                        "the dependency `{}` is inherited and the workspace does not declare it",
                        declaration.key
                    ),
                ));
            } else if declaration.default_features == Some(true) {
                // What the workspace switches off, the member switches on
                // again. A workspace entry that is not off has its own
                // finding above.
                findings.push(without(&member.manifest_path, declaration, package));
            }
        }
    }
}

/// `DP005`, second part: the layers file names every workspace package, and
/// no crate marked core is built with an external crate when it is built
/// with its default features.
///
/// The walk follows what cargo's feature resolution enables (The Cargo
/// Book, "Features": `default`, `dep:name`, `name/feature`, the implicit
/// feature of an optional dependency), but on the side of caution:
/// `name?/feature` counts as enabling `name`, every target table counts, and
/// build dependencies count. Dev-dependencies do not: they are not part of
/// what a user of the crate builds.
fn layers(view: &View, findings: &mut Vec<Finding>) {
    let facts = view.facts;
    for member in &facts.members {
        if !facts.layers.iter().any(|layer| layer.name == member.name) {
            findings.push(finding(
                "DP005",
                LAYERS_FILE.to_string(),
                format!("the workspace package `{}` has no row", member.name),
            ));
        }
    }
    for layer in &facts.layers {
        if !view.names.contains(layer.name.as_str()) {
            findings.push(finding(
                "DP005",
                format!("{LAYERS_FILE}:{}", layer.line),
                format!("`{}` is no workspace package", layer.name),
            ));
        }
    }

    let index_of = |name: &str| facts.members.iter().position(|m| m.name == name);
    // The members that are built.
    let mut members: BTreeSet<usize> = BTreeSet::new();
    // The features that are on, per member.
    let mut enabled: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    // The declarations that are built, as (member, declaration).
    let mut built: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut work: Vec<Work> = Vec::new();
    for layer in &facts.layers {
        if layer.kind == LayerKind::Core
            && let Some(index) = index_of(&layer.name)
        {
            work.push(Work::Member(index));
            work.push(Work::Feature(index, "default".to_string()));
        }
    }
    while let Some(item) = work.pop() {
        match item {
            Work::Member(index) => {
                if !members.insert(index) {
                    continue;
                }
                let Some(member) = facts.members.get(index) else {
                    continue;
                };
                for (at, declaration) in member.manifest.declarations.iter().enumerate() {
                    if !declaration.optional {
                        work.push(Work::Declaration(index, at));
                    }
                }
            }
            Work::Feature(index, feature) => {
                let Some(member) = facts.members.get(index) else {
                    continue;
                };
                let new = enabled.entry(index).or_default().insert(feature.clone());
                if !new {
                    continue;
                }
                let declared = |key: &str| -> Vec<usize> {
                    member
                        .manifest
                        .declarations
                        .iter()
                        .enumerate()
                        .filter(|(_, d)| d.key == key)
                        .map(|(at, _)| at)
                        .collect()
                };
                let items = member
                    .manifest
                    .features
                    .iter()
                    .find(|(name, _)| *name == feature)
                    .map(|(_, items)| items);
                let Some(items) = items else {
                    // The implicit feature of an optional dependency.
                    work.extend(
                        declared(&feature)
                            .into_iter()
                            .map(|at| Work::Declaration(index, at)),
                    );
                    continue;
                };
                for item in items {
                    if let Some(key) = item.strip_prefix("dep:") {
                        work.extend(
                            declared(key)
                                .into_iter()
                                .map(|at| Work::Declaration(index, at)),
                        );
                    } else if let Some((key, inner)) = item.split_once('/') {
                        let key = key.strip_suffix('?').unwrap_or(key);
                        for at in declared(key) {
                            work.push(Work::Declaration(index, at));
                            work.push(Work::Inner(index, at, inner.to_string()));
                        }
                    } else {
                        work.push(Work::Feature(index, item.clone()));
                    }
                }
            }
            Work::Declaration(index, at) => {
                let Some(declaration) = facts
                    .members
                    .get(index)
                    .and_then(|m| m.manifest.declarations.get(at))
                else {
                    continue;
                };
                if declaration.kind == Kind::Dev || !built.insert((index, at)) {
                    continue;
                }
                let shared = view
                    .inherited(declaration)
                    .filter(|_| declaration.inherited);
                let Some(target) = index_of(view.package_of(declaration)) else {
                    continue;
                };
                work.push(Work::Member(target));
                let defaults = match (declaration.default_features, shared) {
                    (Some(value), _) => value,
                    (None, Some(shared)) => shared.default_features != Some(false),
                    (None, None) => true,
                };
                if defaults {
                    work.push(Work::Feature(target, "default".to_string()));
                }
                let features = declaration
                    .features
                    .iter()
                    .chain(shared.iter().flat_map(|shared| shared.features.iter()));
                work.extend(features.map(|feature| Work::Feature(target, feature.clone())));
            }
            Work::Inner(index, at, feature) => {
                let target = facts
                    .members
                    .get(index)
                    .and_then(|m| m.manifest.declarations.get(at))
                    .and_then(|declaration| index_of(view.package_of(declaration)));
                if let Some(target) = target {
                    work.push(Work::Feature(target, feature));
                }
            }
        }
    }
    for (index, at) in built {
        let Some(member) = facts.members.get(index) else {
            continue;
        };
        let Some(declaration) = member.manifest.declarations.get(at) else {
            continue;
        };
        let package = view.package_of(declaration);
        if !view.names.contains(package) {
            findings.push(finding(
                "DP005",
                format!("{}:{}", member.manifest_path, declaration.line),
                format!(
                    "the external crate `{package}` is built with the default features of a crate marked core in {LAYERS_FILE}"
                ),
            ));
        }
    }
}

/// The design plan, whose section 2 lists the crates in their order.
pub const PLAN_FILE: &str = "docs/plan.md";

/// The crate list of plan section 2: each crate's name with its line,
/// in the order of the list.
///
/// The list is the first fenced block after the heading `## 2.` and before
/// the next `## ` heading. A crate is a line of the block that starts with
/// exactly two spaces and a letter; its first word is the name. Deeper
/// lines continue a description, and lines such as `crates/` name a
/// directory.
pub fn parse_order(text: &str) -> Vec<(usize, String)> {
    let mut order = Vec::new();
    let mut section = false;
    let mut fenced = false;
    for (index, line) in text.lines().enumerate() {
        if line.starts_with("## ") {
            if section {
                break;
            }
            section = line.starts_with("## 2.");
            continue;
        }
        if !section {
            continue;
        }
        if line.starts_with("```") {
            if fenced {
                break;
            }
            fenced = true;
            continue;
        }
        if !fenced {
            continue;
        }
        let Some(rest) = line.strip_prefix("  ") else {
            continue;
        };
        if rest.starts_with(|c: char| c.is_ascii_alphabetic())
            && let Some(name) = rest.split_whitespace().next()
        {
            order.push((index + 1, name.to_string()));
        }
    }
    order
}

/// `LY002` (`rules:conventions:1`, decision U11-E1): a member depends on a
/// member that plan section 2 lists below it, by a normal or build
/// dependency, or by a dev-dependency on a crate outside `tools/`; or a
/// member is not in the list at all.
fn order(view: &View, findings: &mut Vec<Finding>) {
    let facts = view.facts;
    let Some(order) = &facts.order else {
        return;
    };
    if order.is_empty() {
        findings.push(finding(
            "LY002",
            PLAN_FILE.to_string(),
            "section 2 has no crate list".to_string(),
        ));
        return;
    }
    // The line of a crate in the list; lines grow down the list, so a
    // greater line is a crate listed lower.
    let place = |name: &str| {
        order
            .iter()
            .find(|(_, listed)| listed == name)
            .map(|(line, _)| *line)
    };
    for member in &facts.members {
        let Some(line) = place(&member.name) else {
            findings.push(finding(
                "LY002",
                PLAN_FILE.to_string(),
                format!(
                    "the workspace package `{}` is not in the crate list of plan section 2",
                    member.name
                ),
            ));
            continue;
        };
        for declaration in &member.manifest.declarations {
            let package = view.package_of(declaration);
            let Some(other) = facts.members.iter().find(|m| m.name == package) else {
                continue;
            };
            if declaration.kind == Kind::Dev && other.manifest_path.starts_with("tools/") {
                continue;
            }
            if place(package).is_some_and(|there| there > line) {
                findings.push(finding(
                    "LY002",
                    format!("{PLAN_FILE}:{line}"),
                    format!(
                        "`{}` depends on `{package}`, which plan section 2 lists below it",
                        member.name
                    ),
                ));
            }
        }
    }
}

/// The crate no crate marked pure may depend on (plan section 3.14).
pub const ENVIRONMENT_CRATE: &str = "pdf-env";

/// `LY001` (phase plan E1, 6.12): a crate marked pure in [`LAYERS_FILE`]
/// has [`ENVIRONMENT_CRATE`] in its normal dependency closure.
///
/// The closure is read from the members' manifests, as [`layers`] reads
/// them, and on the side of caution: every declaration that is not a
/// dev-dependency counts (normal and build, optional or not, in every
/// target table), whatever features are on. The chain named is a shortest
/// one, the first in the order of the declarations.
fn pure(view: &View, findings: &mut Vec<Finding>) {
    let facts = view.facts;
    let index_of = |name: &str| facts.members.iter().position(|m| m.name == name);
    for layer in facts.layers.iter().filter(|layer| layer.pure) {
        let Some(start) = index_of(&layer.name) else {
            continue;
        };
        // Breadth first; `from` holds the member each one was reached from.
        let mut from: BTreeMap<usize, usize> = BTreeMap::new();
        let mut queue = std::collections::VecDeque::from([start]);
        let mut found = None;
        while let Some(index) = queue.pop_front() {
            let Some(member) = facts.members.get(index) else {
                continue;
            };
            for declaration in &member.manifest.declarations {
                if declaration.kind == Kind::Dev {
                    continue;
                }
                let package = view.package_of(declaration);
                if package == ENVIRONMENT_CRATE {
                    found = Some(index);
                    break;
                }
                if let Some(next) = index_of(package)
                    && next != start
                    && !from.contains_key(&next)
                {
                    from.insert(next, index);
                    queue.push_back(next);
                }
            }
            if found.is_some() {
                break;
            }
        }
        let Some(mut last) = found else {
            continue;
        };
        let mut chain = vec![ENVIRONMENT_CRATE];
        loop {
            chain.push(facts.members.get(last).map_or("?", |m| m.name.as_str()));
            match from.get(&last) {
                Some(&before) => last = before,
                None => break,
            }
        }
        chain.reverse();
        findings.push(finding(
            "LY001",
            format!("{LAYERS_FILE}:{}", layer.line),
            format!(
                "`{}` is marked pure and `{ENVIRONMENT_CRATE}` is in its normal dependency closure: {}",
                layer.name,
                chain.join(" -> ")
            ),
        ));
    }
}

/// A step of the walk in [`layers`].
enum Work {
    /// The member is built: its dependencies that are not optional are too.
    Member(usize),
    /// A feature of a member is on.
    Feature(usize, String),
    /// A declaration of a member is built.
    Declaration(usize, usize),
    /// A feature of the package that a declaration of a member names is on.
    Inner(usize, usize, String),
}

/// Where `names` stand in `text` as the first segment of a path, or after
/// `use` or `extern crate`: the first such name, if any.
fn leading_use<'a>(text: &str, names: &[&'a str]) -> Option<&'a str> {
    let all = rustlex::tokens(text);
    let tokens: Vec<(&TokenKind, &str)> = all
        .iter()
        .filter(|token| !token.kind.is_trivia())
        .map(|token| (&token.kind, token.span.text(text).unwrap_or_default()))
        .collect();
    let at = |index: Option<usize>| index.and_then(|index| tokens.get(index)).copied();
    let is_word = |token: Option<(&TokenKind, &str)>, word: &str| {
        token.is_some_and(|(kind, text)| *kind == TokenKind::Ident && text == word)
    };
    let is_punct = |token: Option<(&TokenKind, &str)>, mark: &str| {
        token.is_some_and(|(kind, text)| *kind == TokenKind::Punct && text == mark)
    };
    for (index, (kind, word)) in tokens.iter().enumerate() {
        if **kind != TokenKind::Ident {
            continue;
        }
        let Some(name) = names.iter().find(|name| *name == word) else {
            continue;
        };
        let before = at(index.checked_sub(1));
        let earlier = at(index.checked_sub(2));
        let after = at(index.checked_add(1));
        let imported =
            is_word(before, "use") || (is_word(before, "crate") && is_word(earlier, "extern"));
        // `a::name::` and `<T>::name::` name something inside `a` or `T`.
        let inside = is_punct(before, "::")
            && (earlier
                .is_some_and(|(kind, _)| matches!(kind, TokenKind::Ident | TokenKind::RawIdent))
                || is_punct(earlier, ">"));
        if imported || (is_punct(after, "::") && !inside) {
            return Some(name);
        }
    }
    None
}

/// `DP005`, third part: an external crate is named in one source file.
fn modules(view: &View, findings: &mut Vec<Finding>) {
    let facts = view.facts;
    let mut seen = BTreeSet::new();
    for package in &view.external {
        if !seen.insert(package.name.as_str()) {
            continue;
        }
        let row = facts
            .list
            .crates
            .iter()
            .find(|row| row.name == package.name);
        // A crate without a row has its finding already (`DP001`), and no
        // module to be held to.
        let Some(row) = row else {
            continue;
        };
        let wrapped = row.wrapped_in.as_str();
        if wrapped.is_empty() {
            findings.push(finding(
                "DP005",
                format!("{LIST_FILE}:{}", row.line),
                format!("`{}`: the field \"Wrapped in\" is empty", row.name),
            ));
        }
        // The names the crate has in code: its own with `_` for `-`, and
        // every key it is declared under.
        let mut names = vec![package.name.replace('-', "_")];
        let declarations = facts
            .members
            .iter()
            .flat_map(|member| member.manifest.declarations.iter())
            .chain(facts.workspace.declarations.iter());
        for declaration in declarations {
            let key = declaration.key.replace('-', "_");
            if view.package_of(declaration) == package.name && !names.contains(&key) {
                names.push(key);
            }
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        for source in &facts.sources {
            if source.path != wrapped && leading_use(&source.text, &names).is_some() {
                findings.push(finding(
                    "DP005",
                    source.path.clone(),
                    format!(
                        "the external crate `{}` is named outside its module {}",
                        package.name,
                        if wrapped.is_empty() {
                            "(none)"
                        } else {
                            wrapped
                        }
                    ),
                ));
            }
        }
    }
}

/// `DP006`: licences, and `publish = false` on our own packages.
fn licences(view: &View, findings: &mut Vec<Finding>) {
    let facts = view.facts;
    let expression = |package: &Package, licence: &str, findings: &mut Vec<Finding>| {
        if let Err(reason) = spdx::permissive(licence) {
            findings.push(finding(
                "DP006",
                package.manifest_path.clone(),
                format!("the licence of `{}`: {reason}", package.name),
            ));
        }
    };
    for member in &facts.members {
        let private = match member.manifest.publish {
            Setting::Value(value) => !value,
            Setting::Inherited => facts.workspace.publish == Some(false),
            Setting::Absent => false,
        };
        if !private {
            findings.push(finding(
                "DP006",
                member.manifest_path.clone(),
                format!(
                    "the workspace package `{}` is without `publish = false`",
                    member.name
                ),
            ));
        }
        let licence = match &member.manifest.license {
            Setting::Value(licence) => Some(licence),
            Setting::Inherited => facts.workspace.license.as_ref(),
            Setting::Absent => None,
        };
        match licence {
            Some(licence) => expression(member, licence, findings),
            None => findings.push(finding(
                "DP006",
                member.manifest_path.clone(),
                format!(
                    "the workspace package `{}` is without a `license` field",
                    member.name
                ),
            )),
        }
    }
    for package in &view.external {
        let found = facts
            .externals
            .iter()
            .find(|e| e.name == package.name && e.version == package.version);
        let unread = |reason: &str| {
            finding(
                "DP006",
                format!("{LOCK_FILE}:{}", package.line),
                format!(
                    "the licence of `{} {}` cannot be read: {reason}",
                    package.name, package.version
                ),
            )
        };
        match found.map(|external| &external.package) {
            None => findings.push(unread("its manifest was not looked for")),
            Some(Err(reason)) => findings.push(unread(reason)),
            Some(Ok(read)) => match &read.manifest.license {
                Setting::Value(licence) => expression(read, licence, findings),
                Setting::Absent | Setting::Inherited => findings.push(finding(
                    "DP006",
                    read.manifest_path.clone(),
                    format!("`{}` states no licence expression", read.name),
                )),
            },
        }
    }
}

/// What in a build script invokes a C or C++ compiler: a path that begins
/// with one of the crates that do, or a string that is the name of one.
fn compiler_use(text: &str) -> Option<String> {
    let crates: Vec<String> = COMPILER_CRATES
        .iter()
        .map(|name| name.replace('-', "_"))
        .collect();
    let names: Vec<&str> = crates.iter().map(String::as_str).collect();
    let by_path = leading_use(text, &names).map(|name| format!("`{name}::`"));
    let by_name = rustlex::tokens(text).into_iter().find_map(|token| {
        let is_string = matches!(
            token.kind,
            TokenKind::Literal(Literal::Str | Literal::RawStr)
        );
        let written = token.span.text(text).filter(|_| is_string)?;
        let open = written.find('"')?;
        let close = written.rfind('"')?;
        let value = written.get(open.checked_add(1)?..close)?;
        COMPILER_PROGRAMS
            .contains(&value)
            .then(|| written.to_string())
    });
    by_path.or(by_name)
}

/// `DP007`: two versions of one name; `links`; a build script that compiles
/// C or C++.
fn duplicates_and_c(view: &View, findings: &mut Vec<Finding>) {
    let facts = view.facts;
    let mut versions: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for package in &facts.lock.packages {
        versions
            .entry(package.name.as_str())
            .or_default()
            .push(package.version.as_str());
    }
    let mut seen = BTreeSet::new();
    for package in &facts.lock.packages {
        if seen.insert(package.name.as_str()) {
            continue;
        }
        let all = versions
            .get(package.name.as_str())
            .map(|all| all.join(", "))
            .unwrap_or_default();
        findings.push(finding(
            "DP007",
            format!("{LOCK_FILE}:{}", package.line),
            format!(
                "`{}` is in the lock file in more than one version: {all}",
                package.name
            ),
        ));
    }
    let read = facts
        .externals
        .iter()
        .filter_map(|external| external.package.as_ref().ok());
    for package in facts.members.iter().chain(read) {
        if let Some(links) = &package.manifest.links {
            findings.push(finding(
                "DP007",
                package.manifest_path.clone(),
                format!("`{}` has the key `links = {links:?}`", package.name),
            ));
        }
        for declaration in &package.manifest.declarations {
            if declaration.kind == Kind::Build
                && COMPILER_CRATES.contains(&declaration.package.as_str())
            {
                findings.push(finding(
                    "DP007",
                    format!("{}:{}", package.manifest_path, declaration.line),
                    format!(
                        "`{}` has the build dependency `{}`, which compiles C or C++",
                        package.name, declaration.package
                    ),
                ));
            }
        }
        let Some(script) = &package.build_script else {
            continue;
        };
        let text = match &script.text {
            None => Some("cannot be read".to_string()),
            Some(text) => {
                compiler_use(text).map(|what| format!("invokes a C or C++ compiler: {what}"))
            }
        };
        if let Some(text) = text {
            findings.push(finding(
                "DP007",
                script.path.clone(),
                format!("the build script of `{}` {text}", package.name),
            ));
        }
    }
}

/// Reads [`LAYERS_FILE`].
///
/// # Errors
///
/// The first line that is not `<crate>\t<layer>\t<pure>\t<parses>` with a
/// layer of `core`, `optional` or `tool`, a pure mark of `yes` or `-` and a
/// parses mark of `parser`, `decoder` or `-`, or that names a crate a
/// second time.
pub fn parse_layers(text: &str) -> Result<Vec<Layer>, String> {
    let mut lines = text.split_inclusive('\n').enumerate();
    let header = lines.next().map(|(_, line)| line);
    if header != Some(format!("{LAYERS_HEADER}\n").as_str()) {
        return Err("line 1: the header is not `crate<TAB>layer<TAB>pure<TAB>parses`".to_string());
    }
    let mut layers: Vec<Layer> = Vec::new();
    for (index, raw) in lines {
        let line = index + 1;
        let Some(content) = raw.strip_suffix('\n') else {
            return Err(format!(
                "line {line}: the last line does not end with a line break"
            ));
        };
        let fields: Vec<&str> = content.split('\t').collect();
        let [name, kind, pure, parses] = fields.as_slice() else {
            return Err(format!("line {line}: {} fields, not 4", fields.len()));
        };
        if name.is_empty() {
            return Err(format!("line {line}: no crate"));
        }
        let kind = match *kind {
            "core" => LayerKind::Core,
            "optional" => LayerKind::Optional,
            "tool" => LayerKind::Tool,
            other => {
                return Err(format!(
                    "line {line}: the layer {other:?} is not core, optional or tool"
                ));
            }
        };
        let pure = match *pure {
            "yes" => true,
            "-" => false,
            other => {
                return Err(format!(
                    "line {line}: the mark {other:?} in the column pure is not yes or -"
                ));
            }
        };
        let parses = match *parses {
            "parser" => Some(Parses::Parser),
            "decoder" => Some(Parses::Decoder),
            "-" => None,
            other => {
                return Err(format!(
                    "line {line}: the mark {other:?} in the column parses is not parser, decoder or -"
                ));
            }
        };
        if layers.iter().any(|layer| layer.name == *name) {
            return Err(format!("line {line}: `{name}` has a second row"));
        }
        layers.push(Layer {
            line,
            name: (*name).to_string(),
            kind,
            pure,
            parses,
        });
    }
    Ok(layers)
}

/// The text of a file, which is at most as long as a manifest may be.
fn read_capped(path: &Path) -> Result<String, String> {
    let length = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if length > crate::toml::MAX_TEXT as u64 {
        return Err(format!("more than {} bytes", crate::toml::MAX_TEXT));
    }
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

fn read(root: &Path, path: &str) -> Result<String, XtaskError> {
    read_capped(&root.join(path)).map_err(|e| environment(format!("{path}: {e}")))
}

/// The build script of the package in `directory`, named as `shown`.
fn build_script(directory: &Path, shown: &str, build: &Build) -> Option<Script> {
    let name = match build {
        Build::Off => return None,
        Build::Script(path) => path.as_str(),
        Build::Default => "build.rs",
    };
    let path = directory.join(name);
    if *build == Build::Default && !path.is_file() {
        return None;
    }
    Some(Script {
        path: if shown.is_empty() {
            name.to_string()
        } else {
            format!("{shown}/{name}")
        },
        text: read_capped(&path).ok(),
    })
}

/// A member of the workspace: the package in `directory`, a path relative
/// to the root, empty for the root itself.
fn member(root: &Path, directory: &str, manifest: Manifest) -> Result<Package, XtaskError> {
    let manifest_path = if directory.is_empty() {
        "Cargo.toml".to_string()
    } else {
        format!("{directory}/Cargo.toml")
    };
    let Some(name) = manifest.name.clone() else {
        return Err(environment(format!("{manifest_path}: no `package.name`")));
    };
    let script = build_script(&root.join(directory), directory, &manifest.build);
    Ok(Package {
        name,
        manifest_path,
        manifest,
        build_script: script,
    })
}

/// Where cargo unpacks the crates of its registries: `registry/src` below
/// `CARGO_HOME`, otherwise below `.cargo` in the home directory (The Cargo
/// Book, "Cargo Home").
fn registry_sources() -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let home = match set("CARGO_HOME") {
        Some(home) => PathBuf::from(home),
        None => PathBuf::from(set("HOME")?).join(".cargo"),
    };
    Some(home.join("registry/src"))
}

/// The manifest of an external crate: that of a path dependency some member
/// declares under its name, otherwise the one cargo unpacked below
/// `registry`, which is [`registry_sources`].
fn external(
    root: &Path,
    facts: &DepsFacts,
    registry: Option<&Path>,
    name: &str,
    version: &str,
) -> Result<Package, String> {
    let plain =
        |text: &str| !text.is_empty() && !text.contains(['/', '\\']) && text != "." && text != "..";
    if !plain(name) || !plain(version) {
        return Err("its name or version is no name of a directory".to_string());
    }
    let mut candidates = Vec::new();
    let from_root = facts
        .workspace
        .declarations
        .iter()
        .map(|d| (root.to_path_buf(), d));
    let from_members = facts.members.iter().flat_map(|member| {
        let directory = root
            .join(&member.manifest_path)
            .parent()
            .map_or_else(|| root.to_path_buf(), Path::to_path_buf);
        member
            .manifest
            .declarations
            .iter()
            .map(move |d| (directory.clone(), d))
    });
    for (directory, declaration) in from_root.chain(from_members) {
        if let (true, Some(path)) = (declaration.package == name, &declaration.path) {
            candidates.push(directory.join(path));
        }
    }
    if let Some(registry) = registry
        && let Ok(entries) = std::fs::read_dir(registry)
    {
        let mut indexes: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        indexes.sort();
        candidates.extend(
            indexes
                .into_iter()
                .map(|index| index.join(format!("{name}-{version}"))),
        );
    }
    let Some(directory) = candidates
        .into_iter()
        .find(|directory| directory.join("Cargo.toml").is_file())
    else {
        return Err(match registry {
            Some(registry) => format!("no manifest below {}", registry.display()),
            None => "neither CARGO_HOME nor HOME is set".to_string(),
        });
    };
    let path = directory.join("Cargo.toml");
    let shown = path.display().to_string();
    let text = read_capped(&path).map_err(|e| format!("{shown}: {e}"))?;
    let manifest = manifest::parse(&text).map_err(|e| format!("{shown}: {e}"))?;
    if manifest.name.as_deref() != Some(name) {
        return Err(format!("{shown} is the manifest of another package"));
    }
    let script = build_script(
        &directory,
        &directory.display().to_string(),
        &manifest.build,
    );
    Ok(Package {
        name: name.to_string(),
        manifest_path: shown,
        manifest,
        build_script: script,
    })
}

/// The deepest directory below a member that is searched for source files.
const MAX_SOURCE_DEPTH: usize = 64;

/// The `.rs` files below `directory`, without `target`, hidden directories,
/// symbolic links and the directories of other members.
fn sources(
    root: &Path,
    directory: &str,
    others: &BTreeSet<&str>,
    depth: usize,
    into: &mut Vec<Source>,
) -> Result<(), XtaskError> {
    if depth > MAX_SOURCE_DEPTH {
        return Err(environment(format!(
            "{directory}: directories nested deeper than {MAX_SOURCE_DEPTH}"
        )));
    }
    let full = root.join(directory);
    let entries = std::fs::read_dir(&full).map_err(|e| environment(format!("{directory}: {e}")))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| environment(format!("{directory}: {e}")))?;
        let kind = entry
            .file_type()
            .map_err(|e| environment(format!("{directory}: {e}")))?;
        if let Some(name) = entry.file_name().to_str() {
            names.push((name.to_string(), kind));
        }
    }
    names.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, kind) in names {
        let path = if directory.is_empty() {
            name.clone()
        } else {
            format!("{directory}/{name}")
        };
        if kind.is_dir() {
            if name != "target" && !name.starts_with('.') && !others.contains(path.as_str()) {
                sources(root, &path, others, depth + 1, into)?;
            }
        } else if kind.is_file() && name.ends_with(".rs") {
            let text = read(root, &path)?;
            into.push(Source { path, text });
        }
    }
    Ok(())
}

/// What the `cargo-deny` on `PATH` says its version is: the last word of
/// the first line of `cargo-deny --version`.
fn installed_deny() -> Deny {
    let program = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|directory| directory.join(DENY_TOOL))
            .find(|candidate| candidate.is_file())
    });
    let Some(program) = program else {
        return Deny::Missing;
    };
    let output = std::process::Command::new(&program)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output();
    let output = match output {
        Ok(output) => output,
        Err(error) => return Deny::Unreadable(format!("{}: {error}", program.display())),
    };
    if !output.status.success() {
        return Deny::Unreadable(format!(
            "`{} --version` ended with {}",
            program.display(),
            output.status
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    match text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().last())
    {
        Some(version) => Deny::Version(version.to_string()),
        None => Deny::Unreadable(format!("`{} --version` printed nothing", program.display())),
    }
}

/// Gathers the facts below `root`.
///
/// # Errors
///
/// A file the gate needs is missing or is not in its format.
pub fn facts(root: &Path) -> Result<DepsFacts, XtaskError> {
    let parse_manifest = |path: &str| {
        manifest::parse(&read(root, path)?).map_err(|e| environment(format!("{path}: {e}")))
    };
    let lock = lock::parse(&read(root, LOCK_FILE)?)
        .map_err(|e| environment(format!("{LOCK_FILE}: {e}")))?;
    let root_manifest = parse_manifest("Cargo.toml")?;
    let workspace = root_manifest.workspace.clone().unwrap_or_default();
    let mut members = Vec::new();
    if root_manifest.name.is_some() {
        members.push(member(root, "", root_manifest)?);
    }
    for directory in &workspace.members {
        let inside = !directory.is_empty()
            && Path::new(directory)
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)));
        if !inside || directory.contains(['*', '?', '[']) {
            return Err(environment(format!(
                "Cargo.toml: the workspace member {directory:?} is not a plain path below the root; this gate reads no patterns"
            )));
        }
        let directory = directory.trim_end_matches('/');
        let manifest = parse_manifest(&format!("{directory}/Cargo.toml"))?;
        members.push(member(root, directory, manifest)?);
    }
    let list = deplist::parse(&read(root, LIST_FILE)?)
        .map_err(|e| environment(format!("{LIST_FILE}: {e}")))?;
    let layers = parse_layers(&read(root, LAYERS_FILE)?)
        .map_err(|e| environment(format!("{LAYERS_FILE}: {e}")))?;
    let mut plans: Vec<(String, Option<String>)> = Vec::new();
    for row in &list.crates {
        let Some(phase) = plan_phase(&row.plan) else {
            continue;
        };
        if plans.iter().any(|(name, _)| name == phase) {
            continue;
        }
        let path = format!("docs/phases/{phase}-plan.md");
        let text = match std::fs::read_to_string(root.join(&path)) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(environment(format!("{path}: {error}"))),
        };
        plans.push((phase.to_string(), text));
    }
    let order = match std::fs::read_to_string(root.join(PLAN_FILE)) {
        Ok(text) => Some(parse_order(&text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(environment(format!("{PLAN_FILE}: {error}"))),
    };
    let mut facts = DepsFacts {
        lock,
        workspace,
        members,
        externals: Vec::new(),
        list,
        layers,
        sources: Vec::new(),
        plans,
        deny: Deny::Missing,
        order,
    };
    let names: BTreeSet<&str> = facts.members.iter().map(|m| m.name.as_str()).collect();
    let mut externals: Vec<External> = Vec::new();
    let registry = registry_sources();
    for package in &facts.lock.packages {
        let known = externals
            .iter()
            .any(|e| e.name == package.name && e.version == package.version);
        if names.contains(package.name.as_str()) || known {
            continue;
        }
        externals.push(External {
            name: package.name.clone(),
            version: package.version.clone(),
            package: external(
                root,
                &facts,
                registry.as_deref(),
                &package.name,
                &package.version,
            ),
        });
    }
    if !externals.is_empty() {
        let directories: Vec<&str> = facts
            .members
            .iter()
            .map(|m| m.manifest_path.strip_suffix("/Cargo.toml").unwrap_or(""))
            .collect();
        let mut found = Vec::new();
        for directory in &directories {
            let others: BTreeSet<&str> = directories
                .iter()
                .copied()
                .filter(|other| other != directory)
                .collect();
            sources(root, directory, &others, 0, &mut found)?;
        }
        facts.sources = found;
        facts.deny = installed_deny();
    }
    facts.externals = externals;
    Ok(facts)
}

/// The report of the tree below `root`.
///
/// # Errors
///
/// As [`facts`].
pub fn report(root: &Path) -> Result<Report, XtaskError> {
    let mut report = check(&facts(root)?);
    report.findings.extend(crate::data::findings(root)?);
    Ok(report)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;
    use crate::deplist::CrateRow;
    use crate::deplist::tests::{ROW, list};

    const DENY_ROW: &str = "| `cargo-deny` | 0.22.3 | checks | MIT | U18 | no | `xtask deps` |";
    const LOCK: &str = "version = 4\n\n[[package]]\nname = \"engine\"\nversion = \"0.1.0\"\ndependencies = [\n \"leaf\",\n]\n\n[[package]]\nname = \"gpu\"\nversion = \"1.2.3\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"00\"\n\n[[package]]\nname = \"leaf\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"pdf-gpu\"\nversion = \"0.1.0\"\n";
    const HEAD: &str = "publish = false\nlicense = \"MIT\"\n";

    fn member(name: &str, body: &str) -> Package {
        let text = format!("[package]\nname = \"{name}\"\n{body}");
        Package {
            name: name.to_string(),
            manifest_path: format!("crates/{name}/Cargo.toml"),
            manifest: manifest::parse(&text).unwrap(),
            build_script: None,
        }
    }

    fn external(name: &str, version: &str, body: &str) -> External {
        let text = format!("[package]\nname = \"{name}\"\n{body}");
        External {
            name: name.to_string(),
            version: version.to_string(),
            package: Ok(Package {
                name: name.to_string(),
                manifest_path: format!("/registry/{name}-{version}/Cargo.toml"),
                manifest: manifest::parse(&text).unwrap(),
                build_script: None,
            }),
        }
    }

    fn layer(line: usize, name: &str, kind: LayerKind) -> Layer {
        Layer {
            line,
            name: name.to_string(),
            kind,
            pure: false,
            parses: None,
        }
    }

    fn source(path: &str, text: &str) -> Source {
        Source {
            path: path.to_string(),
            text: text.to_string(),
        }
    }

    /// A workspace of two core crates and one optional crate that wraps the
    /// one external crate, which is listed in full.
    fn good() -> DepsFacts {
        DepsFacts {
            lock: lock::parse(LOCK).unwrap(),
            workspace: Workspace::default(),
            members: vec![
                member(
                    "engine",
                    &format!("{HEAD}[dependencies]\nleaf = {{ path = \"../leaf\" }}\n"),
                ),
                member("leaf", HEAD),
                member(
                    "pdf-gpu",
                    &format!(
                        "{HEAD}[dependencies]\ngpu = {{ version = \"1\", default-features = false }}\n"
                    ),
                ),
            ],
            externals: vec![external(
                "gpu",
                "1.2.3",
                "license = \"MIT OR Apache-2.0\"\n",
            )],
            list: deplist::parse(&list(&[ROW], &[DENY_ROW])).unwrap(),
            layers: vec![
                layer(2, "engine", LayerKind::Core),
                layer(3, "leaf", LayerKind::Core),
                layer(4, "pdf-gpu", LayerKind::Optional),
            ],
            sources: vec![
                source(
                    "crates/pdf-gpu/src/backend.rs",
                    "use gpu::Device;\nfn f() { gpu::init(); }\n",
                ),
                source(
                    "crates/pdf-gpu/src/lib.rs",
                    "mod backend;\n// gpu::x in a comment\nfn g() { backend::gpu::x(); let gpu = \"gpu::y\"; }\n",
                ),
            ],
            plans: vec![("E9".to_string(), Some("7.1 The crate gpu.\n".to_string()))],
            deny: Deny::Version("0.22.3".to_string()),
            order: Some(vec![
                (3, "leaf".to_string()),
                (4, "pdf-gpu".to_string()),
                (5, "engine".to_string()),
            ]),
        }
    }

    /// The same workspace without the external crate.
    fn bare() -> DepsFacts {
        let mut facts = good();
        facts.lock.packages.retain(|package| package.name != "gpu");
        facts.externals.clear();
        facts.members[2] = member("pdf-gpu", HEAD);
        facts.list = deplist::parse(&list(&[], &[DENY_ROW])).unwrap();
        facts.sources.clear();
        facts.plans.clear();
        facts.deny = Deny::Missing;
        facts
    }

    fn shown(facts: &DepsFacts) -> Vec<String> {
        check(facts)
            .findings
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    fn row(change: impl Fn(&mut CrateRow)) -> DepsFacts {
        let mut facts = good();
        change(&mut facts.list.crates[0]);
        facts
    }

    // spec: rules:dependencies:20 rules:dependencies:21 rules:dependencies:22
    // CLAUDE.md, "Dependencies": a strong reason is one of "1. Getting it
    // wrong is a security failure", "2. It is the only way to reach a
    // platform interface", "3. It is a large, externally defined data set or
    // algorithm". A row of class 1, of class 2, and of class 3 with its
    // estimate is accepted.
    #[test]
    fn a_listed_crate_of_each_reason_class_is_accepted() {
        assert_eq!(shown(&good()), [] as [&str; 0]);
        assert_eq!(
            shown(&row(|row| row.class = "1".to_string())),
            [] as [&str; 0]
        );
        let three = row(|row| {
            row.class = "3".to_string();
            row.estimate = "four months".to_string();
        });
        assert_eq!(shown(&three), [] as [&str; 0]);
        assert_eq!(shown(&bare()), [] as [&str; 0]);
    }

    // spec: rules:never-broken:18 rules:dependencies:1 rules:dependencies:6
    // CLAUDE.md, rule 6: "**As few dependencies as possible.**";
    // "Dependencies": "Every crate in `Cargo.lock` counts"; "The goal is a
    // number small enough to audit by hand." The report counts the packages
    // of the lock file and those that are not workspace members.
    #[test]
    fn the_report_counts_external_crates_and_packages() {
        let report = check(&good());
        assert_eq!((report.external, report.packages), (1, 4));
        assert_eq!(report.lines(), ["external crates: 1", "packages: 4"]);
        let report = check(&bare());
        assert_eq!((report.external, report.packages), (0, 3));
        assert_eq!(report.lines(), ["external crates: 0", "packages: 3"]);
        // A path dependency from outside the workspace has no `source` line
        // and is external all the same.
        let mut facts = bare();
        facts.lock = lock::parse(&format!(
            "{LOCK}\n[[package]]\nname = \"outside\"\nversion = \"0.1.0\"\n"
        ))
        .unwrap();
        let report = check(&facts);
        assert_eq!((report.external, report.packages), (2, 5));
    }

    // spec: rules:dependencies:3 plan:4:3 plan:4:32
    // CLAUDE.md, "Dependencies": "`cargo xtask deps` rejects any crate that
    // is not on that list"; docs/plan.md, section 4, E0 exit: "no crate
    // outside `docs/dependencies.md` is in `Cargo.lock`". Phase plan E0,
    // 4.9 "Unlisted crate": `DP001`.
    #[test]
    fn dp001_an_external_crate_without_a_row() {
        let mut facts = good();
        facts.list.crates.clear();
        assert_eq!(
            shown(&facts),
            [
                "DP001 Cargo.lock:10: `gpu 1.2.3` is in the lock file and has no row in docs/dependencies.md"
            ]
        );
        // A row of another version is not a row of this one.
        let other = row(|row| row.version = "1.2.4".to_string());
        assert_eq!(
            shown(&other),
            [
                "DP001 Cargo.lock:10: `gpu 1.2.3` is in the lock file and has no row in docs/dependencies.md",
                "DP002 docs/dependencies.md:11: `gpu 1.2.4` has a row and is no external crate of the lock file",
            ]
        );
    }

    // spec: rules:dependencies:3
    // CLAUDE.md, "Dependencies": the list and the lock file are compared in
    // both directions (phase plan E0, 4.2 and 4.9: `DP002`): a row whose
    // crate the lock file does not hold, or holds as a workspace member.
    #[test]
    fn dp002_a_row_without_an_external_crate() {
        let mut facts = bare();
        facts.list = good().list;
        facts.plans = good().plans;
        assert_eq!(
            shown(&facts),
            [
                "DP002 docs/dependencies.md:11: `gpu 1.2.3` has a row and is no external crate of the lock file"
            ]
        );
        let mut facts = bare();
        facts.list = good().list;
        facts.plans = vec![("E9".to_string(), Some("leaf".to_string()))];
        facts.list.crates[0].name = "leaf".to_string();
        facts.list.crates[0].version = "0.1.0".to_string();
        assert_eq!(
            shown(&facts),
            [
                "DP002 docs/dependencies.md:11: `leaf 0.1.0` has a row and is no external crate of the lock file"
            ]
        );
    }

    // spec: rules:tdd:42 rules:dependencies:23 plan:4:31
    // CLAUDE.md, "Test-driven development": "`cargo-deny` is installed with
    // the first approved external crate and then runs"; phase plan E0, 2.1:
    // `DP003`, "an external crate in `Cargo.lock` while `cargo-deny` is not
    // installed at its pinned version". Without an external crate nothing
    // asks for the tool.
    #[test]
    fn dp003_an_external_crate_without_the_pinned_cargo_deny() {
        let with = |deny: Deny| {
            let mut facts = good();
            facts.deny = deny;
            shown(&facts)
        };
        assert_eq!(
            with(Deny::Missing),
            [
                "DP003 Cargo.lock:10: an external crate is in the lock file and `cargo-deny` is not installed (pinned: 0.22.3)"
            ]
        );
        assert_eq!(
            with(Deny::Version("0.22.2".to_string())),
            [
                "DP003 Cargo.lock:10: an external crate is in the lock file and `cargo-deny` is 0.22.2, not the pinned 0.22.3"
            ]
        );
        assert_eq!(
            with(Deny::Version("0.22.30".to_string())),
            [
                "DP003 Cargo.lock:10: an external crate is in the lock file and `cargo-deny` is 0.22.30, not the pinned 0.22.3"
            ]
        );
        assert_eq!(
            with(Deny::Unreadable("ended with 1".to_string())),
            [
                "DP003 Cargo.lock:10: an external crate is in the lock file and the version of `cargo-deny` cannot be read: ended with 1"
            ]
        );
        let mut unpinned = good();
        unpinned.list.tools.clear();
        assert_eq!(
            shown(&unpinned),
            [
                "DP003 Cargo.lock:10: an external crate is in the lock file and docs/dependencies.md pins no version of `cargo-deny`"
            ]
        );
        let mut none = bare();
        none.list.tools.clear();
        assert_eq!(shown(&none), [] as [&str; 0]);
    }

    // spec: rules:dependencies:9 rules:dependencies:22 rules:never-broken:19
    // CLAUDE.md, "Dependencies": "- A strong reason is one of:" the three
    // classes. Phase plan E0, 2.1 and 4.9: `DP004` for a row of class 0, of
    // class 4, without a class, and of class 3 without an estimate.
    #[test]
    fn dp004_a_row_without_a_valid_reason_class() {
        let class = |class: &str| shown(&row(|row| row.class = class.to_string()));
        assert_eq!(
            class("0"),
            ["DP004 docs/dependencies.md:11: `gpu`: the reason class \"0\" is not 1, 2 or 3"]
        );
        assert_eq!(
            class("4"),
            ["DP004 docs/dependencies.md:11: `gpu`: the reason class \"4\" is not 1, 2 or 3"]
        );
        assert_eq!(
            class(""),
            ["DP004 docs/dependencies.md:11: `gpu`: the reason class \"\" is not 1, 2 or 3"]
        );
        assert_eq!(
            class("3"),
            [
                "DP004 docs/dependencies.md:11: `gpu`: reason class 3 without an estimate of the effort to write it here"
            ]
        );
        for other in ["12", "2 ", "two", "1,2", "03"] {
            assert_eq!(class(other).len(), 1, "{other:?}");
        }
    }

    // spec: rules:dependencies:10 rules:dependencies:25
    // CLAUDE.md, "Dependencies": "what it is needed for; why we cannot write
    // it, with an" estimate; its licence; its tree; size and build time;
    // unsafe or non-Rust code; who maintains it; how it would be removed. A
    // row that lacks one of the eight is a finding, and so is each of two.
    #[test]
    fn dp004_a_row_that_lacks_one_of_the_eight_fields() {
        type Field = fn(&mut CrateRow) -> &mut String;
        let cases: [(&str, Field); 8] = [
            ("Needed for", |row| &mut row.needed_for),
            ("Why not written here", |row| &mut row.why_not),
            ("Licence", |row| &mut row.licence),
            ("Tree", |row| &mut row.tree),
            ("Size and build time", |row| &mut row.size),
            ("Unsafe or non-Rust code", |row| &mut row.unsafe_code),
            ("Maintainer", |row| &mut row.maintainer),
            ("Removal", |row| &mut row.removal),
        ];
        for (name, field) in cases {
            assert_eq!(
                shown(&row(|row| field(row).clear())),
                [format!(
                    "DP004 docs/dependencies.md:11: `gpu`: the field \"{name}\" is empty"
                )]
            );
        }
        let two = row(|row| {
            row.tree.clear();
            row.removal.clear();
        });
        assert_eq!(
            shown(&two),
            [
                "DP004 docs/dependencies.md:11: `gpu`: the field \"Tree\" is empty",
                "DP004 docs/dependencies.md:11: `gpu`: the field \"Removal\" is empty",
            ]
        );
        // A row is held to the fields whether or not the lock file has its
        // crate.
        let mut gone = bare();
        gone.list = two.list.clone();
        gone.plans = two.plans.clone();
        assert_eq!(shown(&gone).len(), 3);
    }

    // spec: rules:dependencies:10
    // CLAUDE.md, "Dependencies": "Before adding one, write into the phase
    // plan, and have the reviewing" subagent attack. The row names the phase
    // and the section of its plan, the plan file exists, and it names the
    // crate.
    #[test]
    fn dp004_a_row_whose_plan_section_does_not_hold() {
        let plan = |cell: &str| shown(&row(|row| row.plan = cell.to_string()));
        for cell in ["", "E9", "E9 7.1 x", "../E9 7.1", "E9  7.1", " 7.1"] {
            assert_eq!(
                plan(cell),
                [format!(
                    "DP004 docs/dependencies.md:11: `gpu`: the plan section {cell:?} is not `<phase> <section>`"
                )]
            );
        }
        let mut absent = good();
        absent.plans = vec![("E9".to_string(), None)];
        assert_eq!(
            shown(&absent),
            ["DP004 docs/dependencies.md:11: `gpu`: docs/phases/E9-plan.md does not exist"]
        );
        let mut unknown = good();
        unknown.plans.clear();
        assert_eq!(
            shown(&unknown),
            ["DP004 docs/dependencies.md:11: `gpu`: docs/phases/E9-plan.md does not exist"]
        );
        let mut silent = good();
        silent.plans = vec![(
            "E9".to_string(),
            Some("7.1 A crate for the GPU.".to_string()),
        )];
        assert_eq!(
            shown(&silent),
            [
                "DP004 docs/dependencies.md:11: `gpu`: docs/phases/E9-plan.md does not name the crate"
            ]
        );
    }

    // spec: rules:dependencies:11 rules:dependencies:2 rules:never-broken:19
    // CLAUDE.md, "Dependencies": "Then ask the user. No approval, no
    // dependency."; the list holds each crate "with the reason and the
    // date". A row without a date of approval, or without the number of the
    // decision, is a finding.
    #[test]
    fn dp004_a_row_without_an_approval() {
        for date in [
            "",
            "soon",
            "2027-13-01",
            "2027-1-5",
            "2027-01-05 ",
            "05.01.2027",
        ] {
            assert_eq!(
                shown(&row(|row| row.approved = date.to_string())),
                [format!(
                    "DP004 docs/dependencies.md:11: `gpu`: the approval date {date:?} is not a date YYYY-MM-DD"
                )]
            );
        }
        assert_eq!(
            shown(&row(|row| row.decision.clear())),
            ["DP004 docs/dependencies.md:11: `gpu`: the field \"Decision\" is empty"]
        );
    }

    // spec: rules:dependencies:13 rules:dependencies:16
    // CLAUDE.md, "Dependencies": "Turn off default features and enable only
    // what is used."; test-only tools "follow the same rule". Phase plan E0,
    // 2.1: `DP005`, "an external dependency declared without
    // `default-features = false`", in each of the three tables.
    #[test]
    fn dp005_an_external_dependency_with_default_features() {
        let declared = |tables: &str| {
            let mut facts = good();
            facts.members[2] = member("pdf-gpu", &format!("{HEAD}{tables}"));
            shown(&facts)
        };
        let finding = |line: usize| {
            format!(
                "DP005 crates/pdf-gpu/Cargo.toml:{line}: the external dependency `gpu` is declared without `default-features = false`"
            )
        };
        assert_eq!(declared("[dependencies]\ngpu = \"1\"\n"), [finding(6)]);
        assert_eq!(
            declared("[dependencies]\ngpu = { version = \"1\", default-features = true }\n"),
            [finding(6)]
        );
        assert_eq!(declared("[dev-dependencies]\ngpu = \"1\"\n"), [finding(6)]);
        assert_eq!(
            declared("[build-dependencies]\ngpu = \"1\"\n"),
            [finding(6)]
        );
        assert_eq!(
            declared("[target.'cfg(unix)'.dependencies]\ngpu = \"1\"\n"),
            [finding(6)]
        );
        // The key may be another name than the package.
        assert_eq!(
            declared("[dependencies]\ng = { package = \"gpu\", version = \"1\" }\n"),
            [finding(6)]
        );
        assert_eq!(
            declared("[dev-dependencies]\ngpu = { version = \"1\", default-features = false }\n"),
            [] as [&str; 0]
        );
        // A member needs no such key.
        assert_eq!(
            declared(
                "[dependencies]\ngpu = { version = \"1\", default-features = false }\nleaf = { path = \"../leaf\" }\n"
            ),
            [] as [&str; 0]
        );
    }

    // spec: rules:dependencies:13
    // CLAUDE.md, "Dependencies": "Turn off default features and enable only
    // what is used." The Cargo Book, "Workspaces": a member that inherits a
    // dependency takes `default-features` from `[workspace.dependencies]`
    // unless it sets the key itself.
    #[test]
    fn dp005_an_inherited_dependency_with_default_features() {
        let inherited = |workspace: &str, member_line: &str| {
            let mut facts = good();
            facts.workspace = manifest::parse(&format!("[workspace.dependencies]\n{workspace}\n"))
                .unwrap()
                .workspace
                .unwrap();
            facts.members[2] = member("pdf-gpu", &format!("{HEAD}[dependencies]\n{member_line}\n"));
            shown(&facts)
        };
        assert_eq!(
            inherited(
                "gpu = { version = \"1\", default-features = false }",
                "gpu = { workspace = true }"
            ),
            [] as [&str; 0]
        );
        assert_eq!(
            inherited("gpu = \"1\"", "gpu.workspace = true"),
            [
                "DP005 Cargo.toml:2: the external dependency `gpu` is declared without `default-features = false`"
            ]
        );
        assert_eq!(
            inherited(
                "gpu = { version = \"1\", default-features = false }",
                "gpu = { workspace = true, default-features = true }"
            ),
            [
                "DP005 crates/pdf-gpu/Cargo.toml:6: the external dependency `gpu` is declared without `default-features = false`"
            ]
        );
        assert_eq!(
            inherited(
                "other = { version = \"1\", default-features = false }",
                "gpu.workspace = true"
            ),
            [
                "DP005 crates/pdf-gpu/Cargo.toml:6: the dependency `gpu` is inherited and the workspace does not declare it"
            ]
        );
        // A renamed package is known by the workspace's `package` key.
        assert_eq!(
            inherited(
                "g = { package = \"gpu\", version = \"1\" }",
                "g.workspace = true"
            ),
            [
                "DP005 Cargo.toml:2: the external dependency `gpu` is declared without `default-features = false`"
            ]
        );
    }

    // spec: rules:dependencies:14
    // CLAUDE.md, "Dependencies": "Put the dependency behind a Cargo feature
    // when only some users need it (GPU, OCR, conversion)," so that the core
    // crates build with none. Phase plan E0, 2.1: `DP005`, "a crate marked
    // core in `tools/xtask/layers.tsv` that resolves to an external crate".
    #[test]
    fn dp005_a_core_crate_that_resolves_to_an_external_crate() {
        let engine = |body: &str| {
            let mut facts = good();
            facts.members[0] = member("engine", &format!("{HEAD}{body}"));
            shown(&facts)
        };
        let off = "{ version = \"1\", default-features = false";
        let finding = |path: &str, line: usize| {
            format!(
                "DP005 {path}:{line}: the external crate `gpu` is built with the default features of a crate marked core in tools/xtask/layers.tsv"
            )
        };
        // Directly, also as a build dependency.
        assert_eq!(
            engine(&format!("[dependencies]\ngpu = {off} }}\n")),
            [finding("crates/engine/Cargo.toml", 6)]
        );
        assert_eq!(
            engine(&format!("[build-dependencies]\ngpu = {off} }}\n")),
            [finding("crates/engine/Cargo.toml", 6)]
        );
        // Not as a dev-dependency, and not behind a feature that is off.
        assert_eq!(
            engine(&format!("[dev-dependencies]\ngpu = {off} }}\n")),
            [] as [&str; 0]
        );
        assert_eq!(
            engine(&format!(
                "[dependencies]\ngpu = {off}, optional = true }}\n[features]\ngpu-backend = [\"dep:gpu\"]\n"
            )),
            [] as [&str; 0]
        );
        assert_eq!(
            engine(&format!(
                "[dependencies]\ngpu = {off}, optional = true }}\n"
            )),
            [] as [&str; 0]
        );
        // Behind a default feature, in each of the forms a feature takes.
        for features in [
            "default = [\"dep:gpu\"]",
            "default = [\"gpu\"]",
            "default = [\"fast\"]\nfast = [\"backend\"]\nbackend = [\"dep:gpu\"]",
            "default = [\"gpu/std\"]",
            "default = [\"gpu?/std\"]",
        ] {
            assert_eq!(
                engine(&format!(
                    "[dependencies]\ngpu = {off}, optional = true }}\n[features]\n{features}\n"
                )),
                [finding("crates/engine/Cargo.toml", 6)],
                "{features}"
            );
        }
        // Through a member that is not marked core.
        assert_eq!(
            engine("[dependencies]\npdf-gpu = { path = \"../pdf-gpu\" }\n"),
            [finding("crates/pdf-gpu/Cargo.toml", 6)]
        );
        // Through a member's feature that the core crate switches on.
        let through = |engine_dependency: &str| {
            let mut facts = good();
            facts.members[0] = member(
                "engine",
                &format!("{HEAD}[dependencies]\n{engine_dependency}\n"),
            );
            facts.members[2] = member(
                "pdf-gpu",
                &format!(
                    "{HEAD}[dependencies]\ngpu = {off}, optional = true }}\n[features]\ndefault = [\"on\"]\non = [\"dep:gpu\"]\nother = []\n"
                ),
            );
            shown(&facts)
        };
        assert_eq!(
            through("pdf-gpu = { path = \"../pdf-gpu\" }"),
            [finding("crates/pdf-gpu/Cargo.toml", 6)]
        );
        assert_eq!(
            through("pdf-gpu = { path = \"../pdf-gpu\", default-features = false }"),
            [] as [&str; 0]
        );
        assert_eq!(
            through(
                "pdf-gpu = { path = \"../pdf-gpu\", default-features = false, features = [\"other\"] }"
            ),
            [] as [&str; 0]
        );
        assert_eq!(
            through(
                "pdf-gpu = { path = \"../pdf-gpu\", default-features = false, features = [\"on\"] }"
            ),
            [finding("crates/pdf-gpu/Cargo.toml", 6)]
        );
    }

    // spec: rules:dependencies:14
    // Phase plan E0, 2.1: `DP005` reads which crates are core from
    // `tools/xtask/layers.tsv`; a workspace package the file does not name
    // is judged by nobody, and a row for a package that does not exist is
    // stale.
    #[test]
    fn dp005_the_layers_file_names_every_workspace_package_and_no_other() {
        let mut facts = good();
        facts.layers.remove(1);
        facts.layers.push(layer(9, "gone", LayerKind::Tool));
        assert_eq!(
            shown(&facts),
            [
                "DP005 tools/xtask/layers.tsv: the workspace package `leaf` has no row",
                "DP005 tools/xtask/layers.tsv:9: `gone` is no workspace package",
            ]
        );
    }

    // spec: rules:dependencies:14 plan:3.14:42
    // The format of tools/xtask/layers.tsv (phase plan E0, 2.1, `DP005`): a
    // header and one row per workspace package with its layer; phase plan
    // E1, 6.12: a third column `pure`, `yes` or `-`. Added when E0a closed
    // (rule 9, "Parsers and decoders … have a fuzz target from the first
    // commit"): a fourth column `parses`, `parser`, `decoder` or `-`, and
    // the header `crate layer pure parses`.
    #[test]
    fn the_layers_file_is_read_strictly() {
        let mut pure = layer(2, "engine", LayerKind::Core);
        pure.pure = true;
        pure.parses = Some(Parses::Parser);
        let mut gpu = layer(3, "pdf-gpu", LayerKind::Optional);
        gpu.parses = Some(Parses::Decoder);
        assert_eq!(
            parse_layers(
                "crate\tlayer\tpure\tparses\nengine\tcore\tyes\tparser\n\
                 pdf-gpu\toptional\t-\tdecoder\nxtask\ttool\t-\t-\n"
            ),
            Ok(vec![pure, gpu, layer(4, "xtask", LayerKind::Tool)])
        );
        assert_eq!(parse_layers("crate\tlayer\tpure\tparses\n"), Ok(Vec::new()));
        let header = "line 1: the header is not `crate<TAB>layer<TAB>pure<TAB>parses`";
        let h = "crate\tlayer\tpure\tparses\n";
        for (text, message) in [
            (String::new(), header),
            ("crate\tkind\tpure\tparses\n".to_string(), header),
            ("crate\tlayer\tpure\n".to_string(), header),
            (
                format!("{h}a\tcore\t-\t-"),
                "line 2: the last line does not end with a line break",
            ),
            (format!("{h}a\n"), "line 2: 1 fields, not 4"),
            (format!("{h}a\tcore\t-\n"), "line 2: 3 fields, not 4"),
            (format!("{h}a\tcore\t-\t-\tx\n"), "line 2: 5 fields, not 4"),
            (
                format!("{h}a\tCore\t-\t-\n"),
                "line 2: the layer \"Core\" is not core, optional or tool",
            ),
            (
                format!("{h}a\tcore\tno\t-\n"),
                "line 2: the mark \"no\" in the column pure is not yes or -",
            ),
            (
                format!("{h}a\tcore\t\t-\n"),
                "line 2: the mark \"\" in the column pure is not yes or -",
            ),
            (
                format!("{h}a\tcore\t-\tyes\n"),
                "line 2: the mark \"yes\" in the column parses is not parser, decoder or -",
            ),
            (
                format!("{h}a\tcore\t-\t\n"),
                "line 2: the mark \"\" in the column parses is not parser, decoder or -",
            ),
            (format!("{h}\tcore\t-\t-\n"), "line 2: no crate"),
            (
                format!("{h}a\tcore\t-\t-\na\ttool\t-\t-\n"),
                "line 3: `a` has a second row",
            ),
        ] {
            assert_eq!(parse_layers(&text), Err(message.to_string()), "{text:?}");
        }
    }

    /// [`good`] with `pdf-env` as a core member, `engine` marked pure, and
    /// `leaf` declaring `pdf-env` under `table` as `line`.
    fn pure_engine(table: &str, line: &str) -> DepsFacts {
        let mut facts = good();
        facts.members[1] = member("leaf", &format!("{HEAD}[{table}]\n{line}\n"));
        facts.members.push(member("pdf-env", HEAD));
        facts.layers.push(layer(5, "pdf-env", LayerKind::Core));
        facts.layers[0].pure = true;
        // The walks below build cycles on purpose; the order is `LY002`'s.
        facts.order = None;
        facts
    }

    // spec: plan:3.14:42
    // Phase plan E1, 6.12 and row plan:3.14:42: "The check `LY001` fails
    // when a crate marked pure has `pdf-env` in its normal dependency
    // closure"; a dependency through an intermediate crate fails too, and
    // the closure is the non-dev one: a dev-dependency does not count.
    #[test]
    fn ly001_a_pure_crate_reaches_pdf_env_through_no_normal_dependency() {
        let path = "pdf-env = { path = \"../pdf-env\" }";
        let through = "LY001 tools/xtask/layers.tsv:2: `engine` is marked pure and `pdf-env` is in its normal dependency closure: engine -> leaf -> pdf-env";
        assert_eq!(shown(&pure_engine("dependencies", path)), [through]);
        assert_eq!(shown(&pure_engine("build-dependencies", path)), [through]);
        assert_eq!(
            shown(&pure_engine(
                "dependencies",
                "pdf-env = { path = \"../pdf-env\", optional = true }"
            )),
            [through]
        );
        assert_eq!(
            shown(&pure_engine("target.'cfg(unix)'.dependencies", path)),
            [through]
        );
        assert_eq!(
            shown(&pure_engine(
                "dependencies",
                "env = { path = \"../pdf-env\", package = \"pdf-env\" }"
            )),
            [through]
        );
        assert_eq!(
            shown(&pure_engine("dev-dependencies", path)),
            [] as [&str; 0]
        );
        assert_eq!(
            shown(&pure_engine("target.'cfg(unix)'.dev-dependencies", path)),
            [] as [&str; 0]
        );

        // Directly, and marked pure at another line.
        let mut facts = pure_engine("dev-dependencies", path);
        facts.members[0] = member(
            "engine",
            &format!("{HEAD}[dependencies]\nleaf = {{ path = \"../leaf\" }}\n{path}\n"),
        );
        assert_eq!(
            shown(&facts),
            [
                "LY001 tools/xtask/layers.tsv:2: `engine` is marked pure and `pdf-env` is in its normal dependency closure: engine -> pdf-env"
            ]
        );
        facts.layers[0].pure = false;
        assert_eq!(shown(&facts), [] as [&str; 0]);
        facts.layers[1].pure = true;
        facts.members[1] = member("leaf", &format!("{HEAD}[dependencies]\n{path}\n"));
        assert_eq!(
            shown(&facts),
            [
                "LY001 tools/xtask/layers.tsv:3: `leaf` is marked pure and `pdf-env` is in its normal dependency closure: leaf -> pdf-env"
            ]
        );

        // A cycle among members ends the walk; the shortest chain is named.
        let mut facts = pure_engine("dependencies", path);
        facts.members[1] = member(
            "leaf",
            &format!(
                "{HEAD}[dependencies]\nengine = {{ path = \"../engine\" }}\nleaf = {{ path = \".\" }}\n"
            ),
        );
        assert_eq!(shown(&facts), [] as [&str; 0]);
        facts.members[0] = member(
            "engine",
            &format!(
                "{HEAD}[dependencies]\nleaf = {{ path = \"../leaf\" }}\npdf-gpu = {{ path = \"../pdf-gpu\" }}\n"
            ),
        );
        facts.members[2] = member("pdf-gpu", &format!("{HEAD}[dependencies]\n{path}\n"));
        facts.members[1] = member(
            "leaf",
            &format!("{HEAD}[dependencies]\npdf-gpu = {{ path = \"../pdf-gpu\" }}\n"),
        );
        assert_eq!(
            shown(&facts),
            [
                "LY001 tools/xtask/layers.tsv:2: `engine` is marked pure and `pdf-env` is in its normal dependency closure: engine -> pdf-gpu -> pdf-env"
            ]
        );
    }

    // spec: rules:conventions:1
    // CLAUDE.md, "Code conventions": "crate names and dependency direction
    // as in plan section 2. A crate depends only on crates listed above
    // it." By decision U11-E1 (docs/deviations.md) the rule holds for normal
    // and build dependencies, and a dev-dependency may name any crate under
    // `tools/`. `good` lists leaf (line 3) and pdf-gpu (4) above engine (5),
    // which depends on leaf.
    #[test]
    fn ly002_a_crate_depends_only_on_crates_listed_above_it() {
        let below =
            "LY002 docs/plan.md:3: `engine` depends on `leaf`, which plan section 2 lists below it";
        let mut facts = good();
        facts.order = Some(vec![
            (3, "engine".to_string()),
            (4, "leaf".to_string()),
            (5, "pdf-gpu".to_string()),
        ]);
        assert_eq!(shown(&facts), [below]);
        for table in ["build-dependencies", "dev-dependencies"] {
            facts.members[0] = member(
                "engine",
                &format!("{HEAD}[{table}]\nleaf = {{ path = \"../leaf\" }}\n"),
            );
            assert_eq!(shown(&facts), [below], "{table}");
        }
        // A dev-dependency on a crate under `tools/` is allowed; a normal
        // one is not.
        facts.members[1].manifest_path = "tools/leaf/Cargo.toml".to_string();
        assert_eq!(shown(&facts), [] as [&str; 0]);
        facts.members[0] = member(
            "engine",
            &format!("{HEAD}[dependencies]\nleaf = {{ path = \"../tools/leaf\" }}\n"),
        );
        assert_eq!(shown(&facts), [below]);
        // Under another name, through `package`.
        facts.members[0] = member(
            "engine",
            &format!("{HEAD}[dependencies]\nl = {{ path = \"../leaf\", package = \"leaf\" }}\n"),
        );
        assert_eq!(shown(&facts), [below]);
        // A crate naming itself is no finding; neither is an external crate.
        let mut facts = good();
        facts.members[1] = member(
            "leaf",
            &format!("{HEAD}[dev-dependencies]\nleaf = {{ path = \".\" }}\n"),
        );
        assert_eq!(shown(&facts), [] as [&str; 0]);
        // A member the list does not name.
        facts.order = Some(vec![(3, "leaf".to_string()), (5, "engine".to_string())]);
        assert_eq!(
            shown(&facts),
            [
                "LY002 docs/plan.md: the workspace package `pdf-gpu` is not in the crate list of plan section 2"
            ]
        );
        // A plan file without the list.
        facts.order = Some(Vec::new());
        assert_eq!(
            shown(&facts),
            ["LY002 docs/plan.md: section 2 has no crate list"]
        );
        // No plan file: nothing to hold the workspace to.
        facts.order = None;
        assert_eq!(shown(&facts), [] as [&str; 0]);
    }

    // spec: rules:conventions:1
    // The crate list of plan section 2 is the first fenced block after its
    // heading: a crate is a line of two spaces and a name; deeper lines
    // continue a description and directory lines name no crate.
    #[test]
    fn the_crate_order_is_read_from_plan_section_2() {
        let plan = "# Plan\n\n## 1. Decisions\n\n```\n  early  not a crate of section 2\n```\n\n## 2. Workspace layout\n\n```\ncrates/\n  pdf-simd        SIMD kernels\n                  with fallback\n  pdf-env         the environment\ntools/\n  testkit         shared\n```\n\n```\n  later  outside the list\n```\n## 3. Engine\n";
        assert_eq!(
            parse_order(plan),
            [
                (13, "pdf-simd".to_string()),
                (15, "pdf-env".to_string()),
                (17, "testkit".to_string()),
            ]
        );
        assert_eq!(
            parse_order("# Plan\n## 2. Workspace layout\nno block\n## 3. Engine\n```\n  x\n```\n"),
            []
        );
        assert_eq!(parse_order(""), []);
        assert_eq!(
            parse_order("## 2. Workspace layout\n```\n  open"),
            [(3, "open".to_string())]
        );
    }

    // spec: rules:dependencies:15
    // CLAUDE.md, "Dependencies": "Wrap each dependency in one module of one
    // crate. Its types never appear in" our public API. Phase plan E0, 2.1:
    // `DP005`, "an external crate's name used in more than one module".
    #[test]
    fn dp005_an_external_crate_named_outside_its_module() {
        let with = |path: &str, text: &str| {
            let mut facts = good();
            facts.sources.push(source(path, text));
            shown(&facts)
        };
        let finding = |path: &str| {
            format!(
                "DP005 {path}: the external crate `gpu` is named outside its module crates/pdf-gpu/src/backend.rs"
            )
        };
        for text in [
            "fn f() { gpu::init(); }",
            "use gpu;",
            "use gpu as g;",
            "use gpu::{a, b};",
            "extern crate gpu;",
            "fn f() -> ::gpu::Device { todo!() }",
            "pub use  gpu :: Device;",
        ] {
            assert_eq!(
                with("crates/engine/src/lib.rs", text),
                [finding("crates/engine/src/lib.rs")],
                "{text}"
            );
        }
        for text in [
            "fn f() { backend::gpu::init(); }",
            "// gpu::init()\nconst S: &str = \"use gpu::x;\";",
            "fn f(gpu: u8) -> u8 { gpu }",
            "use gpus::x; use my_gpu::y;",
            "struct A { gpu: u8 }",
            // `crate` imports only after `extern`.
            "x crate gpu;",
            // A member is no external crate, whatever its key.
            "fn f() { leaf::x(); }",
        ] {
            assert_eq!(
                with("crates/engine/src/lib.rs", text),
                [] as [&str; 0],
                "{text}"
            );
        }
        // The name in the code is the package name with `_` for `-`, or the
        // key the dependency is declared under.
        let mut renamed = good();
        renamed.members[2] = member(
            "pdf-gpu",
            &format!(
                "{HEAD}[dependencies]\ng = {{ package = \"gpu\", version = \"1\", default-features = false }}\n"
            ),
        );
        renamed
            .sources
            .push(source("crates/pdf-gpu/src/other.rs", "use g::Device;"));
        assert_eq!(shown(&renamed), [finding("crates/pdf-gpu/src/other.rs")]);
        // A row that names no module wraps nothing.
        assert_eq!(
            shown(&row(|row| row.wrapped_in.clear())),
            [
                "DP005 docs/dependencies.md:11: `gpu`: the field \"Wrapped in\" is empty",
                "DP005 crates/pdf-gpu/src/backend.rs: the external crate `gpu` is named outside its module (none)",
            ]
        );
    }

    // spec: rules:never-broken:4 rules:dependencies:4 plan:4:31
    // CLAUDE.md, rule 6: admitted dependencies "are permissive only (MIT,
    // Apache-2.0, BSD, Zlib, Unicode)". Phase plan E0, 2.1: `DP006`, "a
    // package in the lock file whose licence expression is not on the
    // permissive list".
    #[test]
    fn dp006_a_package_whose_licence_is_not_permissive() {
        let licensed = |body: &str| {
            let mut facts = good();
            facts.externals[0] = external("gpu", "1.2.3", body);
            shown(&facts)
        };
        assert_eq!(
            licensed("license = \"GPL-3.0-only\"\n"),
            [
                "DP006 /registry/gpu-1.2.3/Cargo.toml: the licence of `gpu`: `GPL-3.0-only` is not on the permissive list"
            ]
        );
        assert_eq!(
            licensed("license = \"MIT AND LGPL-2.1-or-later\"\n"),
            [
                "DP006 /registry/gpu-1.2.3/Cargo.toml: the licence of `gpu`: `LGPL-2.1-or-later` is not on the permissive list"
            ]
        );
        assert_eq!(licensed("license = \"Zlib\"\n"), [] as [&str; 0]);
        assert_eq!(
            licensed(""),
            ["DP006 /registry/gpu-1.2.3/Cargo.toml: `gpu` states no licence expression"]
        );
        assert_eq!(
            licensed("license-file = \"LICENSE\"\n"),
            ["DP006 /registry/gpu-1.2.3/Cargo.toml: `gpu` states no licence expression"]
        );
        assert_eq!(
            licensed("license.workspace = true\n"),
            ["DP006 /registry/gpu-1.2.3/Cargo.toml: `gpu` states no licence expression"]
        );
        let mut unread = good();
        unread.externals[0].package = Err("no manifest below /registry".to_string());
        assert_eq!(
            shown(&unread),
            [
                "DP006 Cargo.lock:10: the licence of `gpu 1.2.3` cannot be read: no manifest below /registry"
            ]
        );
        // An external crate of the lock file that nobody looked for.
        let mut unknown = good();
        unknown.externals.clear();
        assert_eq!(
            shown(&unknown),
            [
                "DP006 Cargo.lock:10: the licence of `gpu 1.2.3` cannot be read: its manifest was not looked for"
            ]
        );
        // Our own packages are packages of the lock file too.
        let mut own = good();
        own.members[1] = member("leaf", "publish = false\nlicense = \"MPL-2.0\"\n");
        assert_eq!(
            shown(&own),
            [
                "DP006 crates/leaf/Cargo.toml: the licence of `leaf`: `MPL-2.0` is not on the permissive list"
            ]
        );
    }

    // spec: rules:dependencies:4 plan:4:31
    // Phase plan E0, 2.1: `DP006`, "a workspace package without `publish =
    // false` or without a `license` field"; CLAUDE.md, rule 10: "**Keep the
    // repository private.**"
    #[test]
    fn dp006_a_workspace_package_without_publish_false_or_a_licence() {
        let leaf = |body: &str, workspace: &str| {
            let mut facts = good();
            facts.members[1] = member("leaf", body);
            facts.workspace = manifest::parse(&format!("[workspace]\n{workspace}"))
                .unwrap()
                .workspace
                .unwrap();
            shown(&facts)
        };
        let publish = "DP006 crates/leaf/Cargo.toml: the workspace package `leaf` is without `publish = false`";
        let license = "DP006 crates/leaf/Cargo.toml: the workspace package `leaf` is without a `license` field";
        assert_eq!(leaf("license = \"MIT\"\n", ""), [publish]);
        assert_eq!(leaf("license = \"MIT\"\npublish = true\n", ""), [publish]);
        assert_eq!(leaf("license = \"MIT\"\npublish = []\n", ""), [publish]);
        assert_eq!(leaf("publish = false\n", ""), [license]);
        assert_eq!(leaf("", ""), [publish, license]);
        assert_eq!(
            leaf("publish = false\nlicense-file = \"L\"\n", ""),
            [license]
        );
        let inherit = "publish.workspace = true\nlicense.workspace = true\n";
        assert_eq!(
            leaf(
                inherit,
                "[workspace.package]\npublish = false\nlicense = \"MIT\"\n"
            ),
            [] as [&str; 0]
        );
        assert_eq!(leaf(inherit, ""), [publish, license]);
        assert_eq!(
            leaf(
                inherit,
                "[workspace.package]\npublish = true\nlicense = \"MIT\"\n"
            ),
            [publish]
        );
        assert_eq!(
            leaf(
                inherit,
                "[workspace.package]\npublish = false\nlicense = \"GPL-2.0-only\"\n"
            ),
            [
                "DP006 crates/leaf/Cargo.toml: the licence of `leaf`: `GPL-2.0-only` is not on the permissive list"
            ]
        );
        // What the workspace offers counts only for a member that takes it.
        assert_eq!(
            leaf(
                "",
                "[workspace.package]\npublish = false\nlicense = \"MIT\"\n"
            ),
            [publish, license]
        );
    }

    // spec: rules:dependencies:4 plan:4:31
    // CLAUDE.md, "Dependencies": the gate rejects "any non-permissive
    // licence and any duplicate version". Phase plan E0, 2.1: `DP007`, "two
    // versions of one crate name in the lock file".
    #[test]
    fn dp007_two_versions_of_one_crate() {
        let mut facts = good();
        facts.lock = lock::parse(&format!(
            "{LOCK}\n[[package]]\nname = \"gpu\"\nversion = \"2.0.0\"\nsource = \"registry+x\"\n\n[[package]]\nname = \"gpu\"\nversion = \"3.0.0\"\nsource = \"registry+x\"\n"
        ))
        .unwrap();
        let mut second = ROW.replace("1.2.3", "2.0.0");
        let third = ROW.replace("1.2.3", "3.0.0");
        second.push('\n');
        second.push_str(&third);
        facts.list = deplist::parse(&list(&[ROW, &second], &[DENY_ROW])).unwrap();
        facts
            .externals
            .push(external("gpu", "2.0.0", "license = \"MIT\"\n"));
        facts
            .externals
            .push(external("gpu", "3.0.0", "license = \"MIT\"\n"));
        let report = check(&facts);
        assert_eq!((report.external, report.packages), (3, 6));
        assert_eq!(
            shown(&facts),
            [
                "DP007 Cargo.lock:24: `gpu` is in the lock file in more than one version: 1.2.3, 2.0.0, 3.0.0",
                "DP007 Cargo.lock:29: `gpu` is in the lock file in more than one version: 1.2.3, 2.0.0, 3.0.0",
            ]
        );
    }

    // spec: rules:never-broken:5
    // CLAUDE.md, rule 6: "no C or C++ in the default build." Phase plan E0,
    // 2.1: `DP007`, "a `links` key or a build script that invokes a C or C++
    // compiler".
    #[test]
    fn dp007_a_links_key_or_a_build_script_that_compiles_c() {
        let with = |body: &str, script: Option<Option<&str>>| {
            let mut facts = good();
            facts.externals[0] = external("gpu", "1.2.3", &format!("license = \"MIT\"\n{body}"));
            if let Ok(package) = &mut facts.externals[0].package {
                package.build_script = script.map(|text| Script {
                    path: "/registry/gpu-1.2.3/build.rs".to_string(),
                    text: text.map(str::to_string),
                });
            }
            shown(&facts)
        };
        assert_eq!(
            with("links = \"z\"\n", None),
            ["DP007 /registry/gpu-1.2.3/Cargo.toml: `gpu` has the key `links = \"z\"`"]
        );
        assert_eq!(
            with(
                "[build-dependencies]\ncc = { version = \"1\", default-features = false }\n",
                None
            ),
            [
                "DP007 /registry/gpu-1.2.3/Cargo.toml:5: `gpu` has the build dependency `cc`, which compiles C or C++"
            ]
        );
        assert_eq!(
            with(
                "[build-dependencies]\nc = { package = \"cmake\", version = \"1\" }\n",
                None
            )
            .len(),
            1
        );
        // The same crate as an ordinary dependency compiles nothing at build
        // time of this package.
        assert_eq!(with("[dependencies]\ncc = \"1\"\n", None), [] as [&str; 0]);
        let script = |text: &str| with("", Some(Some(text)));
        let finding = |what: &str| {
            format!(
                "DP007 /registry/gpu-1.2.3/build.rs: the build script of `gpu` invokes a C or C++ compiler: {what}"
            )
        };
        assert_eq!(
            script("fn main() { cc::Build::new().file(\"a.c\").compile(\"a\"); }"),
            [finding("`cc::`")]
        );
        assert_eq!(
            script("fn main() { cmake::build(\"lib\"); }"),
            [finding("`cmake::`")]
        );
        assert_eq!(
            script("fn main() { cxx_build::bridge(\"a.rs\"); }"),
            [finding("`cxx_build::`")]
        );
        assert_eq!(
            script("use std::process::Command;\nfn main() { Command::new(\"gcc\").status(); }"),
            [finding("\"gcc\"")]
        );
        assert_eq!(
            script("fn main() { run(r\"clang++\"); }"),
            [finding("r\"clang++\"")]
        );
        assert_eq!(
            script("fn main() { std::env::var(\"CC\"); }"),
            [finding("\"CC\"")]
        );
        // One finding for a script, however often it does so.
        assert_eq!(
            script("fn main() { cc::a(); cc::b(); run(\"make\"); }").len(),
            1
        );
        for harmless in [
            "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); }",
            "// cc::Build and \"gcc\" in a comment\nfn main() {}",
            "fn main() { let cc = 1; let s = \"the gcc manual\"; acc::x(); my::cc::x(); }",
        ] {
            assert_eq!(script(harmless), [] as [&str; 0], "{harmless}");
        }
        assert_eq!(
            with("", Some(None)),
            ["DP007 /registry/gpu-1.2.3/build.rs: the build script of `gpu` cannot be read"]
        );
        // Our own packages are held to the same.
        let mut own = good();
        own.members[1] = member("leaf", &format!("{HEAD}links = \"z\"\n"));
        own.members[1].build_script = Some(Script {
            path: "crates/leaf/build.rs".to_string(),
            text: Some("fn main() { cc::Build::new(); }".to_string()),
        });
        assert_eq!(
            shown(&own),
            [
                "DP007 crates/leaf/Cargo.toml: `leaf` has the key `links = \"z\"`",
                "DP007 crates/leaf/build.rs: the build script of `leaf` invokes a C or C++ compiler: `cc::`",
            ]
        );
    }
    // spec: rules:never-broken:11
    // CLAUDE.md, rule 9: "**Hostile input never panics, hangs or exhausts
    // memory.**" (the fuzz harness is built in step A15; until then this
    // property stands in its place). Each reader of the dependency gate is
    // given arbitrary bytes and its own kind of document with pieces put in
    // and its end cut off; each returns. Written after the readers: it has
    // not been seen to fail.
    #[test]
    fn the_readers_of_the_gate_return_on_arbitrary_and_damaged_text() {
        const PIECES: [&str; 20] = [
            "[", "]", "{", "}", "\"", "'", "=", ".", ",", "\n", "\\", "#", " ", "a", "1", "|",
            "\t", "::", "(", "r#\"",
        ];
        let seeds = [
            LOCK.to_string(),
            format!(
                "[package]\nname = \"a\"\n{HEAD}build = \"b.rs\"\n[dependencies]\ngpu = {{ version = \"1\", default-features = false, features = [\"x\"] }}\n[features]\ndefault = [\"dep:gpu\", \"gpu?/y\"]\n[workspace]\nmembers = [\"a\"]\n"
            ),
            list(&[ROW], &[DENY_ROW]),
            format!("{LAYERS_HEADER}\nengine\tcore\t-\tparser\nleaf\ttool\t-\t-\n"),
            "use cc::Build;\nfn main() { extern crate cmake; Command::new(r\"gcc\"); a::cc::b(); }\n"
                .to_string(),
            "(MIT OR Apache-2.0) AND Unicode-3.0 WITH LLVM-exception".to_string(),
        ];
        testkit::prop::check(
            "deps_readers_never_panic",
            testkit::prop::cases(),
            |source| {
                let mut text = match source.pick(&seeds) {
                    Some(seed) if source.bool() => seed.clone(),
                    _ => String::from_utf8_lossy(&source.bytes(64)).into_owned(),
                };
                for _ in 0..source.size(8) {
                    let mut at = source.size(text.len());
                    while !text.is_char_boundary(at) {
                        at -= 1;
                    }
                    match source.pick(&PIECES) {
                        Some(piece) if source.bool() => text.insert_str(at, piece),
                        _ => text.truncate(at),
                    }
                }
                text
            },
            |text| {
                let _ = lock::parse(text);
                let _ = manifest::parse(text);
                let _ = deplist::parse(text);
                let _ = parse_layers(text);
                let _ = spdx::permissive(text);
                let _ = compiler_use(text);
                let _ = leading_use(text, &["gpu", "a"]);
                Ok(())
            },
        );
    }

    // spec: rules:dependencies:13 rules:dependencies:14
    // The Cargo Book, "Workspaces": a member that inherits a dependency
    // builds the package `[workspace.dependencies]` names, with the default
    // features the workspace gives it unless it sets the key itself; a
    // declaration of the member's own keeps its own package, whatever the
    // workspace declares under the same key.
    #[test]
    fn dp005_an_inherited_declaration_builds_what_the_workspace_declares() {
        let engine = |workspace: &str, line: &str| {
            let mut facts = good();
            facts.workspace = manifest::parse(&format!("[workspace.dependencies]\n{workspace}\n"))
                .unwrap()
                .workspace
                .unwrap();
            facts.members[0] = member("engine", &format!("{HEAD}[dependencies]\n{line}\n"));
            facts.members[2] = member(
                "pdf-gpu",
                &format!(
                    "{HEAD}[dependencies]\ngpu = {{ version = \"1\", default-features = false, optional = true }}\n[features]\ndefault = [\"on\"]\non = [\"dep:gpu\"]\n"
                ),
            );
            shown(&facts)
        };
        let finding = |path: &str| {
            format!(
                "DP005 {path}:6: the external crate `gpu` is built with the default features of a crate marked core in tools/xtask/layers.tsv"
            )
        };
        assert_eq!(
            engine(
                "g = { package = \"gpu\", version = \"1\", default-features = false }",
                "g.workspace = true"
            ),
            [finding("crates/engine/Cargo.toml")]
        );
        assert_eq!(
            engine(
                "leaf = { package = \"gpu\", version = \"1\", default-features = false }",
                "leaf = { path = \"../leaf\" }"
            ),
            [] as [&str; 0]
        );
        assert_eq!(
            engine(
                "pdf-gpu = { path = \"crates/pdf-gpu\", default-features = false }",
                "pdf-gpu.workspace = true"
            ),
            [] as [&str; 0]
        );
        assert_eq!(
            engine(
                "pdf-gpu = { path = \"crates/pdf-gpu\" }",
                "pdf-gpu.workspace = true"
            ),
            [finding("crates/pdf-gpu/Cargo.toml")]
        );
    }

    // spec: rules:dependencies:14
    // The Cargo Book, "Features": a feature `name/feature` enables the
    // dependency `name` and the feature `feature` of it; `name?/feature`
    // counts as enabling it too (the walk's side of caution). A core crate
    // that switches on a member's feature this way builds what that feature
    // builds.
    #[test]
    fn dp005_a_feature_of_a_member_switched_on_through_its_key() {
        let engine = |declaration: &str, default: &str| {
            let mut facts = good();
            facts.members[0] = member(
                "engine",
                &format!(
                    "{HEAD}[dependencies]\npdf-gpu = {{ path = \"../pdf-gpu\", default-features = false{declaration} }}\n[features]\ndefault = [\"{default}\"]\n"
                ),
            );
            facts.members[2] = member(
                "pdf-gpu",
                &format!(
                    "{HEAD}[dependencies]\ngpu = {{ version = \"1\", default-features = false, optional = true }}\n[features]\non = [\"dep:gpu\"]\noff = []\n"
                ),
            );
            shown(&facts)
        };
        let finding = "DP005 crates/pdf-gpu/Cargo.toml:6: the external crate `gpu` is built with the default features of a crate marked core in tools/xtask/layers.tsv";
        assert_eq!(engine("", "pdf-gpu/on"), [finding]);
        assert_eq!(engine(", optional = true", "pdf-gpu?/on"), [finding]);
        assert_eq!(engine("", "pdf-gpu/off"), [] as [&str; 0]);
    }

    // spec: rules:never-broken:4 rules:dependencies:4 plan:4:31
    // Phase plan E0, 2.1: `DP006`, "a package in the lock file whose
    // licence expression is not on the permissive list": the package is
    // the one of the lock file's name and version, not another version of
    // the same name.
    #[test]
    fn dp006_the_licence_is_that_of_the_version_in_the_lock_file() {
        let mut facts = good();
        facts
            .externals
            .insert(0, external("gpu", "9.9.9", "license = \"GPL-3.0-only\"\n"));
        assert_eq!(shown(&facts), [] as [&str; 0]);
    }

    /// A new directory named for `name` and this process, holding `files`.
    fn tree(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("xtask-deps-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        root
    }

    // spec: none - the readers of the gate share the limit of
    // `toml::MAX_TEXT` (phase plan E0, A8: the readers in
    // `tools/xtask/src/`); a file of exactly that length is read.
    #[test]
    fn a_file_is_read_up_to_the_limit_of_a_manifest() {
        let root = tree("capped", &[]);
        let path = root.join("f");
        std::fs::write(&path, vec![b'a'; crate::toml::MAX_TEXT]).unwrap();
        assert_eq!(
            read_capped(&path).map(|text| text.len()),
            Ok(crate::toml::MAX_TEXT)
        );
        std::fs::write(&path, vec![b'a'; crate::toml::MAX_TEXT + 1]).unwrap();
        assert_eq!(
            read_capped(&path),
            Err(format!("more than {} bytes", crate::toml::MAX_TEXT))
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    // spec: none - phase plan E0, A8: an external crate's manifest is that
    // of a path dependency or the one cargo unpacked (The Cargo Book,
    // "Cargo Home": `registry/src`, one directory per index); the indexes
    // are searched in the order of their names, and a name or version that
    // could leave the directory is refused.
    #[test]
    fn an_external_manifest_is_looked_for_in_the_indexes_in_order() {
        let manifest = "[package]\nname = \"zz-ext\"\n";
        let root = tree(
            "external",
            &[
                ("three/zz-ext-1.0.0/Cargo.toml", manifest),
                ("one/zz-ext-1.0.0/Cargo.toml", manifest),
                ("one/zz-ext-1.0.0/build.rs", "fn main() {}\n"),
            ],
        );
        let facts = bare();
        let registry = Some(root.as_path());
        let found = super::external(&root, &facts, registry, "zz-ext", "1.0.0").unwrap();
        let directory = root.join("one/zz-ext-1.0.0");
        assert_eq!(
            found.manifest_path,
            directory.join("Cargo.toml").display().to_string()
        );
        assert_eq!(
            found.build_script,
            Some(Script {
                path: format!("{}/build.rs", directory.display()),
                text: Some("fn main() {}\n".to_string()),
            })
        );
        for (name, version) in [
            ("", "1.0.0"),
            ("a/b", "1.0.0"),
            ("a\\b", "1.0.0"),
            (".", "1.0.0"),
            ("..", "1.0.0"),
            ("zz-ext", ".."),
        ] {
            assert_eq!(
                super::external(&root, &facts, registry, name, version).map(|p| p.name),
                Err("its name or version is no name of a directory".to_string()),
                "{name:?} {version:?}"
            );
        }
        assert_eq!(
            super::external(&root, &facts, None, "zz-ext", "1.0.0").map(|p| p.name),
            Err("neither CARGO_HOME nor HOME is set".to_string())
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The files of a workspace of the root package `top` and the member
    /// `crates/a`, whose external crate `zz-ext` is a path dependency, with
    /// a second external crate `zz-alt` in the lock file; `members` is the
    /// list of the workspace and `deep` the directories below
    /// `crates/a/src` that hold `deep.rs`.
    fn workspace(members: &str, deep: usize) -> Vec<(String, String)> {
        let lock = "version = 4\n\n[[package]]\nname = \"a\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"top\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"zz-alt\"\nversion = \"1.0.0\"\n\n[[package]]\nname = \"zz-ext\"\nversion = \"1.0.0\"\n";
        let rows = [
            ROW.replace("| gpu | 1.2.3 |", "| zz-ext | 1.0.0 |"),
            ROW.replace("| gpu | 1.2.3 |", "| zz-alt | 1.0.0 |"),
        ];
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        let files = [
            ("Cargo.lock", lock.to_string()),
            (
                "Cargo.toml",
                format!("[package]\nname = \"top\"\n\n[workspace]\nmembers = [{members}]\n"),
            ),
            (
                "crates/a/Cargo.toml",
                "[package]\nname = \"a\"\n\n[dependencies]\nzz-ext = { path = \"../../ext\", version = \"1\" }\n".to_string(),
            ),
            ("crates/a/build.rs", "fn main() {}\n".to_string()),
            ("crates/a/src/lib.rs", "pub fn f() {}\n".to_string()),
            (
                &format!("crates/a/src/{}deep.rs", "d/".repeat(deep)),
                String::new(),
            ),
            (
                "ext/Cargo.toml",
                "[package]\nname = \"zz-ext\"\nbuild = \"gen.rs\"\n".to_string(),
            ),
            ("src/zeta.rs", String::new()),
            ("src/b.rs", String::new()),
            ("target/t.rs", String::new()),
            (".hidden/h.rs", String::new()),
            ("README.md", String::new()),
            (LIST_FILE, deplist::tests::list(&rows, &[])),
            (
                LAYERS_FILE,
                "crate\tlayer\tpure\tparses\ntop\ttool\t-\t-\na\ttool\t-\t-\n".to_string(),
            ),
        ];
        files
            .into_iter()
            .map(|(path, text)| (path.to_string(), text))
            .collect()
    }

    fn written(name: &str, files: &[(String, String)]) -> PathBuf {
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        tree(name, &files)
    }

    // spec: none - phase plan E0, A8: "An external crate is every package
    // of the lock file that is not a workspace member", once per name and
    // version; the sources of a member are its `.rs` files without
    // `target`, hidden directories and the directories of other members,
    // to the depth `MAX_SOURCE_DEPTH`, in the order of their names.
    #[test]
    fn the_facts_are_read_from_disk_as_the_manifests_lead() {
        // `crates/a` is at depth 0, `src` at 1, and the 63rd `d` at 64.
        let deepest = 63;
        let files = workspace("\"crates/a\"", deepest);
        let root = written("facts", &files);
        let facts = facts(&root).unwrap();
        let members: Vec<(&str, &str, Option<&Script>)> = facts
            .members
            .iter()
            .map(|m| {
                (
                    m.name.as_str(),
                    m.manifest_path.as_str(),
                    m.build_script.as_ref(),
                )
            })
            .collect();
        let script = Script {
            path: "crates/a/build.rs".to_string(),
            text: Some("fn main() {}\n".to_string()),
        };
        assert_eq!(
            members,
            [
                ("top", "Cargo.toml", None),
                ("a", "crates/a/Cargo.toml", Some(&script)),
            ]
        );
        let externals: Vec<(&str, &str)> = facts
            .externals
            .iter()
            .map(|e| (e.name.as_str(), e.version.as_str()))
            .collect();
        assert_eq!(externals, [("zz-alt", "1.0.0"), ("zz-ext", "1.0.0")]);
        let ext = root.join("crates/a").join("../../ext");
        let found = facts.externals[1].package.as_ref().unwrap();
        assert_eq!(
            found.build_script,
            Some(Script {
                path: format!("{}/gen.rs", ext.display()),
                text: None,
            })
        );
        let deep = format!("crates/a/src/{}deep.rs", "d/".repeat(deepest));
        let sources: Vec<&str> = facts.sources.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(
            sources,
            [
                "src/b.rs",
                "src/zeta.rs",
                "crates/a/build.rs",
                deep.as_str(),
                "crates/a/src/lib.rs",
            ]
        );
        assert_eq!(facts.sources[4].text, "pub fn f() {}\n");
        assert_eq!(facts.plans, [("E9".to_string(), None)]);
        assert_eq!(facts.order, None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    // spec: none - phase plan E0, A8, and `facts`: a file the gate needs
    // that cannot be read, a member that is no plain path below the root,
    // and directories nested deeper than `MAX_SOURCE_DEPTH` end the gate
    // with an error of the environment.
    #[test]
    fn what_cannot_be_read_from_disk_ends_the_gate() {
        let refused = |name: &str, members: &str, deep: usize, extra: &str| {
            let mut files = workspace(members, deep);
            if !extra.is_empty() {
                files.push((format!("{extra}/x"), String::new()));
            }
            let root = written(name, &files);
            let error = facts(&root).map(|_| ()).unwrap_err().to_string();
            std::fs::remove_dir_all(&root).unwrap();
            error
        };
        for members in ["\"\"", "\"crates/*\""] {
            let error = refused("member", members, 0, "");
            assert!(
                error.contains("is not a plain path below the root"),
                "{members}: {error}"
            );
        }
        for file in ["docs/phases/E9-plan.md", PLAN_FILE] {
            let error = refused("unread", "\"crates/a\"", 0, file);
            assert!(error.contains(&format!("{file}: ")), "{error}");
        }
        let error = refused("deep", "\"crates/a\"", 64, "");
        assert!(
            error.contains("directories nested deeper than 64"),
            "{error}"
        );
    }
}
