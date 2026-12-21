//! The reader of `Cargo.lock` for the dependency gate (phase plan E0, 2.1
//! and 7.1: "a lock-file line scanner").
//!
// source: the lock file cargo writes, versions 3 and 4: a `version` key and
// one `[[package]]` table per package with the keys `name`, `version`,
// `source`, `checksum` and `dependencies`. Read with `crate::toml`.
//!
//! The reader is strict: a key it does not know, a value of another type or
//! another lock version is an error, so a lock file this gate cannot judge
//! in full is never judged in part.

use crate::toml::{self, Table, TomlError, Value};
use std::fmt;

/// The lock file, relative to the root.
pub const LOCK_FILE: &str = "Cargo.lock";
/// The lock versions this reader knows.
pub const VERSIONS: [i64; 2] = [3, 4];

/// One `[[package]]` of the lock file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// `name`.
    pub name: String,
    /// `version`.
    pub version: String,
    /// `source`; a workspace member and a path dependency have none.
    pub source: Option<String>,
    /// The 1-based line of the `[[package]]` header.
    pub line: usize,
}

/// A lock file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock {
    /// The packages, in the order written.
    pub packages: Vec<Package>,
}

/// Why a text is not a lock file this reader knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockError {
    /// The text is not TOML.
    Toml(TomlError),
    /// The text is TOML of another shape.
    Shape {
        /// The 1-based line, 0 when the fault is that something is missing
        /// from the whole file.
        line: usize,
        /// What is wrong.
        text: String,
    },
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockError::Toml(error) => write!(f, "{error}"),
            LockError::Shape { line, text } => write!(f, "line {line}: {text}"),
        }
    }
}

impl std::error::Error for LockError {}

/// Reads a lock file.
///
/// # Errors
///
/// The first fault of the text.
pub fn parse(text: &str) -> Result<Lock, LockError> {
    let root = toml::parse(text).map_err(LockError::Toml)?;
    let mut versioned = false;
    let mut packages = Vec::new();
    for entry in &root.entries {
        match (entry.key.as_str(), &entry.value) {
            ("version", Value::Integer(version)) if VERSIONS.contains(version) => versioned = true,
            ("version", Value::Integer(version)) => {
                return Err(shape(
                    entry.line,
                    format!("lock version {version} is not 3 or 4"),
                ));
            }
            ("version", _) => return Err(shape(entry.line, "`version` is not an integer")),
            ("package", Value::Array(values)) => {
                for value in values {
                    let Value::Table(table) = value else {
                        return Err(shape(entry.line, "`package` is not an array of tables"));
                    };
                    packages.push(package(table)?);
                }
            }
            ("package", _) => {
                return Err(shape(entry.line, "`package` is not an array of tables"));
            }
            (key, _) => return Err(shape(entry.line, format!("unknown key `{key}`"))),
        }
    }
    if !versioned {
        return Err(shape(0, "no `version`"));
    }
    Ok(Lock { packages })
}

fn shape(line: usize, text: impl Into<String>) -> LockError {
    LockError::Shape {
        line,
        text: text.into(),
    }
}

/// One `[[package]]` table.
fn package(table: &Table) -> Result<Package, LockError> {
    let (mut name, mut version, mut source) = (None, None, None);
    for entry in &table.entries {
        let key = entry.key.as_str();
        match key {
            "name" | "version" | "source" | "checksum" => {
                let Value::String(text) = &entry.value else {
                    return Err(shape(entry.line, format!("`{key}` is not a string")));
                };
                if text.is_empty() {
                    return Err(shape(entry.line, format!("`{key}` is empty")));
                }
                match key {
                    "name" => name = Some(text.clone()),
                    "version" => version = Some(text.clone()),
                    "source" => source = Some(text.clone()),
                    _ => {}
                }
            }
            "dependencies" => {
                let strings = entry
                    .value
                    .as_array()
                    .is_some_and(|values| values.iter().all(|value| value.as_str().is_some()));
                if !strings {
                    return Err(shape(
                        entry.line,
                        "`dependencies` is not an array of strings",
                    ));
                }
            }
            _ => return Err(shape(entry.line, format!("unknown key `{key}`"))),
        }
    }
    let Some(name) = name else {
        return Err(shape(table.line, "a package without `name`"));
    };
    let Some(version) = version else {
        return Err(shape(
            table.line,
            format!("the package `{name}` has no `version`"),
        ));
    };
    Ok(Package {
        name,
        version,
        source,
        line: table.line,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    const LOCK: &str = "\
# This file is automatically @generated by Cargo.
# It is not intended for manual editing.
version = 4

[[package]]
name = \"itoa\"
version = \"1.0.11\"
source = \"registry+https://github.com/rust-lang/crates.io-index\"
checksum = \"49f1f14873335454500d59611f1cf4a4b0f786f9ac11f4312a78e4cf2566695b\"

[[package]]
name = \"local\"
version = \"0.1.0\"

[[package]]
name = \"xtask\"
version = \"0.0.0\"
dependencies = [
 \"itoa\",
 \"local 0.1.0\",
]
";

    fn shape(text: &str) -> (usize, String) {
        match parse(text).expect_err(text) {
            LockError::Shape { line, text } => (line, text),
            other => panic!("{other:?}"),
        }
    }

    // spec: rules:dependencies:1
    // CLAUDE.md, "Dependencies": "Every crate in `Cargo.lock` counts,
    // including transitive ones, build" dependencies and dev-dependencies.
    // Every `[[package]]` of the file is a package of the result, whatever
    // names it as a dependency.
    #[test]
    fn every_package_of_the_lock_file_is_read() {
        let lock = parse(LOCK).unwrap();
        let seen: Vec<(&str, &str, Option<&str>, usize)> = lock
            .packages
            .iter()
            .map(|p| {
                (
                    p.name.as_str(),
                    p.version.as_str(),
                    p.source.as_deref(),
                    p.line,
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                (
                    "itoa",
                    "1.0.11",
                    Some("registry+https://github.com/rust-lang/crates.io-index"),
                    5
                ),
                ("local", "0.1.0", None, 11),
                ("xtask", "0.0.0", None, 15),
            ]
        );
        assert_eq!(parse("version = 3\n").unwrap().packages, []);
    }

    // spec: none - the reader's own strictness (module text): what it does
    // not know is an error with its line, so no lock file is judged in part.
    #[test]
    fn a_lock_file_of_another_shape_is_an_error() {
        let package = |body: &str| format!("version = 4\n[[package]]\n{body}\n");
        for (text, line, message) in [
            (String::new(), 0, "no `version`"),
            (
                "[[package]]\nname = \"a\"\nversion = \"1\"\n".to_string(),
                0,
                "no `version`",
            ),
            (
                "version = 2\n".to_string(),
                1,
                "lock version 2 is not 3 or 4",
            ),
            (
                "version = 5\n".to_string(),
                1,
                "lock version 5 is not 3 or 4",
            ),
            (
                "version = \"4\"\n".to_string(),
                1,
                "`version` is not an integer",
            ),
            (
                "version = 4\nextra = 1\n".to_string(),
                2,
                "unknown key `extra`",
            ),
            (
                "version = 4\n[metadata]\n".to_string(),
                2,
                "unknown key `metadata`",
            ),
            (
                "version = 4\npackage = 1\n".to_string(),
                2,
                "`package` is not an array of tables",
            ),
            (
                "version = 4\n[package]\n".to_string(),
                2,
                "`package` is not an array of tables",
            ),
            (
                "version = 4\npackage = [1]\n".to_string(),
                2,
                "`package` is not an array of tables",
            ),
            (package("version = \"1\""), 2, "a package without `name`"),
            (
                package("name = \"a\""),
                2,
                "the package `a` has no `version`",
            ),
            (
                package("name = 1\nversion = \"1\""),
                3,
                "`name` is not a string",
            ),
            (
                package("name = \"\"\nversion = \"1\""),
                3,
                "`name` is empty",
            ),
            (
                package("name = \"a\"\nversion = \"\""),
                4,
                "`version` is empty",
            ),
            (
                package("name = \"a\"\nversion = 1"),
                4,
                "`version` is not a string",
            ),
            (
                package("name = \"a\"\nversion = \"1\"\nsource = 1"),
                5,
                "`source` is not a string",
            ),
            (
                package("name = \"a\"\nversion = \"1\"\nchecksum = 1"),
                5,
                "`checksum` is not a string",
            ),
            (
                package("name = \"a\"\nversion = \"1\"\ndependencies = \"b\""),
                5,
                "`dependencies` is not an array of strings",
            ),
            (
                package("name = \"a\"\nversion = \"1\"\ndependencies = [1]"),
                5,
                "`dependencies` is not an array of strings",
            ),
            (
                package("name = \"a\"\nversion = \"1\"\nreplace = \"b\""),
                5,
                "unknown key `replace`",
            ),
        ] {
            assert_eq!(shape(&text), (line, message.to_string()), "{text:?}");
        }
        assert_eq!(
            parse("version = 4\n[[package]\n").unwrap_err().to_string(),
            "line 2: expected `]]`"
        );
        assert_eq!(
            parse("version = 5\n").unwrap_err().to_string(),
            "line 1: lock version 5 is not 3 or 4"
        );
    }
}
