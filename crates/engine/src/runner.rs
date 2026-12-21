//! Reconcile source links with the actual test harness inventory.
use crate::registry::{Link, Result};
use forgecheck_core::Status;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
use testkit::json::{self, Value};

const PYTHON: &str = include_str!("../../../adapters/python/runner.py");
const HELPER: &str = include_str!("../helper/main.rs");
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
    environment: Environment,
}

/// Variables Cargo sets for a test beyond those Forgecheck inherited.
type Environment = Vec<(String, String)>;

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

/// Builds test binaries in one workspace and runs them the way Cargo would.
pub struct Harness {
    root: PathBuf,
    coverage: bool,
    /// By test binary. A mutant is built at the same path as the original, so
    /// one recording serves a whole campaign.
    environments: BTreeMap<PathBuf, Environment>,
}

const HELPER_DIR: &str = "target/forgecheck/cargo";

fn helper() -> String {
    format!("{HELPER_DIR}/helper{}", env::consts::EXE_SUFFIX)
}

fn rustc(root: &Path) -> Command {
    let mut cmd = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()));
    cmd.current_dir(root);
    cmd
}

impl Harness {
    pub fn new(root: &Path, coverage: bool) -> Result<Self> {
        let harness = Self {
            root: root.into(),
            coverage,
            environments: BTreeMap::new(),
        };
        ensure_dir(&root.join(HELPER_DIR).join("environment"))?;
        let source = root.join(HELPER_DIR).join("helper.rs");
        fs::write(&source, HELPER).map_err(|e| e.to_string())?;
        output(
            rustc(root)
                .args(["--edition", "2021", "-o"])
                .arg(root.join(helper()))
                .arg(&source),
        )?;
        Ok(harness)
    }

    fn cargo(&self, packages: &BTreeSet<String>) -> Command {
        let mut cmd = Command::new("cargo");
        cmd.current_dir(&self.root).args(["test", "--locked"]);
        for name in packages {
            cmd.arg("-p").arg(name);
        }
        if self.coverage {
            // RUSTFLAGS would replace the flags in Cargo's configuration. The
            // wrapper is not part of Cargo's cache key, so instrumented
            // builds need directories of their own.
            let dir = self.root.join("target/forgecheck-coverage");
            if let Some(wrapper) = env::var_os("RUSTC_WRAPPER").filter(|w| !w.is_empty()) {
                cmd.env("FORGECHECK_RUSTC_WRAPPER", wrapper);
            }
            cmd.arg("--target-dir")
                .arg(&dir)
                .env("CARGO_BUILD_BUILD_DIR", &dir)
                .env("RUSTC_WRAPPER", self.root.join(helper()))
                .env(
                    "LLVM_PROFILE_FILE",
                    self.root.join("target/forgecheck/build-%p.profraw"),
                );
        }
        cmd
    }

    /// Let Cargo start the already built `binaries` through a runner that
    /// records their environment.
    fn record(&mut self, packages: &BTreeSet<String>, binaries: &[PathBuf]) -> Result<()> {
        let list = output(rustc(&self.root).args(["--print", "target-list"]))?;
        let known: BTreeSet<_> = list.lines().collect();
        // The runner is configured per target: the host, or the one from
        // build.target, which then names a directory above the binaries.
        let mut targets: BTreeSet<_> = binaries
            .iter()
            .flat_map(|b| b.iter())
            .filter_map(|part| part.to_str())
            .filter(|part| known.contains(part))
            .map(str::to_owned)
            .collect();
        let version = output(rustc(&self.root).arg("-vV"))?;
        targets.extend(
            version
                .lines()
                .find_map(|line| line.strip_prefix("host: "))
                .map(str::to_owned),
        );
        let mut own: BTreeSet<_> = [
            "CARGO_BUILD_BUILD_DIR",
            "RUSTC_WRAPPER",
            "FORGECHECK_RUSTC_WRAPPER",
            "LLVM_PROFILE_FILE",
        ]
        .map(String::from)
        .into();
        let mut cmd = self.cargo(packages);
        // Test targets only, since documentation tests ignore the runner.
        cmd.args(["--tests", "--quiet"]);
        for target in targets {
            let name = target.replace(['-', '.'], "_").to_uppercase();
            let name = format!("CARGO_TARGET_{name}_RUNNER");
            // A variable overrides any configured runner. Cargo splits it at
            // spaces, which a path relative to the workspace cannot have.
            cmd.env(&name, format!("{} --environment", helper()));
            own.insert(name);
        }
        let dir = self.root.join(HELPER_DIR).join("environment");
        let recorded = || -> Result<Vec<PathBuf>> {
            fs::read_dir(&dir)
                .and_then(|entries| entries.map(|e| e.map(|e| e.path())).collect())
                .map_err(|e| format!("{}: {e}", dir.display()))
        };
        for stale in recorded()? {
            fs::remove_file(stale).map_err(|e| e.to_string())?;
        }
        output(&mut cmd)?;
        for file in recorded()? {
            let text = fs::read_to_string(&file).map_err(|e| e.to_string())?;
            fs::remove_file(&file).map_err(|e| e.to_string())?;
            let mut parts = text.split('\0');
            let binary = parts.next().ok_or("missing recorded binary")?;
            let mut environment = Environment::new();
            while let (Some(name), Some(value)) = (parts.next(), parts.next()) {
                if !own.contains(name) && env::var(name).ok().as_deref() != Some(value) {
                    environment.push((name.into(), value.into()));
                }
            }
            self.environments.insert(binary.into(), environment);
        }
        Ok(())
    }

    pub fn build<'a>(&mut self, links: impl Iterator<Item = &'a Link>) -> Result<Vec<Binary>> {
        let root = self.root.clone();
        let mut packages = BTreeSet::new();
        let mut seen = BTreeSet::new();
        for link in links.filter(|l| l.file.extension().is_some_and(|e| e == "rs")) {
            let manifest = manifest(&root, link)?;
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
        let mut cmd = self.cargo(&packages);
        cmd.args(["--no-run", "--message-format=json-render-diagnostics"]);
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
            binaries.push(Binary {
                exe: exe.as_ref().into(),
                dir,
                source: source.as_ref().into(),
                tests: BTreeSet::new(),
                environment: Environment::new(),
            });
        }
        if binaries
            .iter()
            .any(|b| !self.environments.contains_key(&b.exe))
        {
            let paths: Vec<_> = binaries.iter().map(|b| b.exe.clone()).collect();
            self.record(&packages, &paths)?;
        }
        for binary in &mut binaries {
            binary.environment = self
                .environments
                .get(&binary.exe)
                .ok_or_else(|| format!("Cargo did not run {}", binary.exe.display()))?
                .clone();
            let mut cmd = binary.command();
            cmd.arg("--list").env(
                "LLVM_PROFILE_FILE",
                root.join("target/forgecheck/list-%p.profraw"),
            );
            binary.tests = tests(&mut cmd)?;
        }
        Ok(binaries)
    }
}

impl Binary {
    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.exe);
        cmd.current_dir(&self.dir)
            .envs(self.environment.iter().map(|(k, v)| (k, v)));
        cmd
    }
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
    let mut cmd = binary.command();
    cmd.args(["--exact", name, "--format", "pretty", "--color", "never"]);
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
