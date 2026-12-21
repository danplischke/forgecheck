//! Project-owned Rust source policies.
use forgecheck_lints::{lint_os, lint_unsafe};
use forgecheck_syntax::toml::{Table, Value};
use std::{path::Path, process::ExitCode};

fn list<'a>(table: &'a Table, key: &str) -> Result<Vec<&'a str>, String> {
    let Some(value) = table.get(key) else {
        return Ok(Vec::new());
    };
    value
        .as_array()
        .ok_or_else(|| format!("{key} must be an array"))?
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| format!("invalid {key} entry"))
        })
        .collect()
}

fn validate(table: &Table, keys: &[&str]) -> Result<(), String> {
    for entry in &table.entries {
        if !keys.contains(&entry.key.as_str()) {
            return Err(format!(
                "unknown lint setting {} at line {}",
                entry.key, entry.line
            ));
        }
    }
    Ok(())
}

pub fn run(which: Option<&str>) -> Result<ExitCode, String> {
    let root = Path::new(".");
    if !root.join("Cargo.toml").is_file() {
        return Err("missing Cargo.toml".into());
    }
    let config = super::config()?;
    let lint = config.table("lint").ok_or("missing [lint] policy")?;
    validate(lint, &["unsafe", "os"])?;
    if lint.entries.is_empty() || which.is_some_and(|s| lint.table(s).is_none()) {
        return Err("missing requested lint policy".into());
    }
    let mut findings = Vec::new();
    for entry in &lint.entries {
        let name = entry.key.as_str();
        let table = entry
            .value
            .as_table()
            .ok_or_else(|| format!("expected [lint.{name}]"))?;
        if which.is_some_and(|w| w != name) {
            continue;
        }
        let mode = table
            .get("mode")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("missing lint.{name}.mode"))?;
        match (name, mode) {
            ("unsafe", "strict" | "source" | "operations") => {
                let key = if mode == "operations" {
                    "exempt"
                } else {
                    "allow"
                };
                validate(table, &["mode", key, "cite_tests"])?;
                let dirs = list(table, key)?;
                let policy = match mode {
                    "strict" => lint_unsafe::Policy::Strict(&dirs),
                    "operations" => lint_unsafe::Policy::Operations(&dirs),
                    _ => lint_unsafe::Policy::Source(&dirs),
                };
                let cite = table
                    .get("cite_tests")
                    .map(|v| v.as_bool().ok_or("cite_tests must be boolean"))
                    .transpose()?
                    .unwrap_or(mode == "strict");
                findings.extend(lint_unsafe::audit(root, policy, cite).map_err(|e| e.to_string())?);
            }
            ("os", "strict" | "modules") => {
                validate(
                    table,
                    if mode == "strict" {
                        &["mode", "exempt"]
                    } else {
                        &["mode", "exempt", "deny", "only"]
                    },
                )?;
                let deny = list(table, "deny")?;
                if mode == "modules"
                    && (deny.is_empty()
                        || deny
                            .iter()
                            .any(|m| !m.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')))
                {
                    return Err("deny requires std module names such as fs or net".into());
                }
                let exempt = list(table, "exempt")?;
                if mode == "strict" {
                    let report = lint_os::audit(root, &exempt).map_err(|e| e.to_string())?;
                    println!("{} watchdog", report.watchdogs);
                    findings.extend(report.findings);
                } else {
                    let only = list(table, "only")?;
                    if table.get("only").is_some() && only.is_empty()
                        || only.iter().any(|d| exempt.contains(d))
                    {
                        return Err(
                            "only must select at least one crate and cannot overlap exempt".into(),
                        );
                    }
                    findings.extend(
                        lint_os::audit_modules(root, &deny, &only, &exempt)
                            .map_err(|e| e.to_string())?,
                    );
                }
            }
            _ => return Err(format!("unknown lint.{name}.mode {mode}")),
        }
    }
    for finding in &findings {
        eprintln!("{finding}");
    }
    Ok(if findings.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
