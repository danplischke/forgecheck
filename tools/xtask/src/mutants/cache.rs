//! The cache of unviable mutants, `target/mutants/unviable.tsv`. Phase
//! plan E0, 6.10, "The build loop": rows are keyed by file, local number
//! and variant, plus a hash of the crate: its own files and those of
//! every crate it depends on, the manifests, `Cargo.lock`, the build
//! flags, the rustc version and the source of `xtask mutants`. Only
//! mutants whose error lay in their own text are cached.

use super::metadata::Package;
use super::prepare::Prepared;
use std::collections::{BTreeMap, BTreeSet};
use testkit::sha256;

/// The name of the cache below the work directory of the run.
pub const CACHE: &str = "unviable.tsv";

/// The header line of the cache.
const HEADER: &str = "file\tlocal\tmutant\thow\thash";

/// One mutant found unviable.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Row {
    /// The path of its file.
    pub file: String,
    /// Its local number in the file.
    pub local: u32,
    /// What it does.
    pub what: String,
    /// Whether a search found it (`search`), not an error in its own
    /// text (`text`).
    pub search: bool,
    /// The hash of the crates of its file when it was found.
    pub hash: String,
}

/// The hash of each file of `prepared`, by path: of every package whose
/// targets reach it, with the packages it depends on, their manifests
/// and files as `read` gives them, and `common` (lock, flags, rustc,
/// the source of the tool).
pub fn hashes(
    packages: &[Package],
    prepared: &[Prepared],
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
    common: &[u8],
) -> BTreeMap<String, String> {
    let owns = |package: &Package, file: &Prepared| {
        package
            .targets
            .iter()
            .any(|target| file.roots.contains(&target.path))
    };
    let mut package_hash: BTreeMap<&str, [u8; 32]> = BTreeMap::new();
    for package in packages {
        // The package and every package it depends on, by directory.
        let mut closure: BTreeSet<&str> = BTreeSet::new();
        let mut queue = vec![package.dir.as_str()];
        while let Some(dir) = queue.pop() {
            if !closure.insert(dir) {
                continue;
            }
            if let Some(found) = packages.iter().find(|other| other.dir == dir) {
                queue.extend(found.depends.iter().map(String::as_str));
            }
        }
        let mut hasher = sha256::Hasher::new();
        let mut feed = |bytes: &[u8]| {
            // Each part with its length, so that no two inputs run together.
            let _ = hasher.update(&(bytes.len() as u64).to_le_bytes());
            let _ = hasher.update(bytes);
        };
        for dir in &closure {
            feed(dir.as_bytes());
            let manifest = format!("{dir}/Cargo.toml");
            feed(&read(&manifest).unwrap_or_default());
            let Some(member) = packages.iter().find(|other| other.dir == *dir) else {
                continue;
            };
            let mut files: Vec<&str> = prepared
                .iter()
                .filter(|file| owns(member, file))
                .map(|file| file.path.as_str())
                .collect();
            files.sort_unstable();
            for path in files {
                feed(path.as_bytes());
                feed(&read(path).unwrap_or_default());
            }
        }
        feed(common);
        package_hash.insert(&package.dir, hasher.finish());
    }
    prepared
        .iter()
        .map(|file| {
            let mut hasher = sha256::Hasher::new();
            for package in packages.iter().filter(|package| owns(package, file)) {
                if let Some(hash) = package_hash.get(package.dir.as_str()) {
                    let _ = hasher.update(hash);
                }
            }
            (file.path.clone(), sha256::hex(&hasher.finish()))
        })
        .collect()
}

/// The rows of the cache `text`; a line that cannot be read is left out,
/// so a damaged cache costs builds, never a wrong verdict.
pub fn parse(text: &str) -> Vec<Row> {
    text.lines()
        .filter(|line| *line != HEADER)
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let row = Row {
                file: fields.next()?.to_string(),
                local: fields.next()?.parse().ok()?,
                what: fields.next()?.to_string(),
                search: match fields.next()? {
                    "search" => true,
                    "text" => false,
                    _ => return None,
                },
                hash: fields.next()?.to_string(),
            };
            fields.next().is_none().then_some(row)
        })
        .collect()
}

/// The rows of `rows` that name a mutant of `prepared` as unviable: a
/// row counts when its hash is that of its file now and the file has a
/// mutant of its number doing what it names.
pub fn hits<'r>(
    rows: &'r [Row],
    hashes: &BTreeMap<String, String>,
    prepared: &[Prepared],
) -> Vec<&'r Row> {
    rows.iter()
        .filter(|row| hashes.get(&row.file) == Some(&row.hash))
        .filter(|row| {
            prepared
                .iter()
                .filter(|file| file.path == row.file)
                .flat_map(|file| &file.copy.mutants)
                .any(|mutant| mutant.local == row.local && mutant.what == row.what)
        })
        .collect()
}

/// The text of the cache: the rows of `old` whose hash is still that of
/// their file, and `new`.
pub fn write(old: &[Row], hashes: &BTreeMap<String, String>, new: &[Row]) -> String {
    let rows: BTreeSet<&Row> = old
        .iter()
        .filter(|row| hashes.get(&row.file) == Some(&row.hash))
        .chain(new)
        .collect();
    let mut text = format!("{HEADER}\n");
    for row in rows {
        let what: String = row
            .what
            .chars()
            .map(|c| if c == '\t' || c == '\n' { ' ' } else { c })
            .collect();
        let how = if row.search { "search" } else { "text" };
        text.push_str(&format!(
            "{}\t{}\t{what}\t{how}\t{}\n",
            row.file, row.local, row.hash
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutants::exclude::Exclusions;
    use crate::mutants::metadata::Target;
    use crate::mutants::schema::{self, Crate};

    fn package(dir: &str, depends: &[&str]) -> Package {
        Package {
            name: dir.to_string(),
            dir: dir.to_string(),
            targets: vec![Target {
                kinds: vec!["lib".to_string()],
                path: format!("{dir}/lib.rs"),
            }],
            depends: depends.iter().map(|dir| dir.to_string()).collect(),
            variables: Vec::new(),
        }
    }

    fn prepared(path: &str, text: &str, roots: &[&str]) -> Prepared {
        Prepared {
            path: path.to_string(),
            copy: schema::rewrite(text, &Crate::default(), &Exclusions::default()).unwrap(),
            roots: roots.iter().map(|root| root.to_string()).collect(),
        }
    }

    /// The hashes of `a/lib.rs` and `b/lib.rs`, `a` depending on `b`,
    /// with the files `files` and the common part `common`.
    fn two(files: &[(&str, &str)], common: &str) -> (String, String) {
        let packages = [package("a", &["b"]), package("b", &[])];
        let prepared = [
            prepared("a/lib.rs", "", &["a/lib.rs"]),
            prepared("b/lib.rs", "", &["b/lib.rs"]),
        ];
        let read = |path: &str| {
            files
                .iter()
                .find(|(name, _)| *name == path)
                .map(|(_, text)| text.as_bytes().to_vec())
        };
        let found = hashes(&packages, &prepared, &read, common.as_bytes());
        (found["a/lib.rs"].clone(), found["b/lib.rs"].clone())
    }

    // spec: none - phase plan E0, 6.10, "The build loop": the hash covers
    // "the crate's own files and those of every crate it depends on; the
    // manifests, `Cargo.lock` and the build flags; the rustc version" and
    // the tool: a change to any of them makes the rows of the crate stale,
    // a change elsewhere leaves them.
    #[test]
    fn a_hash_follows_the_crate_and_what_it_depends_on() {
        let files = [
            ("a/lib.rs", "a"),
            ("b/lib.rs", "b"),
            ("a/Cargo.toml", "[a]"),
            ("b/Cargo.toml", "[b]"),
        ];
        let base = two(&files, "lock");
        assert_eq!(base.0.len(), 64);
        assert_ne!(base.0, base.1);
        assert_eq!(two(&files, "lock"), base);
        // The file of the crate depended on: both change.
        let mut changed = files;
        changed[1].1 = "b2";
        let (a, b) = two(&changed, "lock");
        assert!(a != base.0 && b != base.1);
        // A file of `a`: only `a`.
        let mut changed = files;
        changed[0].1 = "a2";
        let (a, b) = two(&changed, "lock");
        assert!(a != base.0 && b == base.1);
        // A manifest of `a`: only `a`.
        let mut changed = files;
        changed[2].1 = "[a2]";
        let (a, b) = two(&changed, "lock");
        assert!(a != base.0 && b == base.1);
        // A manifest of `b`: both.
        let mut changed = files;
        changed[3].1 = "[b2]";
        let (a, b) = two(&changed, "lock");
        assert!(a != base.0 && b != base.1);
        // The lock, flags, rustc or the tool: both.
        let (a, b) = two(&files, "lock2");
        assert!(a != base.0 && b != base.1);
        // Parts do not run together: "ab" + "" is not "a" + "b".
        let mut moved = files;
        moved[0].1 = "ab";
        moved[1].1 = "";
        let mut split = files;
        split[0].1 = "a";
        split[1].1 = "b";
        assert_ne!(two(&moved, "lock").0, two(&split, "lock").0);
    }

    // spec: none - phase plan E0, 6.10, "The build loop": a cached row
    // removes its mutant only while the crate's hash is unchanged and the
    // file still has that mutant ("keyed by file key, local number and
    // variant"); stale rows are dropped when the cache is written, and a
    // line that cannot be read is ignored; as built in A19a sub-step 3b,
    // (4), a row says whether its mutant was found by its own text or by a
    // search.
    #[test]
    fn a_row_counts_only_for_the_same_crate_and_mutant() {
        let file = prepared("a/lib.rs", "fn f(a: u8) -> bool { a < 1 }\n", &["a/lib.rs"]);
        let what = file.copy.mutants[1].what.clone();
        let other = file.copy.mutants[2].what.clone();
        let hashes: BTreeMap<String, String> = [("a/lib.rs".to_string(), "h".to_string())].into();
        let row = |local: u32, what: &str, search: bool, hash: &str| Row {
            file: "a/lib.rs".to_string(),
            local,
            what: what.to_string(),
            search,
            hash: hash.to_string(),
        };
        let text = write(
            &[row(0, &other, false, "old")],
            &hashes,
            &[row(1, &what, true, "h"), row(2, &what, false, "h")],
        );
        assert_eq!(
            text,
            format!("{HEADER}\na/lib.rs\t1\t{what}\tsearch\th\na/lib.rs\t2\t{what}\ttext\th\n")
        );
        let mut rows = parse(&format!(
            "{text}broken line\na/lib.rs\tx\ty\ttext\th\na/lib.rs\t3\ty\tother\th\n"
        ));
        assert_eq!(rows, [row(1, &what, true, "h"), row(2, &what, false, "h")]);
        rows.push(row(0, &other, false, "old"));
        let found = hits(&rows, &hashes, std::slice::from_ref(&file));
        // Row 2 names a mutant that does something else now; row 0 is stale.
        assert_eq!(found, [&rows[0]]);
    }

    // spec: none - phase plan E0, 6.10: the cache is a TSV file of one
    // row per line, so a description that holds a tab or a line break is
    // written without it.
    #[test]
    fn a_description_never_breaks_a_row() {
        let row = Row {
            file: "f.rs".to_string(),
            local: 3,
            what: "a\tb\nc".to_string(),
            search: false,
            hash: "h".to_string(),
        };
        let hashes: BTreeMap<String, String> = [("f.rs".to_string(), "h".to_string())].into();
        let text = write(&[], &hashes, &[row]);
        assert_eq!(text, format!("{HEADER}\nf.rs\t3\ta b c\ttext\th\n"));
    }

    /// The hash of `a/lib.rs` when `a` depends on `depends`, and the
    /// prepared files of `a`, all reached from `a/lib.rs`, are `files`
    /// in that order, each holding `x`.
    fn of_a(depends: &[&str], files: &[&str]) -> String {
        let packages = [package("a", depends)];
        let prepared: Vec<Prepared> = files
            .iter()
            .map(|path| prepared(path, "", &["a/lib.rs"]))
            .collect();
        let read = |_: &str| Some(b"x".to_vec());
        hashes(&packages, &prepared, &read, b"lock")["a/lib.rs"].clone()
    }

    // spec: none - phase plan E0, 6.10, "The build loop": the hash covers
    // "the crate's own files and those of every crate it depends on": which
    // crates it depends on, and which files it has, by name, count; the
    // order in which the files were prepared does not.
    #[test]
    fn a_hash_follows_the_names_not_the_order() {
        let base = of_a(&["c"], &["a/lib.rs", "a/m.rs"]);
        assert_eq!(of_a(&["c"], &["a/m.rs", "a/lib.rs"]), base);
        assert_ne!(of_a(&["d"], &["a/lib.rs", "a/m.rs"]), base);
        assert_ne!(of_a(&["c"], &["a/lib.rs", "a/n.rs"]), base);
    }
}
