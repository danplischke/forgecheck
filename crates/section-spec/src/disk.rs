//! `spec-coverage`: the specification-coverage gate (CLAUDE.md,
//! "Specification coverage"). Run from the repository root:
//! `cargo run -q -p spec-coverage` (or with the root as the one argument).

use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

use crate::{Input, check, finding, render};

/// Directories searched for `spec:` tags.
const SOURCE_DIRS: [&str; 4] = ["crates", "python", "tests", "tools"];

/// Check a section-based registry in a workspace.
pub fn run(root: &Path, require_text: bool) -> ExitCode {
    let input = match load(root) {
        Ok(input) => input,
        Err(error) => {
            eprintln!("spec-coverage: {error}");
            return ExitCode::from(2);
        }
    };
    let mut report = check(&input);
    if require_text {
        for (doc, coverage) in &report.coverage {
            if coverage.unchecked > 0 {
                report.findings.push(finding(
                    "SC005",
                    doc,
                    format!(
                        "{} unchecked quotes require source text",
                        coverage.unchecked
                    ),
                ));
            }
        }
    }
    print!("{}", render(&report));
    if report.findings.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn load(root: &Path) -> Result<Input, String> {
    let dir = root.join("spec-coverage");
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    let documents = read(&dir.join("documents.tsv"))?;
    let mut rows = BTreeMap::new();
    let entries = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(doc) = name.strip_suffix(".tsv")
            && doc != "documents"
        {
            rows.insert(doc.to_owned(), read(&path)?);
        }
    }
    let mut texts = BTreeMap::new();
    for doc in crate::documents(&documents).0 {
        // A text that is not there is a finding of the check, not a crash:
        // most specification texts are fetched, not committed.
        if let Ok(text) = std::fs::read_to_string(root.join(&doc.text)) {
            texts.insert(doc.name, text);
        }
    }
    let mut sources = BTreeMap::new();
    for dir in SOURCE_DIRS {
        walk(root, &root.join(dir), &mut sources);
    }
    Ok(Input {
        documents,
        rows,
        texts,
        sources,
    })
}

fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            // Build output, virtualenvs, and this tool (its tests hold tags
            // as fixtures).
            if !matches!(
                name.as_str(),
                "target" | ".venv" | "spec-coverage" | "__pycache__"
            ) {
                walk(root, &path, out);
            }
        } else if (name.ends_with(".rs") || name.ends_with(".py"))
            && let Ok(text) = std::fs::read_to_string(&path)
        {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            out.insert(rel.to_string_lossy().into_owned(), text);
        }
    }
}
