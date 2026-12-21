//! Per-target evidence, published atomically after checking the source snapshot.
use crate::{
    analysis,
    context::Context,
    execution,
    impact::Index,
    registry::{Policy, Registry, Requirement, Result},
    runner,
};
use forgecheck_core::Status;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};
use testkit::json::{Value, Writer};

use crate::store::{Record, Saved, publish};

fn measure(
    id: &str,
    row: &Requirement,
    policy: &Policy,
    observations: &execution::Observations,
    index: Option<&Index>,
) -> Result<(Record, analysis::Hits)> {
    let mut status = Status::Verified;
    let mut details = vec![];
    let mut observed_lines = analysis::Hits::new();
    let mut production = analysis::Hits::new();
    let mut functions = std::collections::BTreeSet::new();
    if row.links.is_empty() {
        details.push("no linked tests".into());
        status = Status::Incomplete
    }
    for link in &row.links {
        let location = format!("{}:{} {}", link.file.display(), link.line, link.name);
        let observation = observations
            .get(link)
            .ok_or("missing execution observation")?;
        if let Some(reason) = observation.reason {
            details.push(format!("{location}: {reason}"));
        }
        details.push(format!("{location}: {}", observation.status.label()));
        status = status.max(observation.status);
        functions.extend(observation.functions.iter().cloned());
        observed_lines.extend(observation.observed.iter().cloned());
        production.extend(observation.production.iter().cloned());
    }
    if policy.coverage {
        if production.is_empty() {
            status = status.max(Status::Incomplete)
        }
        details.push(format!(
            "{} implementation lines observed",
            production.len()
        ));
        for (path, line) in &production {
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
    let scope = if policy.independent.is_empty()
        && status == Status::Verified
        && let Some(index) = index
    {
        index.capture(id, row, &observed_lines)?
    } else {
        None
    };
    Ok((
        Record {
            status,
            details,
            functions: functions.into_iter().collect(),
            scope,
        },
        production,
    ))
}

fn record_path(dir: &Path, target: &str, id: &str) -> PathBuf {
    dir.join(target).join(format!(
        "{}.txt",
        testkit::sha256::hex(&testkit::sha256::digest(id.as_bytes()).unwrap_or_default())
    ))
}

fn lost_overlap<'a>(
    previous: &str,
    target: &str,
    mut details: impl Iterator<Item = &'a str>,
) -> bool {
    let prefix = format!("{target} function ");
    let prior: std::collections::BTreeSet<_> = previous
        .lines()
        .filter_map(|s| s.strip_prefix(&prefix))
        .collect();
    !prior.is_empty() && !details.any(|name| prior.contains(name))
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
            let id = text.lines().nth(2).ok_or("damaged verification baseline")?;
            if !registry.requirements.contains_key(id) {
                return Err(format!("previously verified requirement {id} was removed"));
            }
        }
    }
    let context = Context::capture(&registry, &policy)?;
    let host = context.host.clone();
    if action == "verify" && !policy.targets.is_empty() && !policy.targets.contains(&host) {
        return Err(format!("host {host} is outside the configured matrix"));
    }
    let targets = if policy.targets.is_empty() {
        vec![host.clone()]
    } else {
        policy.targets.clone()
    };
    let index = (policy.coverage
        && (action == "verify" || (action == "impact" && policy.independent.is_empty())))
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
                let saved = Saved::load(&record_path(&dir, target, id), &context, target)?;
                let record = saved.record;
                if record.status != Status::Verified
                    || (saved.hash != hash
                        && !index.as_ref().is_some_and(|i| {
                            record.scope.as_ref().is_some_and(|s| i.matches(id, row, s))
                        }))
                    || lost_overlap(
                        &previous,
                        target,
                        record.functions.iter().map(String::as_str),
                    )
                {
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
        if Path::new("requirements.toml").is_file() {
            publish(&dir.join("native-registry"), "requirements.toml")?;
        }
        for (id, row) in &selected_rows {
            Record::incomplete("verification unfinished").save(
                &record_path(&dir, &host, id),
                &registry.row_hash(id, row)?,
                &context,
            )?;
        }
        let observations = execution::execute(
            &root,
            index.as_ref(),
            selected_rows.iter().flat_map(|(_, row)| row.links.iter()),
        )?;
        let mut pending = Vec::new();
        for (id, row) in &selected_rows {
            let (record, hits) = measure(id, row, &policy, &observations, index.as_ref())?;
            pending.push((
                record_path(&dir, &host, id),
                registry.row_hash(id, row)?,
                record,
                hits,
            ));
        }
        if policy.mutation {
            let jobs = selected_rows.iter().zip(pending.iter_mut()).filter_map(
                |((_, row), (_, _, record, hits))| {
                    (record.status == Status::Verified).then_some(analysis::Job {
                        links: &row.links,
                        hits,
                        record,
                    })
                },
            );
            analysis::mutations(&registry, jobs)?;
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
        for (path, hash, record, _) in pending {
            record.save(&path, &hash, &context)?;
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
            let saved = Saved::load(&record_path(&dir, target, id), &context, target)?;
            let mut record = if !saved.hash.is_empty() && saved.hash != hash {
                Record::incomplete("stale evidence")
            } else {
                saved.record
            };
            if policy.ratchet && record.status == Status::Verified {
                if lost_overlap(
                    &previous,
                    target,
                    record.functions.iter().map(String::as_str),
                ) {
                    record.status = Status::Incomplete;
                    details.push(format!(
                        "{target}: no overlap with previously verified functions"
                    ));
                }
                baseline_lines.extend(
                    record
                        .functions
                        .iter()
                        .map(|s| format!("{target} function {s}")),
                );
            }
            record
                .details
                .extend(record.functions.iter().map(|s| format!("function {s}")));
            status = status.max(record.status);
            details.push(format!("{target}: {}", record.status.label()));
            details.extend(record.details);
        }
        if policy.ratchet {
            if status == Status::Verified && action == "verify" {
                publish(
                    &baseline,
                    &format!(
                        "{}\nverified\n{}\n",
                        registry.fingerprint,
                        baseline_lines.join("\n")
                    ),
                )?;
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
