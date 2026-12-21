//! Which directory entries of a workspace are source, shared by the
//! evidence snapshot and the lints so neither can overlook a file.
use std::{fs, path::Path};

/// How a walker treats a directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// A file to read, possibly through a symbolic link.
    File,
    /// A directory to enter, possibly through a symbolic link.
    Directory,
    /// Build output, a dangling link, a link cycle or a special file.
    Skip,
}

/// Whether `path` is build output. The workspace's own `target` always is.
/// Elsewhere `target` is also a valid module name, so it needs a marker that
/// Cargo or Forgecheck leaves behind.
fn build_output(root: &Path, path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "target")
        && (path == root.join("target")
            || [
                "CACHEDIR.TAG",
                ".rustc_info.json",
                "forgecheck/workspace.lock",
            ]
            .iter()
            .any(|marker| path.join(marker).is_file()))
}

/// Classify the entry at `path`, found while walking the workspace `root`.
///
/// # Errors
///
/// A link to a directory that contains the workspace, which has no useful
/// boundary to stop at.
pub fn classify(root: &Path, path: &Path, kind: fs::FileType) -> Result<Entry, String> {
    if kind.is_file() {
        return Ok(Entry::File);
    }
    if build_output(root, path) {
        return Ok(Entry::Skip);
    }
    if kind.is_dir() {
        return Ok(Entry::Directory);
    }
    if !kind.is_symlink() {
        return Ok(Entry::Skip);
    }
    // A link that does not resolve cannot be compiled either.
    let Ok(destination) = fs::canonicalize(path) else {
        return Ok(Entry::Skip);
    };
    let root = fs::canonicalize(root).map_err(|e| format!("{}: {e}", root.display()))?;
    if destination.ancestors().any(|dir| build_output(&root, dir)) {
        return Ok(Entry::Skip);
    }
    if destination.is_file() {
        return Ok(Entry::File);
    }
    if !destination.is_dir() {
        return Ok(Entry::Skip);
    }
    if destination != root && root.starts_with(&destination) {
        return Err(format!(
            "{}: symbolic link to a directory that contains the workspace",
            path.display()
        ));
    }
    // Compare with every directory on the way here, since a cycle can pass
    // through several links.
    let cycle = path
        .ancestors()
        .skip(1)
        .map_while(|dir| fs::canonicalize(dir).ok())
        .any(|dir| dir.starts_with(&destination));
    Ok(if cycle { Entry::Skip } else { Entry::Directory })
}
