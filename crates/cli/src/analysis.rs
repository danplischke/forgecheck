//! Map each execution to LLVM line hits and test comparison mutations in an isolated copy.
use crate::{
    registry::{Link, Registry, Result},
    runner::{self, Binary, output},
};
use forgecheck_core::Status;
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
use testkit::rustlex;

pub type Hits = BTreeSet<(PathBuf, usize)>;

fn llvm(tool: &str) -> Command {
    let name = format!("llvm-{tool}");
    if let Some(dir) = env::var_os("LLVM_BIN") {
        return Command::new(Path::new(&dir).join(name));
    }
    let brew = Path::new("/opt/homebrew/opt/llvm/bin").join(&name);
    if brew.is_file() {
        Command::new(brew)
    } else {
        Command::new(name)
    }
}

pub fn coverage(root: &Path, bin: &Binary, raw: &Path) -> Result<Hits> {
    let data = raw.with_extension("profdata");
    output(
        llvm("profdata")
            .args(["merge", "-sparse"])
            .arg(raw)
            .arg("-o")
            .arg(&data),
    )?;
    let text = output(
        llvm("cov")
            .arg("export")
            .arg(&bin.exe)
            .arg("--format=lcov")
            .arg("--instr-profile")
            .arg(&data),
    )?;
    let mut hits = Hits::new();
    let mut file = None;
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("SF:") {
            file = Path::new(name)
                .strip_prefix(root)
                .ok()
                .filter(|p| p.extension().is_some_and(|s| s == "rs") && !p.starts_with("target"))
                .map(Path::to_owned);
        }
        if let Some(file) = &file
            && let Some(entry) = line.strip_prefix("DA:")
            && let Some((n, count)) = entry.split_once(',')
            && count.parse::<u64>().unwrap_or_default() > 0
        {
            hits.insert((file.clone(), n.parse().map_err(|_| "invalid lcov line")?));
        }
    }
    Ok(hits)
}

struct Sandbox(PathBuf);
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sites(text: &str, lines: &BTreeSet<usize>) -> Result<Vec<(rustlex::Span, usize, &'static str)>> {
    let items = rustlex::items(text).map_err(|e| format!("{e:?}"))?;
    let mut changes = vec![];
    for token in rustlex::tokens(text) {
        let replacement = match token.span.text(text) {
            Some(">") => ">=",
            Some("<") => "<=",
            Some(">=") => ">",
            Some("<=") => "<",
            Some("==") => "!=",
            Some("!=") => "==",
            _ => continue,
        };
        let within = items
            .functions
            .iter()
            .filter(|f| {
                f.body
                    .is_some_and(|b| b.start <= token.span.start && token.span.end <= b.end)
            })
            .min_by_key(|f| f.span.end - f.span.start);
        let Some(f) = within else { continue };
        if f.test
            || f.cfg_test
            || f.attributes.iter().any(|a| {
                a.text(text)
                    .is_some_and(|s| s.contains("verifies") || s.contains("::test"))
            })
        {
            continue;
        }
        let n = text
            .get(..token.span.start)
            .ok_or("bad span")?
            .lines()
            .count();
        if lines.contains(&n) {
            changes.push((token.span, n, replacement));
        }
    }
    Ok(changes)
}

pub fn mutations(
    registry: &Registry,
    links: &[Link],
    hits: &Hits,
    details: &mut Vec<String>,
) -> Result<Status> {
    // Sibling copies preserve relative paths to external workspace dependencies.
    let workspace = env::current_dir().map_err(|e| e.to_string())?;
    let parent = workspace
        .parent()
        .ok_or("cannot isolate a filesystem root")?;
    let path = parent.join(format!(".forgecheck-mutations-{}", std::process::id()));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&path).map_err(|e| e.to_string())?;
    let sandbox = Sandbox(path);
    let root = sandbox.0.canonicalize().map_err(|e| e.to_string())?;
    for file in &registry.files {
        let dest = root.join(file);
        if let Some(parent) = dest.parent() {
            runner::ensure_dir(parent)?;
        }
        fs::copy(file, dest).map_err(|e| e.to_string())?;
    }
    let linked: Vec<_> = links
        .iter()
        .filter(|l| l.file.extension().is_some_and(|e| e == "rs"))
        .collect();
    let baseline = runner::build(&root, false, links.iter())?;
    for link in &linked {
        let (bin, name) =
            runner::resolve(&root, &baseline, link).ok_or("missing test in mutation copy")?;
        if runner::execute(bin, name, None, false)? != Status::Verified {
            return Err("mutation baseline did not pass".into());
        }
    }
    let mut total = 0;
    let mut killed = 0;
    let mut invalid = 0;
    let files: BTreeSet<_> = hits.iter().map(|(f, _)| f).collect();
    for file in files {
        if !registry.files.contains(file)
            || file.components().any(|part| part.as_os_str() == "tests")
        {
            continue;
        }
        let text = fs::read_to_string(file).map_err(|e| e.to_string())?;
        let lines = hits
            .iter()
            .filter_map(|(f, n)| (f == file).then_some(*n))
            .collect();
        let dest = root.join(file);
        for (span, line, to) in sites(&text, &lines)? {
            let mut changed = text.clone();
            changed.replace_range(span.start..span.end, to);
            fs::write(&dest, changed).map_err(|e| e.to_string())?;
            let result = runner::build(&root, false, links.iter());
            if let Ok(bins) = result {
                total += 1;
                let mut detected = false;
                for link in &linked {
                    let (bin, name) = runner::resolve(&root, &bins, link)
                        .ok_or("test missing from mutated build")?;
                    if runner::execute(bin, name, None, true)? == Status::Failed {
                        detected = true;
                        break;
                    }
                }
                if detected {
                    killed += 1;
                } else {
                    details.push(format!(
                        "survived {}:{line} {} -> {to}",
                        file.display(),
                        span.text(&text).unwrap_or_default()
                    ));
                }
            } else {
                invalid += 1;
            }
            fs::write(&dest, &text).map_err(|e| e.to_string())?;
        }
    }
    details.push(format!(
        "mutations {killed}/{total} detected, {invalid} unbuildable"
    ));
    Ok(if total == 0 || (total == killed && invalid > 0) {
        Status::Incomplete
    } else if total == killed {
        Status::Verified
    } else {
        Status::Failed
    })
}
