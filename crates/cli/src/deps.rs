//! Record resolved external packages and the local crates that use them.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    process::{Command, ExitCode},
};
use testkit::json::{self, Document, Node, Value};

fn field(node: Node<'_, '_>, key: &str) -> Result<String, String> {
    match node.get(key).map(|v| v.value()) {
        Some(Value::String(s)) => Ok(s.to_string()),
        _ => Err(format!("expected Cargo metadata string {key}")),
    }
}

fn inventory(data: &[u8]) -> Result<BTreeSet<String>, String> {
    let doc = Document::strict(json::parse(data).map_err(|e| format!("{e:?}"))?)
        .map_err(|e| format!("{e:?}"))?;
    let mut packages = BTreeMap::new();
    let mut entries = BTreeSet::new();
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    for pkg in doc
        .get("packages")
        .and_then(|v| v.elements())
        .ok_or("missing packages")?
    {
        let name = field(pkg, "name")?;
        let source = match pkg.get("source").map(|v| v.value()) {
            Some(Value::Null) => {
                let manifest = std::path::PathBuf::from(field(pkg, "manifest_path")?);
                if !manifest.starts_with(&root) {
                    return Err(format!("external path dependency {name}"));
                }
                None
            }
            Some(Value::String(s)) => Some(format!("{name}@{} {s}", field(pkg, "version")?)),
            _ => return Err("invalid package source".into()),
        };
        if let Some(id) = &source {
            entries.insert(format!("package {id}"));
        }
        packages.insert(field(pkg, "id")?, (name, source));
    }
    for node in doc
        .get("resolve")
        .and_then(|v| v.get("nodes"))
        .and_then(|v| v.elements())
        .ok_or("missing dependency graph")?
    {
        let (owner, source) = packages.get(&field(node, "id")?).ok_or("unknown package")?;
        if source.is_some() {
            continue;
        }
        for dep in node
            .get("deps")
            .and_then(|v| v.elements())
            .ok_or("missing deps")?
        {
            let (_, Some(id)) = packages
                .get(&field(dep, "pkg")?)
                .ok_or("unknown dependency")?
            else {
                continue;
            };
            for kind in dep
                .get("dep_kinds")
                .and_then(|v| v.elements())
                .ok_or("missing dependency kinds")?
            {
                let kind = match kind.get("kind").map(|v| v.value()) {
                    Some(Value::Null) => "normal".to_owned(),
                    _ => field(kind, "kind")?,
                };
                entries.insert(format!("direct {owner} {kind} {id}"));
            }
        }
    }
    Ok(entries)
}

pub fn run(check: bool) -> Result<ExitCode, String> {
    let output = Command::new("cargo")
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--all-features",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let entries = inventory(&output.stdout)?;
    if !check {
        for entry in entries {
            println!("{entry}");
        }
        return Ok(ExitCode::SUCCESS);
    }
    let baseline =
        fs::read_to_string("forgecheck.deps").map_err(|e| format!("forgecheck.deps: {e}"))?;
    let allowed: BTreeSet<_> = baseline.lines().collect();
    let mut status = ExitCode::SUCCESS;
    for entry in entries {
        if !allowed.contains(entry.as_str()) {
            eprintln!("unapproved: {entry}");
            status = ExitCode::FAILURE;
        }
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_use_requires_its_own_permission() {
        let manifest = std::env::current_dir().unwrap().join("Cargo.toml");
        let data=r#"{"packages":[
        {"id":"local","name":"app","source":null,"manifest_path":"MANIFEST"},
        {"id":"remote","name":"helper","version":"1","source":"registry+example"}],
        "resolve":{"nodes":[{"id":"local","deps":[{"pkg":"remote","dep_kinds":[{"kind":"build"},{"kind":null}]}]}]}}"#
          .replace("MANIFEST",&manifest.to_string_lossy().replace('\\',"\\\\"));
        let entries = inventory(data.as_bytes()).unwrap();
        assert!(entries.contains("package helper@1 registry+example"));
        assert!(entries.contains("direct app build helper@1 registry+example"));
        assert!(entries.contains("direct app normal helper@1 registry+example"));
    }
}
