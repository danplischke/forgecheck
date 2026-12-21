//! CLI presentation of engine results.
use forgecheck_engine::Request;
use std::process::ExitCode;
use testkit::json::{Value, Writer};

pub fn quote(s: &str) -> Result<String, String> {
    Writer::new()
        .write(&Value::String(s.into()))
        .map_err(|e| format!("{e:?}"))
}

pub fn run(action: Request<'_>, json: bool) -> Result<ExitCode, String> {
    let report = forgecheck_engine::run(action)?;
    for diagnostic in report.diagnostics {
        eprintln!("{diagnostic}");
    }
    let mut reports = vec![];
    for row in report.rows {
        let id = &row.id;
        let status = row.status;
        let details = row.details;
        if json {
            let lines = details
                .iter()
                .map(|s| quote(s))
                .collect::<Result<Vec<_>, String>>()?;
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
                if matches!(action, Request::Explain(_)) || !line.starts_with("hit ") {
                    println!("  {line}");
                }
            }
        }
    }
    if json {
        println!("[{}]", reports.join(","));
    }
    Ok(if report.failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
