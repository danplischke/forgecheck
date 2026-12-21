//! One execution per distinct linked test in a verification pass.
use crate::{
    analysis::{self, Hits},
    impact::Index,
    registry::{self, Link, Result},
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
    root: &Path,
    diagnostics: &mut Vec<String>,
    index: Option<&Index>,
    links: impl Iterator<Item = &'a Link>,
) -> Result<Observations> {
    let coverage = index.is_some();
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
        runner::Harness::new(root, coverage)?.build(unique.iter().copied())?
    };
    let mut observations = Observations::new();
    for link in unique {
        let mut functions = BTreeSet::new();
        let mut observed = Hits::new();
        let mut production = Hits::new();
        let mut reason = None;
        let mut status = if link.file.extension().is_some_and(|e| e == "py") {
            runner::python_test(link, diagnostics)?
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
            let result = runner::execute(
                bin,
                name,
                coverage.then_some(raw.as_path()),
                runner::Mode::Test(diagnostics),
            )?;
            if let Some(index) = index
                && result == Status::Verified
            {
                observed = analysis::coverage(root, bin, &raw)?;
                production = index.implementation_hits(&observed, &mut functions);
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
