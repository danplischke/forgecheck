//! Reads of constants across the files of a crate. Phase plan E0, 6.10,
//! "Constants", as built in A19a sub-step 3c: an outward read of a file
//! is looked up per root in a map of the module-level items of the
//! analysed files; it is linked only when every root that compiles the
//! reader names the same item by the same written path. Re-exports are
//! not followed.

use super::schema::{Base, Export, Link, Links, Outward, Target};
use std::collections::{BTreeMap, BTreeSet};

/// What the analysis of one file to be mutated tells the linking.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// Its reads that it cannot resolve alone ([`super::schema::Analysis::outward`]).
    pub outward: Vec<Outward>,
    /// Its module-level `use` paths ([`super::schema::Analysis::imports`]).
    pub imports: Vec<Outward>,
    /// Its module-level items ([`super::schema::Analysis::exports`]).
    pub exports: Vec<Export>,
}

/// By the path of a crate root, the files it compiles, each with the
/// module paths at which it reaches them ([`super::files::Reached::modules`]).
pub type Roots = BTreeMap<String, BTreeMap<String, Vec<Vec<String>>>>;

/// The links of every analysed file, and where each read into another
/// file points, so that the numbers of that file's mutants can be filled
/// in once it is written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Linked {
    /// By path, what the writing of the file needs.
    pub links: BTreeMap<String, Links>,
    /// Each read into another file: the reader, the index of the read,
    /// the file of the item and the item.
    remote: Vec<(String, usize, String, usize)>,
}

/// The links of the files `facts`, compiled as `roots` says; `words`
/// gives, by path of every file of the crates, the number of tokens of
/// each name of an item in `facts`.
pub fn link(
    facts: &BTreeMap<String, Facts>,
    roots: &Roots,
    words: &BTreeMap<String, BTreeMap<String, usize>>,
) -> Linked {
    // By root, the items by absolute path; `None` where two share one.
    let mut items: BTreeMap<&str, BTreeMap<Vec<String>, Option<Found<'_>>>> = BTreeMap::new();
    for (root, files) in roots {
        let map = items.entry(root.as_str()).or_default();
        for (path, modules) in files {
            let ([module], Some((file, found))) = (modules.as_slice(), facts.get_key_value(path))
            else {
                continue;
            };
            for export in &found.exports {
                let mut own = module.clone();
                own.extend(export.module.iter().cloned());
                let mut key = own.clone();
                key.push(export.name.clone());
                let value = Found {
                    file: file.as_str(),
                    item: export.item,
                    switch: written(module),
                    module: written(&own),
                    array: export.array,
                };
                map.entry(key)
                    .and_modify(|shared| *shared = None)
                    .or_insert(Some(value));
            }
        }
    }
    let resolve = |reader: &str, form: &Outward| -> Option<Found<'_>> {
        let mut agreed: Option<Found> = None;
        for (root, files) in roots {
            let Some(modules) = files.get(reader) else {
                continue;
            };
            let [module] = modules.as_slice() else {
                return None;
            };
            let mut path = match form.base {
                Base::Crate => Vec::new(),
                Base::Up(steps) => module.get(..module.len().checked_sub(steps)?)?.to_vec(),
            };
            path.extend(form.segments.iter().cloned());
            let found = items.get(root.as_str())?.get(&path)?.clone()?;
            if agreed.as_ref().is_some_and(|agreed| *agreed != found) {
                return None;
            }
            agreed = Some(found);
        }
        agreed
    };
    let mut linked = Linked {
        links: facts
            .keys()
            .map(|path| (path.clone(), Links::default()))
            .collect(),
        remote: Vec::new(),
    };
    // By reader, file and item: the tokens of the item's name that a
    // linked read or a `use` of it accounts for.
    let mut accounted: BTreeMap<(&str, &str, usize), usize> = BTreeMap::new();
    for (reader, found) in facts {
        for (index, form) in found.outward.iter().enumerate() {
            let Some(target) = resolve(reader, form) else {
                continue;
            };
            let name = form.segments.last().cloned().unwrap_or_default();
            let link = if target.file == reader {
                Link::Own {
                    item: target.item,
                    prefix: target.module,
                }
            } else {
                if let Some(links) = linked.links.get_mut(target.file) {
                    *links.elsewhere.entry(target.item).or_insert(0) += 1;
                }
                if form.last == name {
                    *accounted
                        .entry((reader, target.file, target.item))
                        .or_insert(0) += 1;
                }
                linked
                    .remote
                    .push((reader.clone(), index, target.file.to_string(), target.item));
                Link::Other(Target {
                    switch: target.switch,
                    module: target.module,
                    name,
                    array: target.array,
                    ids: Vec::new(),
                })
            };
            if let Some(links) = linked.links.get_mut(reader) {
                links.reads.insert(index, link);
            }
        }
        for form in &found.imports {
            let Some(target) = resolve(reader, form) else {
                continue;
            };
            if target.file != reader && form.segments.last() == Some(&form.last) {
                *accounted
                    .entry((reader, target.file, target.item))
                    .or_insert(0) += 1;
            }
        }
    }
    for (path, found) in facts {
        // The files of the crates that compile `path`.
        let crates: BTreeSet<&str> = roots
            .values()
            .filter(|files| files.contains_key(path))
            .flat_map(|files| files.keys().map(String::as_str))
            .filter(|other| *other != path)
            .collect();
        let mixed: BTreeSet<usize> = found
            .exports
            .iter()
            .filter(|export| {
                crates.iter().any(|other| {
                    let tokens = words
                        .get(*other)
                        .and_then(|words| words.get(&export.name))
                        .copied()
                        .unwrap_or(0);
                    let known = accounted
                        .get(&(*other, path.as_str(), export.item))
                        .copied()
                        .unwrap_or(0);
                    tokens > known
                })
            })
            .map(|export| export.item)
            .collect();
        if let Some(links) = linked.links.get_mut(path) {
            links.mixed = mixed;
        }
    }
    linked
}

/// An item found at an absolute path, with the written paths of its
/// file's module and its own.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found<'f> {
    file: &'f str,
    item: usize,
    switch: String,
    module: String,
    array: bool,
}

/// `crate::` and the names of `path`, each followed by `::`.
fn written(path: &[String]) -> String {
    let mut text = String::from("crate::");
    for name in path {
        text.push_str(name);
        text.push_str("::");
    }
    text
}

impl Linked {
    /// Fills in the numbers of the mutants of each item read from another
    /// file, from `ids` (by path, [`super::schema::Rewrite::ids`]); gives
    /// the readers whose writing changes by it.
    pub fn fill(&mut self, ids: &BTreeMap<String, Vec<Vec<u32>>>) -> BTreeSet<String> {
        let mut readers = BTreeSet::new();
        for (reader, index, file, item) in &self.remote {
            let found = ids
                .get(file)
                .and_then(|items| items.get(*item))
                .cloned()
                .unwrap_or_default();
            if found.is_empty() {
                continue;
            }
            let read = self
                .links
                .get_mut(reader)
                .and_then(|links| links.reads.get_mut(index));
            if let Some(Link::Other(target)) = read {
                target.ids = found;
                readers.insert(reader.clone());
            }
        }
        readers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(base: Base, path: &str, last: &str) -> Outward {
        Outward {
            base,
            segments: path.split("::").map(str::to_string).collect(),
            last: last.to_string(),
        }
    }

    fn export(item: usize, name: &str, module: &[&str]) -> Export {
        Export {
            item,
            name: name.to_string(),
            module: module.iter().map(|name| name.to_string()).collect(),
            array: false,
        }
    }

    /// A root that compiles `files`, each at the module paths given as
    /// `a::b` (the empty string for the crate root).
    fn root(files: &[(&str, &[&str])]) -> BTreeMap<String, Vec<Vec<String>>> {
        files
            .iter()
            .map(|(path, modules)| {
                let modules = modules
                    .iter()
                    .map(|module| {
                        module
                            .split("::")
                            .filter(|name| !name.is_empty())
                            .map(str::to_string)
                            .collect()
                    })
                    .collect();
                (path.to_string(), modules)
            })
            .collect()
    }

    fn target(switch: &str, module: &str, name: &str, ids: &[u32]) -> Link {
        Link::Other(Target {
            switch: switch.to_string(),
            module: module.to_string(),
            name: name.to_string(),
            array: false,
            ids: ids.to_vec(),
        })
    }

    fn counts(list: &[(&str, &[(&str, usize)])]) -> BTreeMap<String, BTreeMap<String, usize>> {
        list.iter()
            .map(|(path, words)| {
                let words = words
                    .iter()
                    .map(|(word, count)| (word.to_string(), *count))
                    .collect();
                (path.to_string(), words)
            })
            .collect()
    }

    /// `c/a.rs` at `a` with `N` and `inner::T`; `c/b.rs` at `b` with `X`
    /// and the reads `reads`.
    fn crate_of_two(reads: Vec<Outward>) -> BTreeMap<String, Facts> {
        [
            (
                "c/a.rs".to_string(),
                Facts {
                    exports: vec![export(0, "N", &[]), export(1, "T", &["inner"])],
                    ..Facts::default()
                },
            ),
            (
                "c/b.rs".to_string(),
                Facts {
                    outward: reads,
                    exports: vec![export(0, "X", &[])],
                    ..Facts::default()
                },
            ),
        ]
        .into()
    }

    // spec: none - phase plan E0, 6.10, "Constants", as built in A19a
    // sub-step 3c, (3) and (4): a read that its file cannot resolve is
    // looked up from the file's module path; it is linked to an item of
    // another file by the absolute path of that file's module (where its
    // `__m` stands) and of the item's own module, or to an item of the
    // same file by an absolute prefix; a path that names no item at
    // module level (a re-export, which is not followed) stays as it is;
    // each item counts the reads of it in other files.
    #[test]
    fn a_read_is_linked_to_the_item_it_names() {
        let facts = crate_of_two(vec![
            form(Base::Crate, "a::N", "N"),
            form(Base::Up(1), "a::inner::T", "T"),
            form(Base::Crate, "N", "N"),
            form(Base::Crate, "b::X", "X"),
            form(Base::Up(2), "a::N", "N"),
        ]);
        let roots: Roots = [(
            "c/lib.rs".to_string(),
            root(&[("c/lib.rs", &[""]), ("c/a.rs", &["a"]), ("c/b.rs", &["b"])]),
        )]
        .into();
        let linked = link(&facts, &roots, &BTreeMap::new());
        let b = &linked.links["c/b.rs"];
        assert_eq!(
            b.reads,
            [
                (0, target("crate::a::", "crate::a::", "N", &[])),
                (1, target("crate::a::", "crate::a::inner::", "T", &[])),
                (
                    3,
                    Link::Own {
                        item: 0,
                        prefix: "crate::b::".to_string()
                    }
                ),
            ]
            .into()
        );
        assert_eq!(linked.links["c/a.rs"].elsewhere, [(0, 1), (1, 1)].into());
        assert!(linked.links["c/b.rs"].elsewhere.is_empty());
        let mut linked = linked;
        let readers = linked.fill(&[("c/a.rs".to_string(), vec![vec![3, 4], vec![7]])].into());
        assert_eq!(readers, ["c/b.rs".to_string()].into());
        let b = &linked.links["c/b.rs"];
        assert_eq!(
            b.reads[&0],
            target("crate::a::", "crate::a::", "N", &[3, 4])
        );
        assert_eq!(
            b.reads[&1],
            target("crate::a::", "crate::a::inner::", "T", &[7])
        );
        // A reader at the crate root: the paths are those of the item.
        let mut top = crate_of_two(Vec::new());
        top.insert(
            "c/lib.rs".to_string(),
            Facts {
                outward: vec![form(Base::Up(0), "a::inner::T", "T")],
                exports: vec![export(0, "R", &[])],
                ..Facts::default()
            },
        );
        let linked = link(&top, &roots, &BTreeMap::new());
        assert_eq!(
            linked.links["c/lib.rs"].reads,
            [(0, target("crate::a::", "crate::a::inner::", "T", &[]))].into()
        );
    }

    // spec: none - phase plan E0, 6.10, "Constants", as built in A19a
    // sub-step 3c, (1) and (3): a read is linked only when every root
    // that compiles its file finds the same item by the same written
    // path; a file reached at two module paths in one root, or at
    // different ones in two roots, keeps its reads, and so does a read
    // of a name that two items of one module carry (alternatives under
    // `cfg`).
    #[test]
    fn a_read_is_linked_only_where_all_roots_agree() {
        let reads = vec![form(Base::Up(1), "a::N", "N")];
        let one = root(&[("c/a.rs", &["a"]), ("c/b.rs", &["b"])]);
        // The reader at two paths in one root.
        let roots: Roots = [(
            "c/lib.rs".to_string(),
            root(&[("c/a.rs", &["a"]), ("c/b.rs", &["b", "z::b"])]),
        )]
        .into();
        let linked = link(&crate_of_two(reads.clone()), &roots, &BTreeMap::new());
        assert!(linked.links["c/b.rs"].reads.is_empty());
        // Two roots at the same paths: linked.
        let roots: Roots = [
            ("c/lib.rs".to_string(), one.clone()),
            ("c/main.rs".to_string(), one.clone()),
        ]
        .into();
        let linked = link(&crate_of_two(reads.clone()), &roots, &BTreeMap::new());
        assert_eq!(linked.links["c/b.rs"].reads.len(), 1);
        // The reader at different paths in two roots.
        let roots: Roots = [
            ("c/lib.rs".to_string(), one.clone()),
            (
                "c/main.rs".to_string(),
                root(&[("c/a.rs", &["a"]), ("c/b.rs", &["m::b"])]),
            ),
        ]
        .into();
        let linked = link(&crate_of_two(reads.clone()), &roots, &BTreeMap::new());
        assert!(linked.links["c/b.rs"].reads.is_empty());
        // The same reader path, but another file at `a` in the second root.
        let mut facts = crate_of_two(reads.clone());
        facts.insert(
            "c/a2.rs".to_string(),
            Facts {
                exports: vec![export(0, "N", &[])],
                ..Facts::default()
            },
        );
        let roots: Roots = [
            ("c/lib.rs".to_string(), one.clone()),
            (
                "c/main.rs".to_string(),
                root(&[("c/a2.rs", &["a"]), ("c/b.rs", &["b"])]),
            ),
        ]
        .into();
        let linked = link(&facts, &roots, &BTreeMap::new());
        assert!(linked.links["c/b.rs"].reads.is_empty());
        assert!(linked.links["c/a.rs"].elsewhere.is_empty());
        // Two items `N` in one module.
        let mut facts = crate_of_two(reads);
        if let Some(a) = facts.get_mut("c/a.rs") {
            a.exports.push(export(2, "N", &[]));
        }
        let roots: Roots = [("c/lib.rs".to_string(), one)].into();
        let linked = link(&facts, &roots, &BTreeMap::new());
        assert!(linked.links["c/b.rs"].reads.is_empty());
    }

    // spec: none - phase plan E0, 6.10, "Constants", as built in A19a
    // sub-step 3c, (5): an item is mixed when another file of its crates
    // has a token of its name that is neither a linked read of it nor the
    // last name of a `use` that resolves to it; a file that is not
    // analysed (test code, excluded) counts with all its tokens.
    #[test]
    fn an_item_is_mixed_by_uses_that_keep_the_original() {
        let roots: Roots = [(
            "c/lib.rs".to_string(),
            root(&[
                ("c/lib.rs", &[""]),
                ("c/a.rs", &["a"]),
                ("c/b.rs", &["b"]),
                ("c/t.rs", &["t"]),
            ]),
        )]
        .into();
        // `use crate::a::N; … N` and `use crate::a::inner::T as Z; … Z`.
        let mut facts = crate_of_two(vec![
            form(Base::Crate, "a::N", "N"),
            form(Base::Crate, "a::inner::T", "Z"),
        ]);
        if let Some(b) = facts.get_mut("c/b.rs") {
            b.imports = vec![
                form(Base::Crate, "a::N", "N"),
                form(Base::Crate, "a::inner::T", "T"),
            ];
        }
        let words = counts(&[
            ("c/a.rs", &[("N", 5), ("T", 3)]),
            ("c/b.rs", &[("N", 2), ("T", 1), ("Z", 1)]),
        ]);
        let linked = link(&facts, &roots, &words);
        assert!(linked.links["c/a.rs"].mixed.is_empty());
        // One more `N` in the reader: a read the file keeps.
        let more = counts(&[("c/b.rs", &[("N", 3), ("T", 1)])]);
        let linked = link(&facts, &roots, &more);
        assert_eq!(linked.links["c/a.rs"].mixed, [0].into());
        // A file of the crate that is not analysed.
        let test = counts(&[("c/b.rs", &[("N", 2), ("T", 1)]), ("c/t.rs", &[("T", 1)])]);
        let linked = link(&facts, &roots, &test);
        assert_eq!(linked.links["c/a.rs"].mixed, [1].into());
        // A file of another crate does not count.
        let mut other = roots.clone();
        other.insert("d/lib.rs".to_string(), root(&[("d/lib.rs", &[""])]));
        let words = counts(&[("c/b.rs", &[("N", 2), ("T", 1)]), ("d/lib.rs", &[("N", 4)])]);
        let linked = link(&facts, &other, &words);
        assert!(linked.links["c/a.rs"].mixed.is_empty());
    }

    // spec: none - phase plan E0, 6.10, "Constants", as built in A19a
    // sub-step 3c, (5): a `use` in another file accounts for one token of
    // the item's name, and only when its last name is that name; without
    // a linked read, a second token leaves the item mixed.
    #[test]
    fn a_use_alone_accounts_for_one_token_of_the_name_it_keeps() {
        let roots: Roots = [(
            "c/lib.rs".to_string(),
            root(&[("c/lib.rs", &[""]), ("c/a.rs", &["a"]), ("c/b.rs", &["b"])]),
        )]
        .into();
        let mut facts = crate_of_two(Vec::new());
        if let Some(b) = facts.get_mut("c/b.rs") {
            b.imports = vec![
                form(Base::Crate, "a::N", "N"),
                form(Base::Crate, "a::inner::T", "Z"),
            ];
        }
        let words = counts(&[("c/b.rs", &[("N", 2), ("T", 1)])]);
        let linked = link(&facts, &roots, &words);
        assert_eq!(linked.links["c/a.rs"].mixed, [0, 1].into());
        let words = counts(&[("c/b.rs", &[("N", 1)])]);
        let linked = link(&facts, &roots, &words);
        assert!(linked.links["c/a.rs"].mixed.is_empty());
    }
}
