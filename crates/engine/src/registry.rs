//! Registry parsing, source inventory, and conservative cache invalidation.
use forgecheck_syntax::{
    files::{self, Entry},
    toml::{self, Table, Value},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use testkit::{rustlex, sha256};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    pub placeholder: bool,
    pub file: PathBuf,
    pub name: String,
    pub line: usize,
}

#[derive(PartialEq, Eq)]
pub struct Requirement {
    pub description: String,
    pub source: Option<String>,
    pub links: Vec<Link>,
}

#[derive(Default)]
pub struct Policy {
    pub coverage: bool,
    pub mutation: bool,
    pub independent: Vec<String>,
    pub targets: Vec<String>,
    pub ratchet: bool,
    pub environment: Vec<String>,
    /// Reviewed mutants by ID, with the reason each cannot be detected.
    pub accept: BTreeMap<String, String>,
}

fn accepted(table: &Table) -> Result<BTreeMap<String, String>> {
    let mut accepted = BTreeMap::new();
    let Some(value) = table.get("accept") else {
        return Ok(accepted);
    };
    for entry in value.as_array().ok_or("expected [[verification.accept]]")? {
        let entry = entry.as_table().ok_or("expected [[verification.accept]]")?;
        let field = |key: &str| {
            entry
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("line {}: accepted mutant needs {key}", entry.line))
        };
        if let Some(other) = entry
            .entries
            .iter()
            .find(|e| !matches!(e.key.as_str(), "id" | "reason"))
        {
            return Err(format!("unknown verification.accept.{}", other.key));
        }
        let id = field("id")?;
        if id.len() != 16 || !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(format!(
                "line {}: {id} is not a mutant ID from a verification report",
                entry.line
            ));
        }
        if accepted
            .insert(id.into(), field("reason")?.into())
            .is_some()
        {
            return Err(format!("mutant {id} is accepted twice"));
        }
    }
    Ok(accepted)
}

fn strings(table: &Table, key: &str) -> Result<Vec<String>> {
    table
        .get(key)
        .map(|v| {
            v.as_array()
                .ok_or_else(|| format!("{key} must be a string array"))?
                .iter()
                .map(|s| {
                    s.as_str()
                        .filter(|v| !v.is_empty())
                        .map(String::from)
                        .ok_or_else(|| format!("invalid {key} value"))
                })
                .collect()
        })
        .unwrap_or_else(|| Ok(vec![]))
}

fn boolean(table: &Table, key: &str, default: bool) -> Result<bool> {
    table.get(key).map_or(Ok(default), |v| {
        v.as_bool().ok_or_else(|| format!("{key} must be boolean"))
    })
}

impl Policy {
    pub fn load() -> Result<Self> {
        let mut policy = Self::default();
        if !Path::new("forgecheck.toml").exists() {
            return Ok(policy);
        }
        let config = super::config()?;
        for (key, keys) in [
            (
                "verification",
                &[
                    "execution",
                    "coverage",
                    "mutation",
                    "independent",
                    "verifier",
                    "environment",
                    "accept",
                ][..],
            ),
            ("platforms", &["targets"][..]),
            ("policy", &["prevent_regression"][..]),
        ] {
            if let Some(value) = config.get(key) {
                let table = value
                    .as_table()
                    .ok_or_else(|| format!("expected [{key}]"))?;
                for entry in &table.entries {
                    if !keys.contains(&entry.key.as_str()) {
                        return Err(format!("unknown {key}.{}", entry.key));
                    }
                }
            }
        }
        if let Some(t) = config.table("verification") {
            if !boolean(t, "execution", true)? {
                return Err("verification requires execution".into());
            }
            policy.mutation = boolean(t, "mutation", false)?;
            policy.accept = accepted(t)?;
            policy.environment = strings(t, "environment")?;
            if policy
                .environment
                .iter()
                .any(|key| key.contains(['=', '\0']))
            {
                return Err("invalid environment name".into());
            }
            policy.coverage = boolean(t, "coverage", false)? || policy.mutation;
            if boolean(t, "independent", false)? {
                policy.independent = strings(t, "verifier")?;
                if policy.independent.is_empty() {
                    return Err(
                        "independent verification requires verifier = [program, ...]".into(),
                    );
                }
            } else if t.get("verifier").is_some() && t.get("independent").is_none() {
                return Err(
                    "verification.verifier only runs with independent = true (set it to false to keep the verifier off)"
                        .into(),
                );
            }
        }
        if let Some(t) = config.table("platforms") {
            policy.targets = strings(t, "targets")?;
            if policy
                .targets
                .iter()
                .any(|t| !forgecheck_core::valid_id(t) || t.contains(':'))
            {
                return Err("invalid platform target".into());
            }
        }
        if let Some(t) = config.table("policy") {
            policy.ratchet = boolean(t, "prevent_regression", false)?;
        }
        Ok(policy)
    }
}

#[derive(PartialEq, Eq)]
pub enum Format {
    Native,
    Sections,
    Numbered,
}

pub struct Registry {
    pub requirements: BTreeMap<String, Requirement>,
    pub fingerprint: String,
    pub environment: BTreeSet<String>,
    pub files: Vec<PathBuf>,
}

fn read_registry() -> Result<BTreeMap<String, Requirement>> {
    let text =
        fs::read_to_string("requirements.toml").map_err(|e| format!("requirements.toml: {e}"))?;
    let doc = toml::parse(&text).map_err(|e| e.to_string())?;
    let rows = doc
        .get("requirement")
        .and_then(Value::as_array)
        .filter(|r| !r.is_empty())
        .ok_or("expected [[requirement]]")?;
    let mut result = BTreeMap::new();
    for row in rows {
        let table = row.as_table().ok_or("invalid requirement")?;
        let field = |key: &str| {
            table
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(String::from)
                .ok_or_else(|| format!("line {}: invalid {key}", table.line))
        };
        let id = field("id")?;
        if !forgecheck_core::valid_id(&id) || result.contains_key(&id) {
            return Err(format!("invalid or duplicate ID {id}"));
        }
        let source = table.get("source").map(|_| field("source")).transpose()?;
        result.insert(
            id,
            Requirement {
                description: field("description")?,
                source,
                links: vec![],
            },
        );
    }
    Ok(result)
}

/// Collect every workspace file. `linked` receives those reached through a
/// symbolic link.
fn walk(
    dir: &Path,
    through_link: bool,
    files: &mut Vec<PathBuf>,
    linked: &mut BTreeSet<PathBuf>,
) -> Result<()> {
    for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let through_link = through_link || kind.is_symlink();
        match files::classify(Path::new("."), &path, kind)? {
            Entry::Directory => {
                let ignored = match entry.file_name().to_str() {
                    // Also a valid module name.
                    Some("venv") => path.join("pyvenv.cfg").is_file(),
                    Some(
                        ".git" | ".venv" | "__pycache__" | "node_modules" | ".pytest_cache"
                        | ".forgecheck",
                    ) => true,
                    _ => false,
                };
                if !ignored {
                    walk(&path, through_link, files, linked)?;
                }
            }
            Entry::File => {
                let path = path.strip_prefix(".").unwrap_or(&path).to_path_buf();
                if through_link {
                    linked.insert(path.clone());
                }
                files.push(path);
            }
            Entry::Skip => {}
        }
    }
    Ok(())
}

pub fn fingerprint_with(
    files: &[PathBuf],
    mut contents: impl FnMut(&Path, Vec<u8>) -> Result<Vec<u8>>,
) -> Result<String> {
    let mut hash = sha256::Hasher::new();
    let mut add = |bytes: &[u8]| -> Result<()> {
        hash.update(&(bytes.len() as u64).to_le_bytes())
            .map_err(|_| "input too large")?;
        hash.update(bytes).map_err(|_| "input too large".into())
    };
    add(env!("CARGO_PKG_VERSION").as_bytes())?;
    for file in files {
        if file == Path::new("requirements.toml") {
            continue;
        }
        let path = file.to_str().ok_or("non-UTF8 path")?.replace('\\', "/");
        add(path.as_bytes())?;
        let data = fs::read(file).map_err(|e| format!("{path}: {e}"))?;
        add(&contents(file, data)?)?;
    }
    Ok(sha256::hex(&hash.finish()))
}

fn qualified(f: &rustlex::Function<'_>, modules: &[rustlex::Module<'_>]) -> String {
    let mut name = f.name.trim_start_matches("r#").to_string();
    let mut parent = f.module;
    while let Some(module) = parent.and_then(|m| modules.get(m)) {
        name = format!("{}::{name}", module.name.trim_start_matches("r#"));
        parent = module.parent;
    }
    name
}

// libtest only lists the active name. Account for inactive alternatives too.
pub fn ambiguous_tests(file: &Path) -> Result<BTreeSet<String>> {
    let source = fs::read_to_string(file).map_err(|e| e.to_string())?;
    let items = rustlex::items(&source).map_err(|e| format!("{e:?}"))?;
    let mut names = BTreeSet::new();
    let mut ambiguous = BTreeSet::new();
    for f in &items.functions {
        if f.test
            || f.attributes
                .iter()
                .any(|a| a.text(&source).is_some_and(|s| s.contains("test")))
        {
            let name = qualified(f, &items.modules);
            if !names.insert(name.clone()) {
                ambiguous.insert(name);
            }
        }
    }
    Ok(ambiguous)
}

pub fn rust_links(file: &Path, text: &str) -> Result<Vec<(String, Link)>> {
    let mut links = vec![];
    if !text.contains("verifies") && !text.contains("// spec:") {
        return Ok(links);
    }
    let items = rustlex::items(text).map_err(|e| format!("{}: {e:?}", file.display()))?;
    for f in items.functions {
        let mut ids = BTreeSet::new();
        let mut test = false;
        for span in &f.attributes {
            let attr = span.text(text).ok_or("invalid attribute span")?;
            let tokens = rustlex::tokens(attr);
            let words: Vec<_> = tokens
                .iter()
                .filter(|t| !t.kind.is_trivia())
                .filter_map(|t| t.span.text(attr))
                .collect();
            let path = words
                .iter()
                .take_while(|w| !matches!(**w, "(" | "]"))
                .copied()
                .collect::<String>();
            test |= path == "#[test" || path.ends_with("::test");
            if path != "#[forgecheck::verifies" {
                continue;
            }
            let raw = attr
                .split_once('(')
                .and_then(|(_, tail)| tail.rsplit_once(')'))
                .ok_or("expected verifies(\"ID\")")?
                .0;
            for part in raw.trim().trim_end_matches(',').split(',') {
                let id = part
                    .trim()
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .filter(|s| forgecheck_core::valid_id(s))
                    .ok_or_else(|| format!("invalid verifies annotation on {}", f.name))?;
                if !ids.insert(id.to_owned()) {
                    return Err(format!("duplicate link {id} on {}", f.name));
                }
            }
        }
        let before = text.get(..f.span.start).ok_or("invalid source span")?;
        if test {
            for line in before.trim_end_matches([' ', '\t']).lines().rev() {
                let Some(comment) = line.trim().strip_prefix("//") else {
                    break;
                };
                if let Some(rest) = comment.trim().strip_prefix("spec:")
                    && !rest.trim().starts_with("none")
                {
                    ids.extend(rest.split(',').map(|s| s.trim().to_owned()));
                }
            }
        }
        if ids.is_empty() {
            continue;
        }
        if !test {
            return Err(format!(
                "{}: {} needs a test attribute",
                file.display(),
                f.name
            ));
        }
        let name = qualified(&f, &items.modules);
        let link = Link {
            placeholder: f.placeholder(text),
            file: file.into(),
            line: before.bytes().filter(|b| *b == b'\n').count() + 1,
            name,
        };
        for id in ids {
            links.push((id, link.clone()))
        }
    }
    Ok(links)
}

impl Registry {
    pub fn row_hash(&self, id: &str, row: &Requirement) -> Result<String> {
        let input = format!("{}\0{id}\0{}", self.fingerprint, row.description);
        Ok(sha256::hex(
            &sha256::digest(input.as_bytes()).map_err(|_| "requirement too large")?,
        ))
    }

    pub fn load() -> Result<Self> {
        let mut files = vec![];
        let mut linked = BTreeSet::new();
        walk(Path::new("."), false, &mut files, &mut linked)?;
        files.sort();
        let (mut requirements, format) = if Path::new("requirements.toml").is_file() {
            (read_registry()?, Format::Native)
        } else {
            super::legacy::load()?
        };
        if requirements.is_empty() {
            return Err("no tested requirements".into());
        }
        let mut environment = BTreeSet::new();
        // Discover links from the same source bytes used in the snapshot.
        // Numbered registries have their own range-aware citation scanner.
        let fingerprint = fingerprint_with(&files, |path, data| {
            // Track the contents behind a symbolic link, but take test links
            // from regular files so an alias is not a second test.
            if linked.contains(path) {
                if path.extension().is_some_and(|e| e == "rs")
                    && let Ok(text) = std::str::from_utf8(&data)
                {
                    super::context::discover(text, &mut environment);
                }
                return Ok(data);
            }
            let links = match path.extension().and_then(|e| e.to_str()) {
                Some("rs") => {
                    let text = std::str::from_utf8(&data)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    super::context::discover(text, &mut environment);
                    if format == Format::Numbered
                        || (format == Format::Sections && path.starts_with("tools/spec-coverage"))
                    {
                        return Ok(data);
                    }
                    rust_links(path, text)?
                }
                Some("py")
                    if format == Format::Native
                        && std::str::from_utf8(&data)
                            .is_ok_and(|s| s.contains("forgecheck.verifies")) =>
                {
                    super::runner::python_links(path)?
                }
                _ => return Ok(data),
            };
            for (id, link) in links {
                if let Some(row) = requirements.get_mut(&id) {
                    row.links.push(link)
                } else if format == Format::Native {
                    return Err(format!(
                        "{}:{} unknown requirement {id}",
                        path.display(),
                        link.line
                    ));
                }
            }
            Ok(data)
        })?;
        for row in requirements.values_mut() {
            row.links.sort();
            row.links.dedup();
        }
        Ok(Self {
            requirements,
            fingerprint,
            environment,
            files,
        })
    }
}
