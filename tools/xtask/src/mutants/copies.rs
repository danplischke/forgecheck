//! The two copies of the working tree below `target/mutants/`: which is
//! which, how an interrupted run's renames are undone, and which files a
//! copy holds. Phase plan E0, 6.10, "Two trees".

use std::collections::BTreeSet;

/// The file in each copy that says which copy it is.
pub const MARKER: &str = ".mutants-copy";

/// The copy with the original text.
pub const PLAIN: &str = "plain";

/// The copy with the rewritten text.
pub const REWRITTEN: &str = "rewritten";

/// The name a copy has while it is built or tested.
pub const TREE: &str = "tree";

/// What the copies leave out, by the start of the path: `specs/` is most
/// of the tracked bytes. Some tests read it (the Arlington model, the
/// texts of the specifications), so each copy has [`LINKED`] instead.
const LEFT_OUT: &str = "specs/";

/// The link in each copy to the checkout's `specs/`: read through it, the
/// copy needs none of those bytes, and the sandbox of a test still denies
/// every write to the checkout (plan 6.10, "Two trees", as built in A19a
/// step 7b).
pub const LINKED: &str = "specs";

/// The renames, as `(from, to)` below `dir`, that give each copy found
/// its own name again; `found` is each of `plain`, `rewritten` and
/// `tree` that is there, with the text of its marker if it has one. A
/// copy without a marker under its own name was being made when its run
/// ended and keeps its name.
///
/// # Errors
///
/// A `tree` without a marker, a marker that names no copy, two
/// directories that are the same copy, and a rename onto a name that is
/// taken.
pub fn settle(dir: &str, found: &[(&str, Option<&str>)]) -> Result<Vec<(String, String)>, String> {
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for &(name, marker) in found {
        let copy = match marker {
            None if name == TREE => {
                return Err(format!(
                    "{dir}/{name} has no marker {MARKER}: it is no copy of a run; remove it"
                ));
            }
            None => name,
            Some(copy @ (PLAIN | REWRITTEN)) => copy,
            Some(other) => {
                return Err(format!(
                    "the marker of {dir}/{name} says `{other}`, not {PLAIN} or {REWRITTEN}"
                ));
            }
        };
        if let Some((first, _)) = seen.iter().find(|(_, seen)| *seen == copy) {
            return Err(format!(
                "{dir}/{first} and {dir}/{name} are both the copy {copy}"
            ));
        }
        seen.push((name, copy));
    }
    let mut renames = Vec::new();
    for &(name, copy) in &seen {
        if name == copy {
            continue;
        }
        if seen.iter().any(|(other, _)| *other == copy) {
            return Err(format!(
                "{dir}/{name} cannot be renamed to {copy}, which is taken"
            ));
        }
        renames.push((name.to_string(), copy.to_string()));
    }
    Ok(renames)
}

/// The paths of `listed`, the files of the working tree, that a copy
/// holds.
///
/// # Errors
///
/// A file of the working tree named like the marker.
pub fn wanted(listed: &[String]) -> Result<BTreeSet<&str>, String> {
    if listed.iter().any(|path| path == MARKER) {
        return Err(format!(
            "{MARKER} is a file of the working tree; it names the copies' marker"
        ));
    }
    Ok(listed
        .iter()
        .map(String::as_str)
        .filter(|path| !path.starts_with(LEFT_OUT))
        .collect())
}

/// The files of `present`, the files a copy holds, that are not
/// `wanted`, apart from the marker and the link: those it removes.
pub fn stale<'a>(present: &'a BTreeSet<String>, wanted: &BTreeSet<&str>) -> Vec<&'a str> {
    present
        .iter()
        .map(String::as_str)
        .filter(|path| *path != MARKER && *path != LINKED && !wanted.contains(path))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn renames(found: &[(&str, Option<&str>)]) -> Result<Vec<(String, String)>, String> {
        settle("target/mutants", found)
    }

    fn pairs(list: &[(&str, &str)]) -> Result<Vec<(String, String)>, String> {
        Ok(list
            .iter()
            .map(|(from, to)| (from.to_string(), to.to_string()))
            .collect())
    }

    // spec: none - plan 6.10, "Two trees": "a run that starts in any other
    // state (an earlier run killed before, between or after the two
    // renames: `tree` missing, or `tree` holding either copy, with or
    // without the other names) first renames each copy it finds back to
    // its own name".
    #[test]
    fn each_state_a_run_can_leave_is_put_right() {
        let plain = Some(PLAIN);
        let rewritten = Some(REWRITTEN);
        // First run, and a run that ended in order.
        assert_eq!(renames(&[]), pairs(&[]));
        assert_eq!(
            renames(&[(PLAIN, plain), (REWRITTEN, rewritten)]),
            pairs(&[])
        );
        // Killed while building: `rewritten` is `tree`.
        assert_eq!(
            renames(&[(PLAIN, plain), (TREE, rewritten)]),
            pairs(&[(TREE, REWRITTEN)])
        );
        // Killed between the two renames before the tests.
        assert_eq!(renames(&[(TREE, rewritten)]), pairs(&[(TREE, REWRITTEN)]));
        // Killed while testing: `plain` is `tree`.
        assert_eq!(
            renames(&[(REWRITTEN, rewritten), (TREE, plain)]),
            pairs(&[(TREE, PLAIN)])
        );
        assert_eq!(renames(&[(TREE, plain)]), pairs(&[(TREE, PLAIN)]));
        // Killed while a copy was first made, before its marker.
        assert_eq!(renames(&[(PLAIN, None), (REWRITTEN, None)]), pairs(&[]));
    }

    // spec: none - plan 6.10, "Two trees": "a copy is known by its
    // content, not by its name"; what is not known is not guessed.
    #[test]
    fn what_is_no_copy_of_a_run_is_refused() {
        assert_eq!(
            renames(&[(TREE, None)]),
            Err(
                "target/mutants/tree has no marker .mutants-copy: it is no copy of a run; \
                 remove it"
                    .to_string()
            )
        );
        assert_eq!(
            renames(&[(PLAIN, Some("tree"))]),
            Err(
                "the marker of target/mutants/plain says `tree`, not plain or rewritten"
                    .to_string()
            )
        );
        assert_eq!(
            renames(&[(PLAIN, Some(PLAIN)), (TREE, Some(PLAIN))]),
            Err("target/mutants/plain and target/mutants/tree are both the copy plain".to_string())
        );
        assert_eq!(
            renames(&[(PLAIN, Some(REWRITTEN)), (REWRITTEN, None)]),
            Err(
                "target/mutants/plain and target/mutants/rewritten are both the copy rewritten"
                    .to_string()
            )
        );
        // No run swaps the two copies, so a swap is not undone.
        assert_eq!(
            renames(&[(PLAIN, Some(REWRITTEN)), (REWRITTEN, Some(PLAIN))]),
            Err("target/mutants/plain cannot be renamed to rewritten, which is taken".to_string())
        );
    }

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|path| path.to_string()).collect()
    }

    // spec: none - plan 6.10, "Two trees": the copies hold the working
    // tree, "`specs/` ... is left out of the copies".
    #[test]
    fn a_copy_holds_the_working_tree_without_specs() {
        let listed = strings(&["Cargo.toml", "specs/a.pdf", "crates/specs/x.rs", "specsx"]);
        let found: Vec<&str> = wanted(&listed).unwrap().into_iter().collect();
        assert_eq!(found, ["Cargo.toml", "crates/specs/x.rs", "specsx"]);
        assert_eq!(
            wanted(&strings(&["a", ".mutants-copy"])),
            Err(
                ".mutants-copy is a file of the working tree; it names the copies' marker"
                    .to_string()
            )
        );
        assert!(wanted(&strings(&["a/.mutants-copy"])).is_ok());
    }

    // spec: none - plan 6.10, "Two trees": each copy is "brought up to
    // date"; a file the working tree no longer has must not stay, or a
    // `mod` could still find it.
    #[test]
    fn what_the_working_tree_lost_is_removed_but_the_marker() {
        let linked: BTreeSet<String> = strings(&[MARKER, "specs", "gone.rs"]).into_iter().collect();
        assert_eq!(stale(&linked, &BTreeSet::new()), ["gone.rs"]);
        let present: BTreeSet<String> = strings(&[".mutants-copy", "a.rs", "gone.rs", "d/old.rs"])
            .into_iter()
            .collect();
        let wanted: BTreeSet<&str> = ["a.rs", "new.rs"].into_iter().collect();
        assert_eq!(stale(&present, &wanted), ["d/old.rs", "gone.rs"]);
    }
}
