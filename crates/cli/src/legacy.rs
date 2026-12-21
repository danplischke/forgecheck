//! Reuse existing specification registries without generating duplicate requirement files.
use crate::registry::{Link, Requirement, Result};
use spec_coverage::{DiskTree, registry, rows, tags};
use std::{collections::BTreeMap, fs, path::Path};

type Rows = BTreeMap<String, Requirement>;

pub fn load(files: &[std::path::PathBuf]) -> Result<Rows> {
    let docs = fs::read_to_string("spec-coverage/documents.tsv")
        .map_err(|e| format!("no requirements.toml or readable specification registry: {e}"))?;
    if docs.starts_with("name\tkind\t") {
        return numbered(&docs);
    }
    let (documents, errors) = section_spec::documents(&docs);
    if !errors.is_empty() {
        return Err(format!("invalid registry: {errors:?}"));
    }
    let mut result = Rows::new();
    for doc in documents {
        let path = format!("spec-coverage/{}.tsv", doc.name);
        let text = fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<_> = line.split('\t').collect();
            let [id, _quote, status, ..] = parts.as_slice() else {
                return Err(format!("{path}:{} invalid row", i + 1));
            };
            if *status == "tested" {
                add(&mut result, id, &path, i + 1)?;
            }
        }
    }
    for file in files.iter().filter(|p| {
        p.extension().is_some_and(|s| s == "rs") && !p.starts_with("tools/spec-coverage")
    }) {
        let text = fs::read_to_string(file).map_err(|e| e.to_string())?;
        for (id, link) in crate::registry::rust_links(file, &text)? {
            if let Some(row) = result.get_mut(&id) {
                row.links.push(link)
            }
        }
    }
    Ok(result)
}

fn add(rows: &mut Rows, id: &str, path: &str, line: usize) -> Result<()> {
    // Do not copy quotations from restricted documents into execution reports.
    let row = Requirement {
        description: "registered specification requirement".into(),
        source: Some(format!("{path}:{line}")),
        links: vec![],
    };
    if rows.insert(id.to_string(), row).is_some() {
        return Err(format!("duplicate ID {id}"));
    }
    Ok(())
}

fn numbered(text: &str) -> Result<Rows> {
    let mut errors = vec![];
    let mut result = Rows::new();
    for doc in registry::parse(text, &mut errors) {
        let path = doc.rows_path();
        if !Path::new(&path).exists() {
            continue;
        }
        let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        for row in rows::parse(
            &doc.name,
            &path,
            &text,
            !matches!(doc.kind, registry::Kind::Model),
            &mut errors,
        ) {
            if row.status == rows::Status::Tested {
                add(&mut result, row.id, &path, row.line)?
            }
        }
    }
    if let Some(error) = errors.first() {
        return Err(format!("invalid registry: {error:?}"));
    }
    let scan = tags::scan_qualified(&DiskTree::new(".")).map_err(|e| e.to_string())?;
    for test in scan.tests {
        let link = Link {
            file: test.file.into(),
            placeholder: test.placeholder,
            line: test.line,
            name: test.name,
        };
        for tag in test.tags.iter().filter_map(|i| scan.tags.get(*i)) {
            for word in &tag.words {
                match word {
                    tags::Word::Id(id) => {
                        if let Some(row) = result.get_mut(id) {
                            row.links.push(link.clone())
                        }
                    }
                    tags::Word::Range {
                        prefix,
                        first,
                        last,
                    } => {
                        for (id, row) in result.range_mut(format!("{prefix}:")..) {
                            let Some((part, n)) = id.rsplit_once(':') else {
                                continue;
                            };
                            if !id.starts_with(&format!("{prefix}:")) {
                                break;
                            }
                            if part == prefix
                                && n.parse::<usize>().is_ok_and(|v| *first <= v && v <= *last)
                            {
                                row.links.push(link.clone());
                            }
                        }
                    }
                    tags::Word::Bad(_) => {
                        return Err(format!("invalid tag {}:{}", tag.file, tag.line));
                    }
                }
            }
        }
    }
    Ok(result)
}
