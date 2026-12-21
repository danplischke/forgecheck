//! What the dependency gate reads of a Cargo manifest (phase plan E0, 2.1,
//! `DP005` to `DP007`): the package's name, `publish`, `license`, `links`
//! and `build`, its features, every dependency it declares, and the
//! `[workspace]` section of a root manifest.
//!
// source: The Cargo Book, "The Manifest Format" (the `[package]` keys
// `name`, `publish`, `license`, `links`, `build`), "Specifying
// Dependencies" (the three dependency tables, `[target.*]`, the keys
// `package`, `path`, `optional`, `default-features`, `features` and
// `workspace`), "Features" and "Workspaces" (`members`,
// `[workspace.package]`, `[workspace.dependencies]`). Read with
// `crate::toml`.
//!
//! Keys the gate does not judge are not looked at. A key it does judge and
//! that has a value of another type is an error, never a default.

use crate::toml::{self, Table, Value};
use std::fmt;

/// A key that a member may take from `[workspace.package]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setting<T> {
    /// The key is not there.
    Absent,
    /// `key.workspace = true`.
    Inherited,
    /// The key has this value.
    Value(T),
}

/// The table a dependency is declared in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `[dependencies]`, also `[workspace.dependencies]`.
    Normal,
    /// `[dev-dependencies]`.
    Dev,
    /// `[build-dependencies]`.
    Build,
}

/// One declared dependency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    /// The key it is declared under, which is the name features use.
    pub key: String,
    /// The package it names: `package = "..."`, otherwise the key.
    pub package: String,
    /// The 1-based line of the key.
    pub line: usize,
    /// The kind of the table it stands in.
    pub kind: Kind,
    /// The table it stands in, as a header would name it without the
    /// brackets: `dependencies`, `build_dependencies`,
    /// `target.'cfg(unix)'.dev-dependencies`, `workspace.dependencies`.
    pub table: String,
    /// `optional = true`.
    pub optional: bool,
    /// `default-features`, if written.
    pub default_features: Option<bool>,
    /// `workspace = true`: the rest comes from `[workspace.dependencies]`.
    pub inherited: bool,
    /// `path`, if written.
    pub path: Option<String>,
    /// `features`.
    pub features: Vec<String>,
}

/// The `build` key of a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Build {
    /// Not written, or `true`: `build.rs` beside the manifest, if it exists.
    Default,
    /// `build = "<path>"`.
    Script(String),
    /// `build = false`.
    Off,
}

/// The `[workspace]` section.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Workspace {
    /// `members`, as written.
    pub members: Vec<String>,
    /// `[workspace.package] publish`: `Some(false)` only for `false`.
    pub publish: Option<bool>,
    /// `[workspace.package] license`.
    pub license: Option<String>,
    /// `[workspace.dependencies]`.
    pub declarations: Vec<Declaration>,
}

/// What the gate reads of one manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// `package.name`; a root manifest without a package has none.
    pub name: Option<String>,
    /// `package.publish`. `Value(false)` only for `publish = false`; a list
    /// of registries, even an empty one, is `Value(true)`.
    pub publish: Setting<bool>,
    /// `package.license`.
    pub license: Setting<String>,
    /// `package.links`.
    pub links: Option<String>,
    /// `package.build`.
    pub build: Build,
    /// Every dependency of every dependency table, `[target.*]` included.
    pub declarations: Vec<Declaration>,
    /// `[features]`: each feature and what it enables.
    pub features: Vec<(String, Vec<String>)>,
    /// `[workspace]`.
    pub workspace: Option<Workspace>,
}

/// Why a text is not a manifest the gate can read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError {
    /// The 1-based line.
    pub line: usize,
    /// What is wrong.
    pub text: String,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.text)
    }
}

impl std::error::Error for ManifestError {}

/// Reads a manifest.
///
/// # Errors
///
/// The first fault of the text.
pub fn parse(text: &str) -> Result<Manifest, ManifestError> {
    let root = toml::parse(text).map_err(|error| {
        let whole = error.to_string();
        let prefix = format!("line {}: ", error.line);
        ManifestError {
            line: error.line,
            text: whole
                .strip_prefix(prefix.as_str())
                .unwrap_or(whole.as_str())
                .to_string(),
        }
    })?;
    let mut manifest = Manifest {
        name: None,
        publish: Setting::Absent,
        license: Setting::Absent,
        links: None,
        build: Build::Default,
        declarations: Vec::new(),
        features: Vec::new(),
        workspace: None,
    };
    if let Some(package) = section(&root, "package")? {
        manifest.name = string(package, "name")?;
        manifest.links = string(package, "links")?;
        if let Some(entry) = package.entry("publish") {
            manifest.publish = match &entry.value {
                Value::Boolean(value) => Setting::Value(*value),
                Value::Array(_) => Setting::Value(true),
                value if inherits(value) => Setting::Inherited,
                _ => {
                    return Err(fault(
                        entry.line,
                        "`publish` is not a boolean, a list or `{ workspace = true }`",
                    ));
                }
            };
        }
        if let Some(entry) = package.entry("license") {
            manifest.license = match &entry.value {
                Value::String(text) => Setting::Value(text.clone()),
                value if inherits(value) => Setting::Inherited,
                _ => {
                    return Err(fault(
                        entry.line,
                        "`license` is not a string or `{ workspace = true }`",
                    ));
                }
            };
        }
        if let Some(entry) = package.entry("build") {
            manifest.build = match &entry.value {
                Value::String(path) => Build::Script(path.clone()),
                Value::Boolean(true) => Build::Default,
                Value::Boolean(false) => Build::Off,
                _ => return Err(fault(entry.line, "`build` is not a string or a boolean")),
            };
        }
    }
    dependency_tables(&root, "", &mut manifest.declarations)?;
    if let Some(entry) = root.entry("target") {
        let Value::Table(targets) = &entry.value else {
            return Err(fault(entry.line, "`target` is not a table"));
        };
        for target in &targets.entries {
            let Value::Table(table) = &target.value else {
                return Err(fault(
                    target.line,
                    format!("`target.{}` is not a table", target.key),
                ));
            };
            let prefix = format!("target.{}.", key_as_written(&target.key));
            dependency_tables(table, &prefix, &mut manifest.declarations)?;
        }
    }
    if let Some(features) = section(&root, "features")? {
        for entry in &features.entries {
            let Some(enabled) = strings(&entry.value) else {
                return Err(fault(
                    entry.line,
                    format!("the feature `{}` is not a list of strings", entry.key),
                ));
            };
            manifest.features.push((entry.key.clone(), enabled));
        }
    }
    if let Some(table) = section(&root, "workspace")? {
        let mut workspace = Workspace::default();
        if let Some(entry) = table.entry("members") {
            let Some(members) = strings(&entry.value) else {
                return Err(fault(entry.line, "`members` is not a list of strings"));
            };
            workspace.members = members;
        }
        if let Some(package) = section(table, "package")? {
            if let Some(entry) = package.entry("publish") {
                workspace.publish = match &entry.value {
                    Value::Boolean(value) => Some(*value),
                    Value::Array(_) => Some(true),
                    _ => return Err(fault(entry.line, "`publish` is not a boolean or a list")),
                };
            }
            workspace.license = string(package, "license")?;
        }
        if let Some(dependencies) = section(table, "dependencies")? {
            declarations(
                dependencies,
                Kind::Normal,
                "workspace.dependencies",
                &mut workspace.declarations,
            )?;
        }
        manifest.workspace = Some(workspace);
    }
    Ok(manifest)
}

fn fault(line: usize, text: impl Into<String>) -> ManifestError {
    ManifestError {
        line,
        text: text.into(),
    }
}

/// The table under `key`, if the key is there.
fn section<'a>(table: &'a Table, key: &str) -> Result<Option<&'a Table>, ManifestError> {
    match table.entry(key) {
        None => Ok(None),
        Some(entry) => match &entry.value {
            Value::Table(inner) => Ok(Some(inner)),
            _ => Err(fault(entry.line, format!("`{key}` is not a table"))),
        },
    }
}

/// The string under `key`, if the key is there.
fn string(table: &Table, key: &str) -> Result<Option<String>, ManifestError> {
    match table.entry(key) {
        None => Ok(None),
        Some(entry) => match &entry.value {
            Value::String(text) => Ok(Some(text.clone())),
            _ => Err(fault(entry.line, format!("`{key}` is not a string"))),
        },
    }
}

/// The elements of a list of strings.
fn strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|value| value.as_str().map(str::to_string))
        .collect()
}

/// Whether the value is `{ workspace = true }`.
fn inherits(value: &Value) -> bool {
    value
        .as_table()
        .and_then(|table| table.get("workspace"))
        .and_then(Value::as_bool)
        == Some(true)
}

/// A key as a table header writes it: bare when it has only letters,
/// digits, `_` and `-`, and otherwise in quotes, single ones unless it
/// holds one.
fn key_as_written(key: &str) -> String {
    let bare = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if !key.is_empty() && key.chars().all(bare) {
        key.to_string()
    } else if key.contains('\'') {
        format!("{key:?}")
    } else {
        format!("'{key}'")
    }
}

/// The dependency tables of the root (`prefix` is empty) or of one target
/// (`target.<name>.`), in a fixed order.
fn dependency_tables(
    table: &Table,
    prefix: &str,
    into: &mut Vec<Declaration>,
) -> Result<(), ManifestError> {
    for (key, kind) in [
        ("dependencies", Kind::Normal),
        ("dev-dependencies", Kind::Dev),
        ("build-dependencies", Kind::Build),
        ("dev_dependencies", Kind::Dev),
        ("build_dependencies", Kind::Build),
    ] {
        if let Some(dependencies) = section(table, key)? {
            declarations(dependencies, kind, &format!("{prefix}{key}"), into)?;
        }
    }
    Ok(())
}

/// The declarations of one dependency table.
fn declarations(
    table: &Table,
    kind: Kind,
    name: &str,
    into: &mut Vec<Declaration>,
) -> Result<(), ManifestError> {
    for entry in &table.entries {
        let key = entry.key.as_str();
        let mut declaration = Declaration {
            key: key.to_string(),
            package: key.to_string(),
            line: entry.line,
            kind,
            table: name.to_string(),
            optional: false,
            default_features: None,
            inherited: false,
            path: None,
            features: Vec::new(),
        };
        match &entry.value {
            Value::String(_) => {}
            Value::Table(detail) => {
                let text = |name: &str| match detail.get(name) {
                    None => Ok(None),
                    Some(Value::String(text)) => Ok(Some(text.clone())),
                    Some(_) => Err(fault(
                        entry.line,
                        format!("`{name}` of the dependency `{key}` is not a string"),
                    )),
                };
                let flag = |name: &str| match detail.get(name) {
                    None => Ok(None),
                    Some(Value::Boolean(value)) => Ok(Some(*value)),
                    Some(_) => Err(fault(
                        entry.line,
                        format!("`{name}` of the dependency `{key}` is not a boolean"),
                    )),
                };
                if let Some(package) = text("package")? {
                    declaration.package = package;
                }
                declaration.path = text("path")?;
                declaration.optional = flag("optional")? == Some(true);
                declaration.default_features = flag("default-features")?;
                declaration.inherited = flag("workspace")? == Some(true);
                if let Some(value) = detail.get("features") {
                    let Some(features) = strings(value) else {
                        return Err(fault(
                            entry.line,
                            format!(
                                "`features` of the dependency `{key}` is not a list of strings"
                            ),
                        ));
                    };
                    declaration.features = features;
                }
            }
            _ => {
                return Err(fault(
                    entry.line,
                    format!("the dependency `{key}` is not a string or a table"),
                ));
            }
        }
        into.push(declaration);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    fn package(body: &str) -> Manifest {
        parse(&format!("[package]\nname = \"a\"\n{body}\n")).unwrap()
    }

    fn error(text: &str) -> (usize, String) {
        let error = parse(text).expect_err(text);
        (error.line, error.text)
    }

    // spec: none - The Cargo Book, "The Manifest Format": the `[package]`
    // keys `name`, `publish`, `license`, `links` and `build`; "Workspaces":
    // a key may be `{ workspace = true }`.
    #[test]
    fn the_package_keys_are_read() {
        let plain = package("");
        assert_eq!(plain.name.as_deref(), Some("a"));
        assert_eq!(plain.publish, Setting::Absent);
        assert_eq!(plain.license, Setting::Absent);
        assert_eq!(plain.links, None);
        assert_eq!(plain.build, Build::Default);
        assert_eq!(plain.workspace, None);
        assert_eq!(plain.declarations, []);
        assert_eq!(plain.features, []);

        assert_eq!(package("publish = false").publish, Setting::Value(false));
        assert_eq!(package("publish = true").publish, Setting::Value(true));
        assert_eq!(package("publish = []").publish, Setting::Value(true));
        assert_eq!(package("publish = [\"r\"]").publish, Setting::Value(true));
        assert_eq!(
            package("publish.workspace = true").publish,
            Setting::Inherited
        );
        assert_eq!(
            package("publish = { workspace = true }").publish,
            Setting::Inherited
        );
        assert_eq!(
            package("license = \"MIT OR Apache-2.0\"").license,
            Setting::Value("MIT OR Apache-2.0".to_string())
        );
        assert_eq!(
            package("license.workspace = true").license,
            Setting::Inherited
        );
        assert_eq!(package("license-file = \"L\"").license, Setting::Absent);
        assert_eq!(package("links = \"z\"").links.as_deref(), Some("z"));
        assert_eq!(
            package("build = \"gen.rs\"").build,
            Build::Script("gen.rs".to_string())
        );
        assert_eq!(package("build = false").build, Build::Off);
        assert_eq!(package("build = true").build, Build::Default);

        let none = parse("[workspace]\nmembers = []\n").unwrap();
        assert_eq!(none.name, None);
        assert_eq!(parse("").unwrap().name, None);
    }

    // spec: rules:dependencies:16
    // CLAUDE.md, "Dependencies": "Test-only tools (property testing,
    // fuzzing, benchmarking, mutation testing)" follow the same rule. The
    // dev- and build-dependencies of a manifest, and those of a target
    // table, are read like the others.
    #[test]
    fn every_dependency_table_is_read() {
        let manifest = parse(
            "[package]\nname = \"a\"\n\
             [dependencies]\n\
             plain = \"1\"\n\
             full = { version = \"1\", package = \"real\", optional = true, default-features = false, features = [\"x\", \"y\"] }\n\
             local = { path = \"../local\" }\n\
             shared = { workspace = true, default-features = true }\n\
             [dev-dependencies]\n\
             dev = \"1\"\n\
             [build-dependencies]\n\
             build.version = \"1\"\n\
             [target.'cfg(unix)'.dependencies]\n\
             unix = \"1\"\n\
             [target.x86_64-pc-windows-msvc.dev-dependencies]\n\
             win = { version = \"1\" }\n\
             [target.\"cfg(windows)\".build-dependencies]\n\
             winbuild = \"1\"\n\
             [dev_dependencies]\n\
             old = \"1\"\n\
             [build_dependencies]\n\
             older = \"1\"\n",
        )
        .unwrap();
        let seen: Vec<(&str, usize, Kind)> = manifest
            .declarations
            .iter()
            .map(|d| (d.key.as_str(), d.line, d.kind))
            .collect();
        assert_eq!(
            seen,
            [
                ("plain", 4, Kind::Normal),
                ("full", 5, Kind::Normal),
                ("local", 6, Kind::Normal),
                ("shared", 7, Kind::Normal),
                ("dev", 9, Kind::Dev),
                ("build", 11, Kind::Build),
                ("old", 19, Kind::Dev),
                ("older", 21, Kind::Build),
                ("unix", 13, Kind::Normal),
                ("win", 15, Kind::Dev),
                ("winbuild", 17, Kind::Build),
            ]
        );
        let by = |key: &str| manifest.declarations.iter().find(|d| d.key == key).unwrap();
        assert_eq!(
            by("plain"),
            &Declaration {
                key: "plain".to_string(),
                package: "plain".to_string(),
                line: 4,
                kind: Kind::Normal,
                table: "dependencies".to_string(),
                optional: false,
                default_features: None,
                inherited: false,
                path: None,
                features: Vec::new(),
            }
        );
        assert_eq!(
            by("full"),
            &Declaration {
                key: "full".to_string(),
                package: "real".to_string(),
                line: 5,
                kind: Kind::Normal,
                table: "dependencies".to_string(),
                optional: true,
                default_features: Some(false),
                inherited: false,
                path: None,
                features: vec!["x".to_string(), "y".to_string()],
            }
        );
        assert_eq!(by("local").path.as_deref(), Some("../local"));
        // Each declaration knows the table it stands in, a target's with
        // the target and an older spelling as it is written.
        let tables: Vec<(&str, &str)> = manifest
            .declarations
            .iter()
            .map(|d| (d.key.as_str(), d.table.as_str()))
            .skip(3)
            .collect();
        assert_eq!(
            tables,
            [
                ("shared", "dependencies"),
                ("dev", "dev-dependencies"),
                ("build", "build-dependencies"),
                ("old", "dev_dependencies"),
                ("older", "build_dependencies"),
                ("unix", "target.'cfg(unix)'.dependencies"),
                ("win", "target.x86_64-pc-windows-msvc.dev-dependencies"),
                ("winbuild", "target.'cfg(windows)'.build-dependencies"),
            ]
        );
        assert!(by("shared").inherited);
        assert_eq!(by("shared").default_features, Some(true));
        assert!(!by("local").inherited);
    }

    // spec: none - The Cargo Book, "Features": `[features]` maps a feature
    // to the features and optional dependencies it enables.
    #[test]
    fn the_features_table_is_read() {
        let manifest = package("[features]\ndefault = [\"a\", \"dep:b\"]\na = []\nc = [\"d/e\"]");
        assert_eq!(
            manifest.features,
            [
                (
                    "default".to_string(),
                    vec!["a".to_string(), "dep:b".to_string()]
                ),
                ("a".to_string(), Vec::new()),
                ("c".to_string(), vec!["d/e".to_string()]),
            ]
        );
    }

    // spec: none - The Cargo Book, "Workspaces": `members`,
    // `[workspace.package]` and `[workspace.dependencies]`.
    #[test]
    fn the_workspace_section_is_read() {
        let manifest = parse(
            "[workspace]\nresolver = \"3\"\nmembers = [\"tools/a\", \"b\"]\n\
             [workspace.package]\npublish = false\nlicense = \"MIT\"\n\
             [workspace.dependencies]\nx = { version = \"1\", default-features = false }\n",
        )
        .unwrap();
        let workspace = manifest.workspace.unwrap();
        assert_eq!(workspace.members, ["tools/a", "b"]);
        assert_eq!(workspace.publish, Some(false));
        assert_eq!(workspace.license.as_deref(), Some("MIT"));
        assert_eq!(workspace.declarations.len(), 1);
        assert_eq!(workspace.declarations[0].key, "x");
        assert_eq!(workspace.declarations[0].line, 8);
        assert_eq!(workspace.declarations[0].kind, Kind::Normal);
        assert_eq!(workspace.declarations[0].table, "workspace.dependencies");
        assert_eq!(workspace.declarations[0].default_features, Some(false));

        let bare = parse("[workspace]\n").unwrap().workspace.unwrap();
        assert_eq!(bare, Workspace::default());
        let listed = parse("[workspace.package]\npublish = [\"r\"]\n").unwrap();
        assert_eq!(listed.workspace.unwrap().publish, Some(true));
    }

    // spec: none - this module's own rule (module text): a key the gate
    // judges and that has a value of another type is an error with its line.
    #[test]
    fn a_judged_key_of_another_type_is_an_error() {
        for (text, line, message) in [
            ("[package", 1, "the text ends too early"),
            ("package = 1", 1, "`package` is not a table"),
            ("[package]\nname = 1", 2, "`name` is not a string"),
            (
                "[package]\npublish = \"no\"",
                2,
                "`publish` is not a boolean, a list or `{ workspace = true }`",
            ),
            (
                "[package]\npublish = { workspace = false }",
                2,
                "`publish` is not a boolean, a list or `{ workspace = true }`",
            ),
            (
                "[package]\nlicense = 1",
                2,
                "`license` is not a string or `{ workspace = true }`",
            ),
            (
                "[package]\nlicense = { workspace = 1 }",
                2,
                "`license` is not a string or `{ workspace = true }`",
            ),
            ("[package]\nlinks = 1", 2, "`links` is not a string"),
            (
                "[package]\nbuild = 1",
                2,
                "`build` is not a string or a boolean",
            ),
            ("dependencies = 1", 1, "`dependencies` is not a table"),
            (
                "[dependencies]\na = 1",
                2,
                "the dependency `a` is not a string or a table",
            ),
            (
                "[dependencies]\na = { package = 1 }",
                2,
                "`package` of the dependency `a` is not a string",
            ),
            (
                "[dependencies]\na = { path = 1 }",
                2,
                "`path` of the dependency `a` is not a string",
            ),
            (
                "[dependencies]\na = { optional = 1 }",
                2,
                "`optional` of the dependency `a` is not a boolean",
            ),
            (
                "[dependencies]\na = { default-features = \"false\" }",
                2,
                "`default-features` of the dependency `a` is not a boolean",
            ),
            (
                "[dependencies]\na = { workspace = 1 }",
                2,
                "`workspace` of the dependency `a` is not a boolean",
            ),
            (
                "[dependencies]\na = { features = \"x\" }",
                2,
                "`features` of the dependency `a` is not a list of strings",
            ),
            (
                "[dependencies]\na = { features = [1] }",
                2,
                "`features` of the dependency `a` is not a list of strings",
            ),
            (
                "[dev-dependencies]\na = []",
                2,
                "the dependency `a` is not a string or a table",
            ),
            ("target = 1", 1, "`target` is not a table"),
            ("[target]\nx = 1", 2, "`target.x` is not a table"),
            (
                "[target.x]\ndependencies = 1",
                2,
                "`dependencies` is not a table",
            ),
            ("features = 1", 1, "`features` is not a table"),
            (
                "[features]\na = 1",
                2,
                "the feature `a` is not a list of strings",
            ),
            (
                "[features]\na = [1]",
                2,
                "the feature `a` is not a list of strings",
            ),
            ("workspace = 1", 1, "`workspace` is not a table"),
            (
                "[workspace]\nmembers = 1",
                2,
                "`members` is not a list of strings",
            ),
            (
                "[workspace]\nmembers = [1]",
                2,
                "`members` is not a list of strings",
            ),
            ("[workspace]\npackage = 1", 2, "`package` is not a table"),
            (
                "[workspace.package]\npublish = 1",
                2,
                "`publish` is not a boolean or a list",
            ),
            (
                "[workspace.package]\nlicense = 1",
                2,
                "`license` is not a string",
            ),
            (
                "[workspace]\ndependencies = 1",
                2,
                "`dependencies` is not a table",
            ),
        ] {
            assert_eq!(error(text), (line, message.to_string()), "{text:?}");
        }
    }
}
