//! The unit tests of [`crate::tree`], cheap enough to run within the cap
//! of a mutant (U19-E1, U28-E1). Each builds a small tree, in memory or in
//! a temporary directory, and compares what the tree gives with what the
//! documentation of [`crate::Tree`] says.

use crate::{DiskTree, Error, MemTree, Tree};

// spec: none - the documentation of `Tree::files`: "Directories whose name is
// in `skip` are not entered"; a file of that name is still listed.
#[test]
fn skip_leaves_out_directories_but_not_files_of_that_name() {
    let mut tree = MemTree::new();
    tree.insert("d/target", "");
    tree.insert("d/target/x", "");
    tree.insert("d/a/x", "");
    assert_eq!(
        tree.files("d", &["target"]),
        Ok(vec!["d/a/x".to_string(), "d/target".to_string()])
    );
}

// spec: none - the documentation of `Tree::read` and `Tree::files`: only a
// missing file or directory is `None` or empty; any other failure to read
// is an error.
#[test]
fn a_disk_tree_reports_what_it_cannot_read() {
    let root = std::env::temp_dir().join(format!("spec-coverage-tree-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("dir")).unwrap_or_else(|e| panic!("{e}"));
    std::fs::write(root.join("file"), "x").unwrap_or_else(|e| panic!("{e}"));
    let tree = DiskTree::new(&root);
    assert!(matches!(tree.read("dir"), Err(Error::Io { path, .. }) if path == "dir"));
    assert!(matches!(tree.files("file", &[]), Err(Error::Io { path, .. }) if path == "file"));
    assert_eq!(tree.read("none"), Ok(None));
    assert_eq!(tree.files("none", &[]), Ok(Vec::new()));
    std::fs::remove_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
}
