//! One execution per distinct linked test in a verification pass.
use crate::{
    analysis::{self, Hits},
    registry::{self, Link, Registry, Result},
    runner,
};
use forgecheck_core::Status;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

pub struct Observation {
    pub status: Status,
    pub reason: Option<&'static str>,
    pub functions: BTreeSet<String>,
    pub observed: Hits,
    pub production: Hits,
}

pub type Observations = BTreeMap<Link, Observation>;

pub fn execute<'a>(
    registry: &Registry,
    root: &Path,
    coverage: bool,
    links: impl Iterator<Item = &'a Link>,
) -> Result<Observations> {
    let unique: BTreeSet<_> = links.collect();
    let mut ambiguous = BTreeMap::new();
    for link in &unique {
        if link.file.extension().is_some_and(|s| s == "rs") && !ambiguous.contains_key(&link.file) {
            ambiguous.insert(link.file.clone(), registry::ambiguous_tests(&link.file)?);
        }
    }
    let binaries = if ambiguous.is_empty() {
        vec![]
    } else {
        runner::build(root, coverage, unique.iter().copied())?
    };
    let mut observations = Observations::new();
    for link in unique {
        let mut functions = BTreeSet::new();
        let mut observed = Hits::new();
        let mut production = Hits::new();
        let mut reason = None;
        let mut status = if link.file.extension().is_some_and(|e| e == "py") {
            runner::python_test(link)?
        } else if ambiguous
            .get(&link.file)
            .is_some_and(|names| names.contains(&link.name))
        {
            reason = Some("ambiguous Rust source test");
            Status::Incomplete
        } else if let Some((bin, name)) = runner::resolve(root, &binaries, link) {
            let raw = root
                .join("target/forgecheck")
                .join(format!("{}.profraw", std::process::id()));
            if raw.exists() {
                fs::remove_file(&raw).map_err(|e| e.to_string())?;
            }
            let result = runner::execute(bin, name, coverage.then_some(raw.as_path()), false)?;
            if coverage && result == Status::Verified {
                observed = analysis::coverage(root, bin, &raw)?;
                production = implementation_hits(&observed, registry, &mut functions)?;
                if production.is_empty() {
                    reason = Some("no implementation coverage");
                    Status::Incomplete
                } else {
                    result
                }
            } else {
                result
            }
        } else {
            reason = Some("missing or ambiguous compiled test");
            Status::Incomplete
        };
        if status == Status::Verified && link.placeholder {
            reason = Some("empty or constant-only test");
            status = Status::Incomplete;
        }
        observations.insert(
            link.clone(),
            Observation {
                status,
                reason,
                functions,
                observed,
                production,
            },
        );
    }
    Ok(observations)
}

fn implementation_hits(
    hits: &analysis::Hits,
    registry: &Registry,
    functions: &mut std::collections::BTreeSet<String>,
) -> Result<analysis::Hits> {
    // A hit in a test body alone cannot establish implementation reachability.
    let mut production = analysis::Hits::new();
    let paths: std::collections::BTreeSet<_> = hits.iter().map(|(path, _)| path).collect();
    for path in paths {
        if registry.files.binary_search(path).is_err()
            || path.components().any(|c| c.as_os_str() == "tests")
        {
            continue;
        }
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let items = testkit::rustlex::items(&text).map_err(|e| format!("{e:?}"))?;
        for func in items.functions {
            if func.test
                || func.cfg_test
                || func.attributes.iter().any(|a| {
                    a.text(&text)
                        .is_some_and(|s| s.contains("verifies") || s.contains("::test"))
                })
            {
                continue;
            }
            let Some(span) = func.body else { continue };
            let start = text.get(..span.start).ok_or("bad span")?.lines().count();
            let end = text.get(..span.end).ok_or("bad span")?.lines().count();
            let before = production.len();
            production.extend(
                hits.iter()
                    .filter(|(p, line)| p == path && (start..=end).contains(line))
                    .cloned(),
            );
            if production.len() != before {
                functions.insert(format!("{}::{}", path.display(), func.name));
            }
        }
    }
    Ok(production)
}
