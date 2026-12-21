//! File inventory shared by lint rules and workspace gates.
use crate::error::{Finding, XtaskError};
use forgecheck_syntax::files;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
/// The files of a tree the process checks read: path relative to the root,
/// with `/` between the parts, and content. A file whose content no check
/// reads (anything below a crate that is neither Rust source nor the
/// manifest) is present with empty content.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// Path and content.
    pub files: BTreeMap<String, Vec<u8>>,
}

impl Facts {
    /// Read a UTF-8 input by relative path.
    pub fn text(&self, path: &str) -> Option<&str> {
        self.files
            .get(path)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
    }

    /// The paths below `prefix`, which ends with `/`, with their content.
    pub fn below<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = (&'a str, &'a [u8])> + 'a {
        self.files
            .range(prefix.to_string()..)
            .take_while(move |(path, _)| path.starts_with(prefix))
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
    }

    /// The directories directly below `crates/` and `tools/` that hold a
    /// `Cargo.toml`.
    pub fn crates(&self) -> BTreeSet<String> {
        self.files
            .keys()
            .filter_map(|path| path.strip_suffix("/Cargo.toml"))
            .filter(|dir| {
                dir.strip_prefix("crates/")
                    .or_else(|| dir.strip_prefix("tools/"))
                    .is_some_and(|name| !name.is_empty() && !name.contains('/'))
            })
            .map(str::to_string)
            .collect()
    }
}

/// Construct one diagnostic.
pub fn finding(
    code: &'static str,
    location: impl Into<String>,
    text: impl Into<String>,
) -> Finding {
    Finding {
        code,
        location: location.into(),
        text: text.into(),
    }
}

/// Describe an input or workspace failure.
pub fn environment(text: String) -> XtaskError {
    XtaskError::Environment(text)
}

/// The names in a directory, sorted; none when it does not exist.
pub fn names_in(directory: &Path) -> Result<Vec<(String, std::fs::FileType)>, XtaskError> {
    let error = |e: std::io::Error| environment(format!("{}: {e}", directory.display()));
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(error(e)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(error)?;
        let kind = entry.file_type().map_err(error)?;
        names.push((entry.file_name().to_string_lossy().into_owned(), kind));
    }
    names.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(names)
}

/// Adds the files below `root/directory` to `facts`. `content` says for a
/// path whether its bytes are read; `deep` whether directories are entered.
/// Symbolic links are followed; build output is not entered
/// ([`forgecheck_syntax::files`]).
pub fn gather(
    facts: &mut Facts,
    root: &Path,
    directory: &str,
    deep: bool,
    content: &dyn Fn(&str) -> bool,
) -> Result<(), XtaskError> {
    let mut pending = vec![directory.to_string()];
    while let Some(current) = pending.pop() {
        for (name, kind) in names_in(&root.join(&current))? {
            let path = format!("{current}/{name}");
            let entry = files::classify(root, &root.join(&path), kind).map_err(environment)?;
            if entry == files::Entry::Directory {
                if deep {
                    pending.push(path);
                }
            } else if entry == files::Entry::File {
                let bytes = if content(&path) {
                    let full = root.join(&path);
                    std::fs::read(&full)
                        .map_err(|e| environment(format!("{}: {e}", full.display())))?
                } else {
                    Vec::new()
                };
                facts.files.insert(path, bytes);
            }
        }
    }
    Ok(())
}
