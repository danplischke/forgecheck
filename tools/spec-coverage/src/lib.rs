//! The specification-coverage gate. Phase plan E0, sections 2.6, 3.3 and
//! 6.3; rules, "Specification coverage".
//!
//! The tool reads the registry of documents (`spec-coverage/documents.tsv`),
//! the requirement rows (`spec-coverage/<document>.tsv`), the registered
//! texts and the `// spec:` tags in the Rust sources, and reports findings
//! with the codes SC001 to SC017. Everything is a function of a [`Tree`], so
//! the same code runs on the repository ([`DiskTree`]) and on fixtures held
//! in memory ([`MemTree`]).
//!
//! Findings are sorted, carry a path relative to the tree's root and never a
//! time, so two runs on the same tree print the same bytes.

#![forbid(unsafe_code)]

pub mod check;
#[cfg(test)]
mod check_tests;
pub mod cli;
#[cfg(test)]
mod cli_tests;
pub mod close;
pub mod registry;
#[cfg(test)]
mod registry_tests;
pub mod rows;
#[cfg(test)]
mod rows_tests;
pub mod sentences;
#[cfg(test)]
mod sentences_tests;
pub mod tags;
#[cfg(test)]
mod tags_tests;
pub mod text;
#[cfg(test)]
mod text_tests;
pub mod tree;
#[cfg(test)]
mod tree_tests;

use std::fmt;

pub use check::{Checked, Options, check};
pub use cli::{Outcome, run};
pub use tree::{DiskTree, MemTree, Tree};

/// One thing a check found wrong: a stable code, the place, one line of
/// text.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    /// The path of the file, relative to the root of the tree.
    pub file: String,
    /// The 1-based line in that file.
    pub line: usize,
    /// The code, `SC001` to `SC017`.
    pub code: &'static str,
    /// What is wrong, on one line.
    pub text: String,
}

impl Finding {
    /// A finding with the given code at `file:line`.
    pub fn new(code: &'static str, file: &str, line: usize, text: impl Into<String>) -> Finding {
        Finding {
            file: file.to_string(),
            line,
            code,
            text: text.into(),
        }
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}:{}: {}",
            self.code, self.file, self.line, self.text
        )
    }
}

/// Why the tool could not do its work at all (exit code 2), as opposed to a
/// finding (exit code 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The command line is not one the tool knows.
    Usage(String),
    /// A file could not be read; the text is the system's message.
    Io {
        /// The path, relative to the root of the tree.
        path: String,
        /// What the system said.
        message: String,
    },
    /// A file the tool needs does not exist.
    Missing(String),
    /// A file that must be text is not UTF-8.
    NotUtf8(String),
    /// A Rust source file whose delimiters do not match, so that its tests
    /// cannot be found.
    Source {
        /// The path of the source file.
        path: String,
        /// What the scanner said.
        message: String,
    },
    /// A file is too long to be hashed.
    TooLong(String),
    /// Something named on the command line is not known: a row ID, a
    /// document, a phase.
    Unknown(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Usage(message) => write!(f, "usage: {message}"),
            Error::Io { path, message } => write!(f, "{path}: {message}"),
            Error::Missing(path) => write!(f, "{path}: no such file"),
            Error::NotUtf8(path) => write!(f, "{path}: not UTF-8"),
            Error::Source { path, message } => write!(f, "{path}: {message}"),
            Error::TooLong(path) => write!(f, "{path}: too long to hash"),
            Error::Unknown(what) => write!(f, "unknown {what}"),
        }
    }
}

impl std::error::Error for Error {}
