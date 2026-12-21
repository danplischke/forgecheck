//! `cargo xtask mutants`: the mutation gate. Phase plan E0, 6.10.

pub mod base;
pub mod build;
pub mod cache;
pub mod constant;
#[cfg(test)]
mod constant_tests;
pub mod copies;
pub mod costs;
pub mod coverage;
pub mod diff;
pub mod drive;
pub mod environment;
pub mod exclude;
pub use forgecheck_syntax::expr;
#[cfg(test)]
mod expr_tests;
pub mod files;
pub mod judge;
pub mod limiter;
pub mod link;
pub mod metadata;
pub mod outcome;
pub mod prepare;
pub mod report;
pub mod runner;
pub mod schedule;
pub mod schema;
pub mod scope;
pub mod select;
pub mod source;
pub mod suite;
pub mod switch;
pub mod tree;
pub mod watch;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The variable that names the directory of the pinned tools and of the
/// memory guard's pidfile and log; without it, `forgecheck-tools` beside the
/// main checkout ("a tools directory outside the workspace", plan 7.2;
/// [`tools_dir`]).
pub(crate) const TOOLS_VARIABLE: &str = "FORGECHECK_TOOLS_DIR";

/// The directory of the pinned tools and of the memory guard's pidfile
/// and log for the tree `root` (phase plan E0, 6.10, "The tools
/// directory"): `variable` (the value of `FORGECHECK_TOOLS_DIR`) when it is
/// set; otherwise `forgecheck-tools` beside the main checkout, which is the
/// parent of git's common directory, so that a git worktree below the
/// main checkout finds the same directory; and beside `root` when git
/// names no repository there.
pub fn tools_dir(root: &Path, variable: Option<OsString>) -> PathBuf {
    if let Some(directory) = variable {
        return PathBuf::from(directory);
    }
    let common = crate::repo::git_text(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    // Git prints the common directory absolute and without `..`: the
    // parent of its parent is the directory that holds the main checkout.
    common
        .ok()
        .map(|text| PathBuf::from(text.trim_end_matches('\n')))
        .and_then(|common| common.parent()?.parent().map(Path::to_path_buf))
        .map_or_else(
            || root.join("../forgecheck-tools"),
            |above| above.join("forgecheck-tools"),
        )
}
