//! Reconcile source links with the actual test harness inventory.
use crate::registry::{Link, Result};
use forgecheck_core::Status;
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
use testkit::json::{self, Value};

const PYTHON: &str = include_str!("../../../adapters/python/runner.py");
const DECORATOR: &str = include_str!("../../../adapters/python/forgecheck.py");

pub fn interpreter() -> std::ffi::OsString {
    env::var_os("PYTHON").unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into())
}

fn python(path: &Path) -> Command {
    let mut cmd = Command::new(interpreter());
    cmd.args(["-B","-c",&format!("import types,sys\nm=types.ModuleType('forgecheck')\nexec({DECORATOR:?},m.__dict__)\nsys.modules['forgecheck']=m\n{PYTHON}")]).arg(path);
    cmd
}

pub fn python_links(path: &Path) -> Result<Vec<(String, Link)>> {
    let text = output(&mut python(path))?;
    text.lines()
        .map(|line| {
            let mut parts = line.split('\t');
            let id = parts.next().ok_or("missing ID")?;
            let line = parts
                .next()
                .and_then(|v| v.parse().ok())
                .ok_or("invalid test location")?;
            let name = parts.next().ok_or("missing name")?.to_owned();
            Ok((
                id.into(),
                Link {
                    file: path.into(),
                    placeholder: parts.next() == Some("1"),
                    line,
                    name,
                },
            ))
        })
        .collect()
}

pub fn output(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .output()
        .map_err(|e| format!("{:?}: {e}", cmd.get_program()))?;
    if !out.status.success() {
        return Err(format!(
            "{:?}: {}",
            cmd.get_program(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

pub struct Binary {
    pub exe: PathBuf,
    dir: PathBuf,
    source: PathBuf,
    tests: BTreeSet<String>,
}

fn tests(command: &mut Command) -> Result<BTreeSet<String>> {
    Ok(output(command)?
        .lines()
        .filter_map(|s| s.strip_suffix(": test").map(str::to_owned))
        .collect())
}

pub fn manifest(root: &Path, link: &Link) -> Result<PathBuf> {
    link.file
        .ancestors()
        .skip(1)
        .map(|p| root.join(p).join("Cargo.toml"))
        .find(|p| p.is_file())
        .ok_or_else(|| "missing Cargo manifest".into())
}

pub fn build<'a>(
    root: &Path,
    coverage: bool,
    links: impl Iterator<Item = &'a Link>,
) -> Result<Vec<Binary>> {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(root).args([
        "test",
        "--locked",
        "--no-run",
        "--message-format=json-render-diagnostics",
    ]);
    let mut packages = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for link in links.filter(|l| l.file.extension().is_some_and(|e| e == "rs")) {
        let manifest = manifest(root, link)?;
        if !seen.insert(manifest.clone()) {
            continue;
        }
        let text = fs::read_to_string(&manifest).map_err(|e| e.to_string())?;
        let table = forgecheck_syntax::toml::parse(&text).map_err(|e| e.to_string())?;
        let name = table
            .table("package")
            .and_then(|t| t.get("name"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("missing package in {}", manifest.display()))?;
        packages.insert(name.to_string());
    }
    for name in packages {
        cmd.arg("-p").arg(name);
    }
    if coverage {
        let mut flags = env::var("RUSTFLAGS").unwrap_or_default();
        flags.push_str(" -C instrument-coverage");
        cmd.env("RUSTFLAGS", flags).env(
            "LLVM_PROFILE_FILE",
            root.join("target/forgecheck/build-%p.profraw"),
        );
    }
    let mut binaries = Vec::new();
    for line in output(&mut cmd)?.lines() {
        let doc =
            json::Document::strict(json::parse(line.as_bytes()).map_err(|e| format!("{e:?}"))?)
                .map_err(|e| format!("{e:?}"))?;
        if !matches!(
            doc.get("profile")
                .and_then(|p| p.get("test"))
                .map(|v| v.value()),
            Some(Value::Bool(true))
        ) {
            continue;
        }
        let Some(Value::String(exe)) = doc.get("executable").map(|v| v.value()) else {
            continue;
        };
        let Some(Value::String(manifest)) = doc.get("manifest_path").map(|v| v.value()) else {
            return Err("missing manifest path".into());
        };
        let Some(Value::String(source)) = doc
            .get("target")
            .and_then(|t| t.get("src_path"))
            .map(|v| v.value())
        else {
            return Err("missing target source".into());
        };
        let dir = Path::new(manifest.as_ref())
            .parent()
            .ok_or("bad manifest")?
            .to_owned();
        let mut cmd = Command::new(exe.as_ref());
        cmd.current_dir(&dir).arg("--list").env(
            "LLVM_PROFILE_FILE",
            root.join("target/forgecheck/list-%p.profraw"),
        );
        let names = tests(&mut cmd)?;
        binaries.push(Binary {
            exe: exe.as_ref().into(),
            dir,
            source: source.as_ref().into(),
            tests: names,
        });
    }
    Ok(binaries)
}

pub fn resolve<'a>(
    root: &Path,
    binaries: &'a [Binary],
    link: &Link,
) -> Option<(&'a Binary, &'a str)> {
    let path = root.join(&link.file);
    let mut matches = vec![];
    for binary in binaries {
        if !path.starts_with(&binary.dir) {
            continue;
        }
        let mut expected = link.name.clone();
        if path != binary.source {
            let relative = path.strip_prefix(binary.source.parent()?).ok();
            let Some(relative) = relative else { continue };
            let module = relative.with_extension("");
            for part in module.components().rev() {
                let segment = part.as_os_str().to_str()?;
                if segment != "mod" {
                    expected = format!("{segment}::{expected}");
                }
            }
        }
        if let Some(name) = binary.tests.get(&expected) {
            matches.push((binary, name.as_str()));
        }
    }
    match matches.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

pub enum Mode<'a> {
    Test(&'a mut Vec<String>),
    Mutant,
}

pub fn execute(
    binary: &Binary,
    name: &str,
    profile: Option<&Path>,
    mode: Mode<'_>,
) -> Result<Status> {
    let mut cmd = Command::new(&binary.exe);
    cmd.current_dir(&binary.dir)
        .args(["--exact", name, "--format", "pretty", "--color", "never"]);
    if let Some(path) = profile {
        cmd.env("LLVM_PROFILE_FILE", path);
    }
    let result = if matches!(mode, Mode::Mutant) {
        let mut child = cmd
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let start = std::time::Instant::now();
        loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                return Ok(if status.success() {
                    Status::Verified
                } else if status.code() == Some(101) {
                    Status::Failed
                } else {
                    Status::Incomplete
                });
            }
            if start.elapsed() > std::time::Duration::from_secs(30) {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(Status::Incomplete);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    } else {
        cmd.output().map_err(|e| e.to_string())?
    };
    let stdout = String::from_utf8_lossy(&result.stdout);
    if !result.status.success() {
        if let Mode::Test(diagnostics) = mode {
            diagnostics.push(format!(
                "{stdout}{}",
                String::from_utf8_lossy(&result.stderr)
            ));
        }
        return Ok(Status::Failed);
    }
    Ok(
        if stdout
            .lines()
            .any(|s| s.starts_with("test result: ok. 1 passed; 0 failed; 0 ignored;"))
        {
            Status::Verified
        } else {
            Status::Incomplete
        },
    )
}

pub fn python_test(link: &Link, diagnostics: &mut Vec<String>) -> Result<Status> {
    let result = python(&link.file)
        .arg(&link.name)
        .arg(link.line.to_string())
        .output()
        .map_err(|e| e.to_string())?;
    if !result.status.success() {
        diagnostics.push(String::from_utf8_lossy(&result.stderr).into_owned())
    }
    Ok(match result.status.code() {
        Some(0)
            if String::from_utf8_lossy(&result.stderr)
                .lines()
                .last()
                .is_some_and(|line| line == format!("forgecheck: completed {}", link.name)) =>
        {
            Status::Verified
        }
        Some(0 | 77) => Status::Incomplete,
        _ => Status::Failed,
    })
}

pub fn ensure_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))
}
