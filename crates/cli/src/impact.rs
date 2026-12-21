//! Shared function ranges for coverage and advisory change selection.
use crate::{
    analysis::Hits,
    registry::{self, Requirement, Result},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};
use testkit::{rustlex, sha256};

struct FunctionRange {
    start: usize,
    end: usize,
    name: String,
}

struct Body {
    start: usize,
    end: usize,
    index: usize,
}

/// Ordinals are stable only while the surrounding source matches.
#[derive(Default)]
pub struct Index {
    surrounding: String,
    production: BTreeMap<PathBuf, Vec<FunctionRange>>,
    bodies: BTreeMap<PathBuf, Vec<Body>>,
    digests: Vec<String>,
}

fn digest(bytes: &[u8]) -> Result<String> {
    Ok(sha256::hex(
        &sha256::digest(bytes).map_err(|_| "impact input too large")?,
    ))
}

impl Index {
    pub fn build(files: &[PathBuf]) -> Result<Self> {
        let mut index = Self::default();
        index.surrounding = registry::fingerprint_with(files, |path, data| {
            if path.extension().is_none_or(|e| e != "rs") || path.ends_with("build.rs") {
                return Ok(data);
            }
            let Ok(text) = std::str::from_utf8(&data) else {
                return Ok(data);
            };
            let Ok(items) = rustlex::items(text) else {
                return Ok(data);
            };
            let mut functions = items.functions;
            functions.sort_by_key(|f| f.span.start);
            if !path.components().any(|c| c.as_os_str() == "tests") {
                let starts: Vec<_> = std::iter::once(0)
                    .chain(text.match_indices('\n').map(|(i, _)| i + 1))
                    .collect();
                let line = |offset| starts.partition_point(|start| *start <= offset);
                let mut ranges = vec![];
                let mut end = 0;
                for f in &functions {
                    let Some(body) = f.body else { continue };
                    if f.span.start < end {
                        continue;
                    }
                    end = body.end;
                    if f.test
                        || f.cfg_test
                        || f.attributes.iter().any(|a| {
                            a.text(text)
                                .is_some_and(|s| s.contains("verifies") || s.contains("::test"))
                        })
                    {
                        continue;
                    }
                    ranges.push(FunctionRange {
                        start: line(body.start),
                        end: line(body.end),
                        name: f.name.to_string(),
                    });
                }
                index.production.insert(path.to_owned(), ranges);
            }
            // Moving an earlier body can change later source coordinates.
            if (text.contains("line") || text.contains("column")) && text.contains('!') {
                let tokens = xtask::mutants::schema::code(text);
                if tokens.windows(2).any(|pair| {
                    matches!(pair, [name,bang]
                    if matches!(name.span.text(text), Some("line" | "column"))
                        && bang.span.text(text)==Some("!"))
                }) {
                    return Ok(data);
                }
            }
            let mut surrounding = Vec::new();
            let mut cursor = 0;
            let mut line = 1;
            for f in functions {
                let Some(body) = f.body else { continue };
                // Nested functions belong to their enclosing body. Keep const
                // functions global because compile-time calls leave no hits.
                if f.span.start < cursor {
                    continue;
                }
                let prefix = text.get(f.span.start..body.start).ok_or("bad signature")?;
                if prefix.contains("const")
                    && rustlex::tokens(prefix)
                        .iter()
                        .any(|t| t.span.text(prefix) == Some("const"))
                {
                    let before = text.get(cursor..body.end).ok_or("bad const function")?;
                    surrounding.extend_from_slice(before.as_bytes());
                    line += before.matches('\n').count();
                    cursor = body.end;
                    continue;
                }
                let before = text.get(cursor..body.start).ok_or("bad function offset")?;
                let source = body.text(text).ok_or("bad function body")?;
                surrounding.extend_from_slice(before.as_bytes());
                surrounding.push(0xff); // Impossible in UTF-8.
                line += before.matches('\n').count();
                let start = line - prefix.matches('\n').count();
                line += source.matches('\n').count();
                index.bodies.entry(path.to_owned()).or_default().push(Body {
                    start,
                    end: line,
                    index: index.digests.len(),
                });
                index.digests.push(digest(source.as_bytes())?);
                cursor = body.end;
            }
            surrounding.extend_from_slice(text.get(cursor..).ok_or("bad source end")?.as_bytes());
            Ok(surrounding)
        })?;
        Ok(index)
    }

    pub fn implementation_hits(&self, hits: &Hits, names: &mut BTreeSet<String>) -> Hits {
        let mut production = Hits::new();
        for (path, line) in hits {
            let Some(ranges) = self.production.get(path) else {
                continue;
            };
            let first = ranges.partition_point(|f| f.end < *line);
            for f in ranges.iter().skip(first).take_while(|f| f.start <= *line) {
                production.insert((path.clone(), *line));
                names.insert(format!("{}::{}", path.display(), f.name));
            }
        }
        production
    }

    pub fn capture(&self, id: &str, row: &Requirement, hits: &Hits) -> Result<Option<String>> {
        let mut selected = std::collections::BTreeSet::new();
        for link in &row.links {
            let Some(bodies) = self.bodies.get(&link.file) else {
                return Ok(None);
            };
            let Some(body) = bodies
                .iter()
                .find(|b| (b.start..=b.end).contains(&link.line))
            else {
                return Ok(None);
            };
            selected.insert(body.index);
        }
        for (path, line) in hits {
            if let Some(bodies) = self.bodies.get(path) {
                let first = bodies.partition_point(|b| b.end < *line);
                for body in bodies.iter().skip(first).take_while(|b| b.start <= *line) {
                    selected.insert(body.index);
                }
            }
        }
        let indices = selected
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let key = self.key(id, row, &indices)?;
        Ok(Some(format!("scope {key} {indices}")))
    }

    fn key(&self, id: &str, row: &Requirement, indices: &str) -> Result<String> {
        let mut input = format!(
            "{}\0{id}\0{}\0{indices}\0",
            self.surrounding, row.description
        );
        // A linked test may move as preceding bodies grow. Track its
        // identity without folding the absolute line number into the key.
        for link in &row.links {
            input.push_str(link.file.to_str().ok_or("non-UTF8 link")?);
            input.push('\0');
            input.push_str(&link.name);
            input.push('\0');
        }
        for i in indices.split(',') {
            let index = i.parse::<usize>().map_err(|_| "invalid coverage index")?;
            input.push_str(self.digests.get(index).ok_or("missing coverage index")?);
        }
        digest(input.as_bytes())
    }

    pub fn matches(&self, id: &str, row: &Requirement, scope: &str) -> bool {
        let Some((key, indices)) = scope.strip_prefix("scope ").and_then(|s| s.split_once(' '))
        else {
            return false;
        };
        self.key(id, row, indices).is_ok_and(|new| new == key)
    }
}
