//! Versioned per-target observations. Human-readable messages are never parsed.
use crate::{context::Context, registry::Result, runner};
use forgecheck_core::Status;
use std::{fs, path::Path};
use testkit::json::{self, Value, Writer};

pub struct Record {
    pub status: Status,
    pub functions: Vec<String>,
    pub scope: Option<String>,
    pub details: Vec<String>,
}
pub struct Saved {
    pub hash: String,
    pub record: Record,
}
/// Keep the handle alive until the operation finishes. Leave the file in
/// place so another process cannot lock a replacement inode.
pub fn lock(dir: &Path, write: bool) -> Result<Option<fs::File>> {
    let path = dir.join("workspace.lock");
    let file = if write {
        runner::ensure_dir(dir)?;
        fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
    } else {
        fs::File::open(&path)
    };
    let file = match file {
        Ok(file) => file,
        Err(e) if !write && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let result = if write {
        file.try_lock()
    } else {
        file.try_lock_shared()
    };
    result.map_err(|e| match e {
        fs::TryLockError::WouldBlock => {
            "workspace is busy with another Forgecheck operation".to_owned()
        }
        fs::TryLockError::Error(e) => format!("{}: {e}", path.display()),
    })?;
    Ok(Some(file))
}

pub fn publish(path: &Path, data: &str) -> Result<()> {
    runner::ensure_dir(path.parent().ok_or("bad record path")?)?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temp, data)
        .and_then(|_| fs::rename(&temp, path))
        .map_err(|e| e.to_string())
}
impl Record {
    pub fn incomplete(why: &str) -> Self {
        Self {
            status: Status::Incomplete,
            functions: vec![],
            scope: None,
            details: vec![why.into()],
        }
    }
    pub fn save(&self, path: &Path, hash: &str, context: &Context) -> Result<()> {
        let strings = |values: &[String]| {
            Value::Array(
                values
                    .iter()
                    .map(|s| Value::String(s.clone().into()))
                    .collect(),
            )
        };
        let data = Value::Object(
            [
                ("hash".into(), Value::String(hash.into())),
                ("target".into(), Value::String(context.host.as_str().into())),
                ("context".into(), Value::String(context.stamp().into())),
                ("status".into(), Value::String(self.status.label().into())),
                (
                    "scope".into(),
                    Value::String(self.scope.as_deref().unwrap_or("").into()),
                ),
                ("functions".into(), strings(&self.functions)),
                ("details".into(), strings(&self.details)),
            ]
            .into_iter()
            .map(|(name, value)| json::Member {
                name,
                value,
                offset: 0,
            })
            .collect(),
        );
        publish(
            path,
            &Writer::new().write(&data).map_err(|e| format!("{e:?}"))?,
        )
    }
}
impl Saved {
    pub fn load(path: &Path, context: &Context, target: &str) -> Result<Self> {
        let missing = |why: &str| Self {
            hash: String::new(),
            record: Record::incomplete(why),
        };
        let text = match fs::read_to_string(path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(missing("not run")),
            Err(e) => return Err(e.to_string()),
        };
        if !text.starts_with('{') {
            return Ok(missing("stale evidence"));
        }
        let doc =
            json::Document::strict(json::parse(text.as_bytes()).map_err(|e| format!("{e:?}"))?)
                .map_err(|e| format!("{e:?}"))?;
        let field = |key: &str| match doc.get(key).map(|v| v.value()) {
            Some(Value::String(s)) => Ok(s.to_string()),
            _ => Err(format!("invalid evidence field {key}")),
        };
        let list = |key: &str| {
            doc.get(key)
                .and_then(|v| v.elements())
                .ok_or("missing evidence list")?
                .map(|n| match n.value() {
                    Value::String(s) => Ok(s.to_string()),
                    _ => Err(format!("invalid evidence list {key}")),
                })
                .collect::<Result<Vec<_>>>()
        };
        let hash = field("hash")?;
        if hash.len() != 64
            || !hash.bytes().all(|c| c.is_ascii_hexdigit())
            || field("target")? != target
        {
            return Ok(missing("stale evidence (invalid hash or target)"));
        }
        if !context.accepts(target, &field("context")?) {
            return Ok(missing("stale evidence (build context changed)"));
        }
        let status = match field("status")?.as_str() {
            "verified" => Status::Verified,
            "failed" => Status::Failed,
            "incomplete" => Status::Incomplete,
            _ => return Err("invalid evidence status".into()),
        };
        let scope = field("scope")?;
        Ok(Self {
            hash,
            record: Record {
                status,
                scope: (!scope.is_empty()).then_some(scope),
                functions: list("functions")?,
                details: list("details")?,
            },
        })
    }
}
