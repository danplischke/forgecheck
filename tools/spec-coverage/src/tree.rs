//! Where the tool's input comes from: the repository on disk, or a fixture
//! in memory.
//!
//! The tools of the project are not engine crates, so rule 8 (all
//! nondeterminism through `pdf-env`) does not bind them, and `pdf-env` does
//! not exist before step A10. This module is nevertheless the only place of
//! the tool that touches the file system; everything else works on a
//! [`Tree`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::Error;

/// A set of files addressed by `/`-separated paths relative to a root.
pub trait Tree {
    /// The bytes of the file at `path`, or `None` when there is no such
    /// file.
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, Error>;

    /// The paths of all files below the directory `dir`, at any depth, in
    /// ascending order. Directories whose name is in `skip` are not
    /// entered. A directory that does not exist has no files.
    fn files(&self, dir: &str, skip: &[&str]) -> Result<Vec<String>, Error>;

    /// The file at `path` as text, or `None` when there is no such file.
    fn text(&self, path: &str) -> Result<Option<String>, Error> {
        match self.read(path)? {
            None => Ok(None),
            Some(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| Error::NotUtf8(path.to_string())),
        }
    }

    /// The file at `path` as text; an error when there is no such file.
    fn need(&self, path: &str) -> Result<String, Error> {
        self.text(path)?
            .ok_or_else(|| Error::Missing(path.to_string()))
    }
}

/// Files held in memory: the fixtures of the tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemTree {
    files: BTreeMap<String, Vec<u8>>,
}

impl MemTree {
    /// An empty tree.
    // mutant-equivalent: (replace with Default::default()) it is the default.
    pub fn new() -> MemTree {
        MemTree::default()
    }

    /// Adds the file at `path`, or replaces it.
    pub fn insert(&mut self, path: &str, content: impl Into<Vec<u8>>) {
        self.files.insert(path.to_string(), content.into());
    }

    /// Removes the file at `path`; whether it was there.
    pub fn remove(&mut self, path: &str) -> bool {
        self.files.remove(path).is_some()
    }
}

impl Tree for MemTree {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, Error> {
        Ok(self.files.get(path).cloned())
    }

    fn files(&self, dir: &str, skip: &[&str]) -> Result<Vec<String>, Error> {
        let prefix = format!("{dir}/");
        Ok(self
            .files
            .keys()
            .filter(|path| {
                path.strip_prefix(&prefix).is_some_and(|rest| {
                    let mut parts: Vec<&str> = rest.split('/').collect();
                    parts.pop();
                    !parts.iter().any(|part| skip.contains(part))
                })
            })
            .cloned()
            .collect())
    }
}

/// The files below a directory of the file system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskTree {
    root: PathBuf,
}

impl DiskTree {
    /// The tree whose root is the directory `root`.
    pub fn new(root: impl Into<PathBuf>) -> DiskTree {
        DiskTree { root: root.into() }
    }

    fn walk(
        &self,
        directory: &Path,
        relative: &str,
        skip: &[&str],
        found: &mut Vec<String>,
    ) -> Result<(), Error> {
        let io = |error: std::io::Error| Error::Io {
            path: relative.to_string(),
            message: error.to_string(),
        };
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io(error)),
        };
        for entry in entries {
            let entry = entry.map_err(io)?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let path = format!("{relative}/{name}");
            // A symbolic link is not followed: a link to a directory above
            // would make the walk endless.
            let kind = entry.file_type().map_err(io)?;
            if kind.is_dir() {
                if !skip.contains(&name.as_str()) {
                    self.walk(&entry.path(), &path, skip, found)?;
                }
            } else if kind.is_file() {
                found.push(path);
            }
        }
        Ok(())
    }
}

impl Tree for DiskTree {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, Error> {
        match std::fs::read(self.root.join(path)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::Io {
                path: path.to_string(),
                message: error.to_string(),
            }),
        }
    }

    fn files(&self, dir: &str, skip: &[&str]) -> Result<Vec<String>, Error> {
        let mut found = Vec::new();
        self.walk(&self.root.join(dir), dir, skip, &mut found)?;
        found.sort();
        Ok(found)
    }
}
