//! Per-target evidence, published atomically after checking the source snapshot.
use crate::{
    analysis,
    impact::Index,
    registry::{Policy, Registry, Requirement, Result},
    runner::{self, Binary},
};
use forgecheck_core::Status;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};
use testkit::json::{Value, Writer};

struct Record {
    status: Status,
    details: Vec<String>,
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
        if !registry.files.contains(path) || path.components().any(|c| c.as_os_str() == "tests") {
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
                functions.insert(format!("function {}::{}", path.display(), func.name));
            }
        }
    }
    Ok(production)
}

fn measure(
    id: &str,
    row: &Requirement,
    registry: &Registry,
    policy: &Policy,
    binaries: &[Binary],
    root: &Path,
    index: Option<&Index>,
) -> Result<Record> {
    let mut status = Status::Verified;
    let mut details = vec![];
    let mut observed_lines = analysis::Hits::new();
    let mut production = analysis::Hits::new();
    let mut functions = std::collections::BTreeSet::new();
    if row.links.is_empty() {
        details.push("no linked tests".into());
        status = Status::Incomplete
    }
    for (index, link) in row.links.iter().enumerate() {
        let location = format!("{}:{} {}", link.file.display(), link.line, link.name);
        let outcome = if link.file.extension().is_some_and(|e| e == "py") {
            runner::python_test(link)?
        } else if let Some((bin, name)) = runner::resolve(root, binaries, link) {
            let raw = root
                .join("target/forgecheck")
                .join(format!("{}-{index}.profraw", std::process::id()));
            if raw.exists() {
                fs::remove_file(&raw).map_err(|e| e.to_string())?;
            }
            let result =
                runner::execute(bin, name, policy.coverage.then_some(raw.as_path()), false)?;
            if policy.coverage && result == Status::Verified {
                let observed = analysis::coverage(root, bin, &raw)?;
                let reached = implementation_hits(&observed, registry, &mut functions)?;
                observed_lines.extend(observed);
                if reached.is_empty() {
                    details.push(format!("{location}: no implementation coverage"));
                    Status::Incomplete
                } else {
                    production.extend(reached);
                    result
                }
            } else {
                result
            }
        } else {
            details.push(format!("{location}: missing or ambiguous compiled test"));
            status = status.max(Status::Incomplete);
            continue;
        };
        let outcome = if outcome == Status::Verified && link.placeholder {
            details.push(format!("{location}: empty or constant-only test"));
            Status::Incomplete
        } else {
            outcome
        };
        details.push(format!("{location}: {}", outcome.label()));
        status = status.max(outcome);
    }
    if policy.coverage {
        details.extend(functions);
        if production.is_empty() {
            status = status.max(Status::Incomplete)
        }
        details.push(format!(
            "{} implementation lines observed",
            production.len()
        ));
        if policy.mutation && status == Status::Verified {
            status = status.max(analysis::mutations(
                registry,
                &row.links,
                &production,
                &mut details,
            )?);
        }
        for (path, line) in production {
            details.push(format!("hit {}:{line}", path.display()));
        }
    }
    if let Some((program, args)) = policy.independent.split_first() {
        let result = Command::new(program)
            .args(args)
            .arg(id)
            .output()
            .map_err(|e| format!("{program}: {e}"))?;
        let outcome = match result.status.code() {
            Some(0) => Status::Verified,
            Some(77) => Status::Incomplete,
            _ => Status::Failed,
        };
        details.push(format!("verifier {program}: {}", outcome.label()));
        status = status.max(outcome);
    }
    if status == Status::Verified
        && let Some(index) = index
        && let Some(scope) = index.capture(id, row, &observed_lines)?
    {
        details.insert(0, scope);
    }
    Ok(Record { status, details })
}

fn record_path(dir: &Path, target: &str, id: &str) -> PathBuf {
    dir.join(target).join(format!(
        "{}.txt",
        testkit::sha256::hex(&testkit::sha256::digest(id.as_bytes()).unwrap_or_default())
    ))
}

fn save(path: &Path, hash: &str, record: &Record) -> Result<()> {
    runner::ensure_dir(path.parent().ok_or("bad record path")?)?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let data = format!(
        "{hash}\n{}\n{}\n",
        record.status.label(),
        record.details.join("\n")
    );
    fs::write(&temp, data)
        .and_then(|_| fs::rename(&temp, path))
        .map_err(|e| e.to_string())
}

fn read(path: &Path, hash: &str) -> Result<Record> {
    let incomplete = |why: &str| Record {
        status: Status::Incomplete,
        details: vec![why.into()],
    };
    let text = match fs::read_to_string(path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(incomplete("not run")),
        Err(e) => return Err(e.to_string()),
    };
    let mut lines = text.lines();
    if lines.next() != Some(hash) {
        return Ok(incomplete("stale evidence"));
    }
    let status = match lines.next() {
        Some("verified") => Status::Verified,
        Some("failed") => Status::Failed,
        Some("incomplete") => Status::Incomplete,
        _ => return Err(format!("invalid evidence {}", path.display())),
    };
    Ok(Record {
        status,
        details: lines
            .filter(|s| !s.starts_with("scope "))
            .map(String::from)
            .collect(),
    })
}

fn needs_run(
    path: &Path,
    hash: &str,
    index: Option<&Index>,
    id: &str,
    row: &Requirement,
    previous: &str,
    target: &str,
) -> Result<bool> {
    let text = match fs::read_to_string(path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e.to_string()),
    };
    let mut lines = text.lines();
    let exact = lines.next() == Some(hash);
    if lines.next() != Some("verified") {
        return Ok(true);
    }
    if !exact && !index.is_some_and(|i| lines.clone().next().is_some_and(|s| i.matches(id, row, s)))
    {
        return Ok(true);
    }
    Ok(lost_overlap(previous, target, lines))
}

fn lost_overlap<'a>(previous: &str, target: &str, details: impl Iterator<Item = &'a str>) -> bool {
    let prefix = format!("{target} function ");
    let prior: std::collections::BTreeSet<_> = previous
        .lines()
        .filter_map(|s| s.strip_prefix(&prefix))
        .collect();
    !prior.is_empty()
        && !details
            .filter_map(|s| s.strip_prefix("function "))
            .any(|name| prior.contains(name))
}

pub fn quote(s: &str) -> Result<String> {
    Writer::new()
        .write(&Value::String(s.into()))
        .map_err(|e| format!("{e:?}"))
}

pub fn run(action: &str, selected: Option<&str>, json: bool) -> Result<ExitCode> {
    let selective = action == "selective";
    let action = if selective { "verify" } else { action };
    if action == "verify" && Path::new("Cargo.toml").is_file() && !Path::new("Cargo.lock").exists()
    {
        runner::output(Command::new("cargo").arg("generate-lockfile"))?;
    }
    let registry = Registry::load()?;
    let policy = Policy::load()?;
    if let Some(id) = selected
        && !registry.requirements.contains_key(id)
    {
        return Err(format!("unknown requirement {id}"));
    }
    let root = env::current_dir().map_err(|e| e.to_string())?;
    let dir = root.join("target/forgecheck");
    // A once-verified obligation cannot silently disappear from the registry.
    let baseline_dir = dir.join("previously-verified");
    if policy.ratchet && baseline_dir.is_dir() {
        for file in fs::read_dir(&baseline_dir).map_err(|e| e.to_string())? {
            let path = file.map_err(|e| e.to_string())?.path();
            if path.extension().is_none_or(|s| s != "txt") {
                continue;
            }
            let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
            if let Some(id) = text.lines().nth(2)
                && !registry.requirements.contains_key(id)
            {
                return Err(format!("previously verified requirement {id} was removed"));
            }
        }
    }
    let host = runner::host()?;
    if action == "verify" && !policy.targets.is_empty() && !policy.targets.contains(&host) {
        return Err(format!("host {host} is outside the configured matrix"));
    }
    let targets = if policy.targets.is_empty() {
        vec![host.clone()]
    } else {
        policy.targets.clone()
    };
    let index =
        (policy.coverage && policy.independent.is_empty() && matches!(action, "verify" | "impact"))
            .then(|| Index::build(&registry.files))
            .transpose()?;
    let mut selected_rows = Vec::new();
    for (id, row) in &registry.requirements {
        if selected.is_some_and(|s| s != id) {
            continue;
        }
        if selective || action == "impact" {
            let hash = registry.row_hash(id, row)?;
            let baseline = record_path(&dir, "previously-verified", id);
            let previous = if policy.ratchet && baseline.exists() {
                fs::read_to_string(baseline).map_err(|e| e.to_string())?
            } else {
                String::new()
            };
            let mut needed = false;
            for target in &targets {
                if selective && target != &host {
                    continue;
                }
                if needs_run(
                    &record_path(&dir, target, id),
                    &hash,
                    index.as_ref(),
                    id,
                    row,
                    &previous,
                    target,
                )? {
                    needed = true;
                    break;
                }
            }
            if !needed {
                continue;
            }
        }
        selected_rows.push((id, row));
    }
    if action == "verify" {
        runner::ensure_dir(&dir)?;
        for (id, row) in &selected_rows {
            save(
                &record_path(&dir, &host, id),
                &registry.row_hash(id, row)?,
                &Record {
                    status: Status::Incomplete,
                    details: vec!["verification unfinished".into()],
                },
            )?;
        }
        let rust = selected_rows.iter().any(|(_, row)| {
            row.links
                .iter()
                .any(|l| l.file.extension().is_some_and(|s| s == "rs"))
        });
        let binaries = if rust {
            runner::build(
                &root,
                policy.coverage,
                selected_rows.iter().flat_map(|(_, row)| row.links.iter()),
            )?
        } else {
            vec![]
        };
        let mut pending = Vec::new();
        for (id, row) in &selected_rows {
            let record = measure(
                id,
                row,
                &registry,
                &policy,
                &binaries,
                &root,
                index.as_ref(),
            )?;
            pending.push((
                record_path(&dir, &host, id),
                registry.row_hash(id, row)?,
                record,
            ));
        }
        let after = Registry::load()?;
        if after.fingerprint != registry.fingerprint
            || selected_rows.iter().any(|(id, row)| {
                after
                    .requirements
                    .get(*id)
                    .is_none_or(|r| r.description != row.description)
            })
        {
            return Err("workspace changed during verification, rerun".into());
        }
        for (path, hash, record) in pending {
            save(&path, &hash, &record)?;
        }
    }
    let mut reports = vec![];
    let mut overall = Status::Verified;
    let mut reports_regressed = false;
    for (id, row) in selected_rows {
        let mut details = vec![];
        let mut status = Status::Verified;
        let hash = registry.row_hash(id, row)?;
        let baseline = record_path(&dir, "previously-verified", id);
        let mut baseline_lines = vec![id.to_string()];
        let previous = if policy.ratchet && baseline.exists() {
            fs::read_to_string(&baseline).map_err(|e| e.to_string())?
        } else {
            String::new()
        };
        for target in &targets {
            let mut record = read(&record_path(&dir, target, id), &hash)?;
            if policy.ratchet && record.status == Status::Verified {
                if lost_overlap(&previous, target, record.details.iter().map(String::as_str)) {
                    record.status = Status::Incomplete;
                    details.push(format!(
                        "{target}: no overlap with previously verified functions"
                    ));
                }
                baseline_lines.extend(
                    record
                        .details
                        .iter()
                        .filter(|s| s.starts_with("function "))
                        .map(|s| format!("{target} {s}")),
                );
            }
            status = status.max(record.status);
            details.push(format!("{target}: {}", record.status.label()));
            details.extend(record.details);
        }
        if policy.ratchet {
            if status == Status::Verified && action == "verify" {
                save(
                    &baseline,
                    &registry.fingerprint,
                    &Record {
                        status,
                        details: baseline_lines,
                    },
                )?
            } else if status != Status::Verified && baseline.exists() {
                reports_regressed = true;
                details.push("regression from verified".into());
            }
        }
        overall = overall.max(status);
        if action == "next" && status == Status::Verified {
            continue;
        }
        if json {
            let lines = details
                .iter()
                .map(|s| quote(s))
                .collect::<Result<Vec<_>>>()?;
            reports.push(format!(
                r#"{{"id":{},"description":{},"source":{},"status":{},"details":[{}]}}"#,
                quote(id)?,
                quote(&row.description)?,
                row.source
                    .as_deref()
                    .map(quote)
                    .transpose()?
                    .unwrap_or_else(|| "null".into()),
                quote(status.label())?,
                lines.join(",")
            ));
        } else {
            println!("{id}  {}  {}", status.label(), row.description);
            if let Some(source) = &row.source {
                println!("  {source}");
            }
            for line in details {
                if action == "explain" || !line.starts_with("hit ") {
                    println!("  {line}");
                }
            }
        }
        if action == "next" {
            break;
        }
    }
    if json {
        println!("[{}]", reports.join(","));
    }
    Ok(
        if (action == "verify" || (policy.ratchet && action == "report" && reports_regressed))
            && overall != Status::Verified
        {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        },
    )
}
