//! The tree snapshot, the tree hash and `clean`. Phase plan E0, 2.1, "Tree
//! hash".
//!
//! A snapshot is one line per file, `path<TAB>size<TAB>SHA-256`, sorted by
//! path; the tree hash is the SHA-256 of that text. Neither needs `git`, so
//! the host and the container compute the same value for the same files.

use crate::error::XtaskError;
use std::path::Path;
use testkit::sha256;

/// The hand-written list of paths that are not part of the tree hash.
pub const EXCLUDE_FILE: &str = "tools/xtask/tree-exclude.txt";

fn environment(text: String) -> XtaskError {
    XtaskError::Environment(text)
}

/// One line of the exclusion list.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pattern {
    /// `name` or `name/`: a file or directory of that name at any depth;
    /// with the slash, a directory only.
    Name { name: String, directory: bool },
    /// `a/b/c`: that path below the root; `*` stands for any run of
    /// characters inside one name.
    Path(Vec<String>),
}

/// Which paths a snapshot leaves out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exclusions {
    patterns: Vec<Pattern>,
    /// Paths below the root that are never listed.
    fixed: &'static [&'static str],
}

impl Exclusions {
    /// The exclusions of the tree hash: `.git` and what the lines of the
    /// exclusion list match. The list uses three forms and no other is
    /// read: `name/`, `name`, and a path with `/` inside it.
    pub fn parse(text: &str) -> Result<Exclusions, XtaskError> {
        let mut patterns = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let pattern = parse_pattern(line).ok_or_else(|| {
                environment(format!(
                    "{EXCLUDE_FILE}:{}: the line {line:?} is not `name/`, `name` or a path with `/` inside it",
                    index + 1
                ))
            })?;
            patterns.push(pattern);
        }
        Ok(Exclusions {
            patterns,
            fixed: &[".git"],
        })
    }

    /// The exclusions of `tree-snapshot --all`: `target` and `.git` below
    /// the root, nothing else.
    pub fn all() -> Exclusions {
        Exclusions {
            patterns: Vec::new(),
            fixed: &[".git", "target"],
        }
    }

    /// Whether the file or directory at `path` (relative to the root, `/`
    /// between names) is left out, with everything below it.
    pub fn excludes(&self, path: &str, directory: bool) -> bool {
        if self.fixed.contains(&path) {
            return true;
        }
        let names: Vec<&str> = path.split('/').collect();
        self.patterns.iter().any(|pattern| match pattern {
            Pattern::Name {
                name,
                directory: only_directory,
            } => (directory || !only_directory) && names.last() == Some(&name.as_str()),
            Pattern::Path(parts) => {
                parts.len() == names.len()
                    && parts
                        .iter()
                        .zip(&names)
                        .all(|(part, name)| glob_matches(part, name))
            }
        })
    }
}

fn parse_pattern(line: &str) -> Option<Pattern> {
    let plain = |name: &str| {
        !name.is_empty()
            && name != "."
            && name != ".."
            && !name.contains(['!', '[', ']', '?', '\\', '#', ' ', '\t', '\r'])
    };
    let (body, directory) = match line.strip_suffix('/') {
        Some(body) => (body, true),
        None => (line, false),
    };
    if !body.contains('/') {
        return (plain(body) && !body.contains('*')).then(|| Pattern::Name {
            name: body.to_string(),
            directory,
        });
    }
    // A path: the only form the list has is a file pattern.
    if directory {
        return None;
    }
    let parts: Vec<String> = body.split('/').map(str::to_string).collect();
    parts
        .iter()
        .all(|part| plain(part) && !part.contains("**"))
        .then_some(Pattern::Path(parts))
}

/// Whether `name` matches `pattern`, in which `*` stands for any run of
/// characters, the empty one included.
///
/// Source: the classical two-pointer wildcard match with one backtrack
/// point (the last `*` seen); written here from that description.
fn glob_matches(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(c) if name.get(n) == Some(c) => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((star_p, star_n)) => {
                    // mutant-equivalent: (+ -> *, 1 -> 0) the match goes back to
                    // the `*` itself, which sets the same backtrack point on
                    // the next step.
                    p = star_p + 1;
                    // mutant-equivalent: (+ -> *, 1 -> 0) the match retries the
                    // start that just failed, which fails again at the same
                    // place, and the stored start has moved on by one: only
                    // the first start is tried twice.
                    n = star_n + 1;
                    star = Some((star_p, star_n + 1));
                }
                None => return false,
            },
        }
    }
    pattern
        .get(p..)
        .is_some_and(|rest| rest.iter().all(|c| *c == '*'))
}

/// The SHA-256 of a file, read in pieces, and its size in bytes.
pub fn file_hash(path: &Path) -> Result<(u64, String), XtaskError> {
    use std::io::Read;
    let error = |e: std::io::Error| environment(format!("{}: {e}", path.display()));
    let mut file = std::fs::File::open(path).map_err(error)?;
    let mut hasher = sha256::Hasher::new();
    let mut buffer = vec![0u8; 1 << 16];
    let mut size: u64 = 0;
    loop {
        let read = file.read(&mut buffer).map_err(error)?;
        if read == 0 {
            break;
        }
        let piece = buffer.get(..read).unwrap_or_default();
        hasher
            .update(piece)
            .map_err(|_| environment(format!("{}: too long to hash", path.display())))?;
        size = size.saturating_add(read as u64);
    }
    Ok((size, sha256::hex(&hasher.finish())))
}

/// The SHA-256 of `text`, in hexadecimal.
pub fn text_hash(text: &[u8]) -> Result<String, XtaskError> {
    sha256::digest(text)
        .map(|digest| sha256::hex(&digest))
        .map_err(|_| environment("text too long to hash".to_string()))
}

/// The snapshot of the tree below `root`: one line per file that
/// `exclusions` does not leave out, sorted by path.
///
/// A symbolic link is listed as a file whose content is the link's target
/// text; it is not followed, so a link cannot lead the walk out of the tree
/// or into a loop.
pub fn snapshot(root: &Path, exclusions: &Exclusions) -> Result<String, XtaskError> {
    let mut lines: Vec<(String, u64, String)> = Vec::new();
    let mut pending: Vec<String> = vec![String::new()];
    while let Some(directory) = pending.pop() {
        let full = if directory.is_empty() {
            root.to_path_buf()
        } else {
            root.join(&directory)
        };
        let error = |e: std::io::Error| environment(format!("{}: {e}", full.display()));
        for entry in std::fs::read_dir(&full).map_err(error)? {
            let entry = entry.map_err(error)?;
            let name = entry.file_name().into_string().map_err(|name| {
                environment(format!(
                    "{}: the name {name:?} is not UTF-8",
                    full.display()
                ))
            })?;
            if name.contains(['\t', '\n', '\r']) {
                return Err(environment(format!(
                    "{}: the name {name:?} holds a tab or a line break",
                    full.display()
                )));
            }
            let path = if directory.is_empty() {
                name
            } else {
                format!("{directory}/{name}")
            };
            let kind = entry.file_type().map_err(error)?;
            if exclusions.excludes(&path, kind.is_dir()) {
                continue;
            }
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_symlink() {
                let target = std::fs::read_link(entry.path()).map_err(error)?;
                let target = target.to_string_lossy();
                let hash = text_hash(target.as_bytes())?;
                lines.push((path, target.len() as u64, hash));
            } else {
                let (size, hash) = file_hash(&entry.path())?;
                lines.push((path, size, hash));
            }
        }
    }
    lines.sort();
    let mut text = String::new();
    for (path, size, hash) in lines {
        text.push_str(&format!("{path}\t{size}\t{hash}\n"));
    }
    Ok(text)
}

/// The exclusions of the tree hash, read from the list in the tree.
pub fn exclusions(root: &Path) -> Result<Exclusions, XtaskError> {
    let text = std::fs::read_to_string(root.join(EXCLUDE_FILE))
        .map_err(|e| environment(format!("{EXCLUDE_FILE}: {e}")))?;
    Exclusions::parse(&text)
}

/// The tree hash of the tree below `root`: the SHA-256 of its snapshot.
pub fn tree_hash(root: &Path) -> Result<String, XtaskError> {
    text_hash(snapshot(root, &exclusions(root)?)?.as_bytes())
}

/// `clean`: removes everything in `target/` below `root` except
/// `target/gate/`, which holds the gate reports (the nightly report among
/// them, which `NT001` reads).
pub fn clean(root: &Path) -> Result<(), XtaskError> {
    let target = root.join("target");
    let entries = match std::fs::read_dir(&target) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(environment(format!("{}: {e}", target.display()))),
    };
    for entry in entries {
        let entry = entry.map_err(|e| environment(format!("{}: {e}", target.display())))?;
        if entry.file_name() == "gate" {
            continue;
        }
        let path = entry.path();
        let error = |e: std::io::Error| environment(format!("{}: {e}", path.display()));
        let kind = entry.file_type().map_err(error)?;
        if kind.is_dir() {
            std::fs::remove_dir_all(&path).map_err(error)?;
        } else {
            std::fs::remove_file(&path).map_err(error)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "mupdf-1.28.7-source/\n.DS_Store\ntarget/\npdfium-github-mirror/\npdfium-upstream/\ndocs/phases/*-report.md\n";

    // spec: none - phase plan E0, 2.1 "Tree hash": the listing covers "every
    // file below the repository root except `.git/` and the paths matched by
    // `tools/xtask/tree-exclude.txt`"; the list "holds exactly: the five
    // lines of `.gitignore` ... and `docs/phases/*-report.md`". The lines
    // mean what they mean in `.gitignore`: a name without a slash matches at
    // any depth, with a trailing slash directories only; a path with a slash
    // inside is taken from the root.
    #[test]
    fn exclusion_list_of_the_plan_matches_as_gitignore_would() {
        let list = Exclusions::parse(LIST).unwrap();
        for (path, directory) in [
            (".git", true),
            ("mupdf-1.28.7-source", true),
            ("pdfium-upstream", true),
            ("pdfium-github-mirror", true),
            ("target", true),
            ("tools/sim/target", true),
            (".DS_Store", false),
            ("docs/.DS_Store", false),
            ("docs/.DS_Store", true),
            ("docs/phases/E0-report.md", false),
            ("docs/phases/-report.md", false),
        ] {
            assert!(list.excludes(path, directory), "{path}");
        }
        for (path, directory) in [
            // A file is not a directory pattern's match.
            ("target", false),
            ("mupdf-1.28.7-source", false),
            ("targets", true),
            ("my-target", true),
            (".gitignore", false),
            ("docs/.git", true),
            ("docs", true),
            ("docs/phases", true),
            ("docs/phases/E0-plan.md", false),
            ("docs/phases/E0-report.md.orig", false),
            ("docs/phases/E0-report.txt", false),
            // The glob is anchored at the root and `*` stays in one name.
            ("x/docs/phases/E0-report.md", false),
            ("docs/phases/old/E0-report.md", false),
            ("docs/E0-report.md", false),
        ] {
            assert!(!list.excludes(path, directory), "{path}");
        }
    }

    // spec: none - phase plan E0, 2.1: "`tree-snapshot --all` lists
    // everything outside `target/` and `.git/`".
    #[test]
    fn all_excludes_only_target_and_git_below_the_root() {
        let all = Exclusions::all();
        assert!(all.excludes("target", true));
        assert!(all.excludes(".git", true));
        for path in [
            "mupdf-1.28.7-source",
            "docs/.DS_Store",
            "docs/phases/E0-report.md",
            "tools/target",
            "tools/.git",
        ] {
            assert!(!all.excludes(path, true), "{path}");
        }
    }

    // spec: none - phase plan E0, section 2: exit 2 for an environment
    // error. A line in a form the list does not use is refused with its
    // line number, never dropped.
    #[test]
    fn exclusion_line_in_another_form_is_refused_with_its_line() {
        for (bad, line) in [
            ("target/\n!target/gate\n", 2),
            ("docs/**/x\n", 1),
            ("a\nb\n[ab]\n", 3),
            ("\n", 1),
            ("/target\n", 1),
            ("docs/phases/\n", 1),
            ("*.md\n", 1),
            ("a b\n", 1),
            ("# comment\n", 1),
            ("docs//x\n", 1),
            ("docs/../x\n", 1),
            ("a?\n", 1),
        ] {
            let error = Exclusions::parse(bad).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{bad:?}");
            assert!(
                error
                    .to_string()
                    .contains(&format!("tools/xtask/tree-exclude.txt:{line}:")),
                "{bad:?}: {error}"
            );
        }
        assert!(Exclusions::parse("").is_ok());
    }

    // spec: none - the `*` of `docs/phases/*-report.md` (phase plan E0,
    // 2.1): any run of characters within one name.
    #[test]
    fn star_matches_any_run_of_characters() {
        for (pattern, name) in [
            ("*-report.md", "E0-report.md"),
            ("*-report.md", "-report.md"),
            ("*-report.md", "a-report.md-report.md"),
            ("a*b*c", "abc"),
            ("a*b*c", "aXbYbZc"),
            ("*", ""),
            ("*", "anything"),
            ("abc", "abc"),
            ("a**", "a"),
        ] {
            assert!(glob_matches(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [
            ("*-report.md", "E0-report.md.orig"),
            ("*-report.md", "report.md"),
            ("a*b*c", "ab"),
            ("a*b*c", "acb"),
            ("abc", "abcd"),
            ("abc", "ab"),
            ("", "a"),
        ] {
            assert!(!glob_matches(pattern, name), "{pattern} {name}");
        }
        assert!(glob_matches("", ""));
    }

    // spec: none - phase plan E0, 2.1: "the tree hash is the SHA-256 of that
    // listing". The value for the empty listing is the SHA-256 of the empty
    // message (FIPS 180-4), for "abc" that of appendix B.1.
    #[test]
    fn text_hash_is_sha_256_in_hexadecimal() {
        assert_eq!(
            text_hash(b"").unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            text_hash(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// SHA-256 of the empty message (FIPS 180-4).
    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    /// SHA-256 of "abc" (FIPS 180-4, appendix B.1).
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    /// SHA-256 of "target/\n", from `shasum -a 256`.
    const LIST_HASH: &str = "b53ee26e6ff1da219b0563333a76d2c9ec19eec713d6ee54e11a1edacb0e9f3d";

    /// A temporary directory of this test process, empty, with the files
    /// `files`.
    fn scratch(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("xtask-tree-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in files {
            let file = root.join(path);
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent).unwrap_or_else(|e| panic!("{e}"));
            }
            std::fs::write(&file, text).unwrap_or_else(|e| panic!("{e}"));
        }
        root
    }

    // spec: none - phase plan E0, 2.1 "Tree hash": the listing has "one line
    // (path, size, SHA-256) per file, sorted by path", directories walked to
    // the bottom; "the tree hash is the SHA-256 of that listing".
    #[test]
    fn the_snapshot_walks_every_directory_and_sorts() {
        let root = scratch(
            "walk",
            &[
                (EXCLUDE_FILE, "target/\n"),
                ("b.txt", "abc"),
                ("a/c.txt", ""),
                ("a/d/e.txt", "abc"),
                ("target/x", "abc"),
            ],
        );
        let listing = format!(
            "a/c.txt\t0\t{EMPTY}\na/d/e.txt\t3\t{ABC}\nb.txt\t3\t{ABC}\n\
             tools/xtask/tree-exclude.txt\t8\t{LIST_HASH}\n"
        );
        let exclusions = exclusions(&root).unwrap();
        assert_eq!(snapshot(&root, &exclusions).unwrap(), listing);
        assert_eq!(
            tree_hash(&root).unwrap(),
            text_hash(listing.as_bytes()).unwrap()
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    // spec: none - phase plan E0, 2.1 "Tree hash": "one line (path, size,
    // SHA-256) per file"; a symbolic link is listed with the text of its
    // target, which need not exist, and is not followed.
    #[test]
    #[cfg(unix)]
    fn a_symbolic_link_is_listed_with_the_text_of_its_target() {
        let root = scratch("link", &[(EXCLUDE_FILE, "target/\n")]);
        std::os::unix::fs::symlink("abc", root.join("l")).unwrap_or_else(|e| panic!("{e}"));
        let listing = format!("l\t3\t{ABC}\ntools/xtask/tree-exclude.txt\t8\t{LIST_HASH}\n");
        let exclusions = exclusions(&root).unwrap();
        assert_eq!(snapshot(&root, &exclusions).unwrap(), listing);
        std::fs::remove_dir_all(&root).unwrap();
    }

    // spec: none - phase plan E0, 2.1: "`cargo xtask clean` # removes target/
    // except target/gate/"; a `target` it cannot list, other than a missing
    // one, is an environment error.
    #[test]
    fn clean_of_a_target_that_is_no_directory_fails() {
        let root = scratch("clean-file", &[("target", "abc")]);
        assert!(clean(&root).is_err());
        let missing = scratch("clean-none", &[]);
        assert!(clean(&missing).is_ok());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
