//! Map each execution to LLVM line hits and test operator mutations in an isolated copy.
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
use xtask::mutants::{expr, schema};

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

struct Mutation {
    span: rustlex::Span,
    replacement: String,
    description: String,
}

fn sites(text: &str, lines: &BTreeSet<usize>) -> Result<Vec<Mutation>> {
    let items = rustlex::items(text).map_err(|e| format!("{e:?}"))?;
    let tokens = schema::code(text);
    let starts: Vec<_> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let line = |byte| starts.partition_point(|&start| start <= byte);
    let mut changes = vec![];
    for f in items.functions {
        let Some(body) = f.body else { continue };
        if f.test
            || f.cfg_test
            || f.attributes.iter().any(|a| {
                a.text(text)
                    .is_some_and(|s| s.contains("verifies") || s.contains("::test"))
            })
            || lines
                .range(line(body.start)..=line(body.end))
                .next()
                .is_none()
        {
            continue;
        }
        let open = tokens
            .binary_search_by_key(&body.start, |t| t.span.start)
            .map_err(|_| "missing function body")?;
        let parsed = expr::body(text, &tokens, open)
            .map_err(|e| format!("{}:{}: {}", f.name, line(e.at), e.message))?;
        for site in parsed.sites {
            let (op, to, operands) = match site.kind {
                expr::Kind::Binary { op, lhs, rhs } => {
                    let from = op.text(text).ok_or("bad operator span")?;
                    // One build per operator, retaining the original boundary choices.
                    let Some(&to) = schema::replacements(from).first() else {
                        continue;
                    };
                    (op, to, Some((lhs, rhs)))
                }
                expr::Kind::Unary { op, .. } if op.text(text) == Some("!") => (op, "", None),
                _ => continue,
            };
            let n = line(op.start);
            if !lines.contains(&n) {
                continue;
            }
            let from = op.text(text).ok_or("bad operator span")?;
            // A raw substitution such as a && b -> a || b inside a longer
            // expression could also change which operands belong together.
            let (span, replacement) = if let Some((lhs, rhs)) = operands
                && expr::precedence(from) != expr::precedence(to)
            {
                let left = lhs.text(text).ok_or("bad left operand")?;
                let right = rhs.text(text).ok_or("bad right operand")?;
                (site.span, format!("(({left}) {to} ({right}))"))
            } else {
                (op, if to.is_empty() { " " } else { to }.to_owned())
            };
            let start = starts.get(n - 1).ok_or("missing line start")?;
            let column = text
                .get(*start..op.start)
                .ok_or("bad column")?
                .chars()
                .count()
                + 1;
            let target = if to.is_empty() { "removed" } else { to };
            changes.push(Mutation {
                span,
                replacement,
                description: format!("{n}:{column} {from} -> {target}"),
            });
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
    let mut inconclusive = 0;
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
        for Mutation {
            span,
            replacement,
            description,
        } in sites(&text, &lines).map_err(|e| format!("{}: {e}", file.display()))?
        {
            let mut changed = text.clone();
            changed.replace_range(span.start..span.end, &replacement);
            fs::write(&dest, changed).map_err(|e| e.to_string())?;
            let result = runner::build(&root, false, links.iter());
            if let Ok(bins) = result {
                let mut outcome = Status::Verified;
                for link in &linked {
                    let (bin, name) = runner::resolve(&root, &bins, link)
                        .ok_or("test missing from mutated build")?;
                    outcome = outcome.max(runner::execute(bin, name, None, true)?);
                    if outcome == Status::Failed {
                        break;
                    }
                }
                let verdict = match outcome {
                    Status::Failed => {
                        killed += 1;
                        total += 1;
                        "detected"
                    }
                    Status::Verified => {
                        total += 1;
                        "survived"
                    }
                    Status::Incomplete => {
                        inconclusive += 1;
                        "inconclusive"
                    }
                };
                details.push(format!("{verdict} {}:{description}", file.display()));
            } else {
                invalid += 1;
                details.push(format!("unbuildable {}:{description}", file.display()));
            }
            fs::write(&dest, &text).map_err(|e| e.to_string())?;
        }
    }
    details.push(format!(
        "mutations {killed}/{total} detected, {invalid} unbuildable, {inconclusive} inconclusive"
    ));
    Ok(
        if total == 0 || (total == killed && (invalid > 0 || inconclusive > 0)) {
            Status::Incomplete
        } else if total == killed {
            Status::Verified
        } else {
            Status::Failed
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mutate_covered_operators_in_expressions() -> Result<()> {
        let text = r#"fn sample(a: &i32, b: i32) {
    let _: Vec<i32> = Vec::<i32>::new();
    let _ = |x: i32| -x;
    assert!(*a > b && true);
    let _ = "1 + 2"; // a || b
    let _ = *a - b;
    let _ = a == &b;
}
#[test] fn other() { let _ = 1 + 2; }"#;
        let found = sites(text, &(1..=9).filter(|n| *n != 7).collect())?;
        assert_eq!(found.len(), 1);
        assert!(found.iter().any(|m| m.description == "6:16 - -> +"));
        Ok(())
    }

    #[test]
    fn one_replacement_per_covered_operator() -> Result<()> {
        for (op, to) in [
            ("<", "<="),
            ("<=", "<"),
            (">", ">="),
            (">=", ">"),
            ("==", "!="),
            ("!=", "=="),
            ("&&", "||"),
            ("||", "&&"),
            ("+", "-"),
            ("-", "+"),
            ("*", "+"),
            ("/", "*"),
            ("%", "/"),
            ("&", "|"),
            ("|", "&"),
            ("^", "&"),
            ("<<", ">>"),
            (">>", "<<"),
        ] {
            let text = format!("fn f() {{ a\n{op} b }}");
            assert!(sites(&text, &BTreeSet::from([1]))?.is_empty());
            let found = sites(&text, &BTreeSet::from([2]))?;
            assert_eq!(found.len(), 1, "{op}");
            assert!(
                found
                    .iter()
                    .any(|m| m.description == format!("2:1 {op} -> {to}")),
                "{op}"
            );
        }
        Ok(())
    }

    #[test]
    fn replacement_preserves_operand_grouping() -> Result<()> {
        let text = "fn sample(a:bool,b:bool,c:bool)->bool { a && b && c }";
        let found = sites(text, &BTreeSet::from([1]))?;
        let results: Vec<_> = found
            .iter()
            .map(|m| {
                let mut s = text.to_string();
                s.replace_range(m.span.start..m.span.end, &m.replacement);
                s
            })
            .collect();
        assert_eq!(results.len(), 2);
        assert!(
            results.iter().any(|s| s.ends_with("{ ((a) || (b)) && c }")),
            "{results:?}"
        );
        assert!(
            results.iter().any(|s| s.ends_with("{ ((a && b) || (c)) }")),
            "{results:?}"
        );
        Ok(())
    }
}
