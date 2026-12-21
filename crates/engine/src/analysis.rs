//! Map each execution to LLVM line hits and test operator mutations in an isolated copy.
use crate::{
    registry::{Link, Registry, Result},
    runner::{self, Binary, output},
};
use forgecheck_core::Status;
use forgecheck_syntax::{self as schema, expr};
use std::{
    collections::{BTreeMap, BTreeSet},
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

struct Mutation {
    line: usize,
    span: rustlex::Span,
    replacement: String,
    description: String,
}

/// A covered function the expression parser cannot read.
struct Unread {
    lines: std::ops::RangeInclusive<usize>,
    description: String,
}

fn sites(text: &str, lines: &BTreeSet<usize>) -> Result<(Vec<Mutation>, Vec<Unread>)> {
    let items = rustlex::items(text).map_err(|e| format!("{e:?}"))?;
    let tokens = schema::code(text);
    let starts: Vec<_> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let line = |byte| starts.partition_point(|&start| start <= byte);
    let mut changes = vec![];
    let mut unread = vec![];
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
        let parsed = match expr::body(text, &tokens, open) {
            Ok(parsed) => parsed,
            Err(e) => {
                let first = line(body.start);
                unread.push(Unread {
                    lines: first..=line(body.end),
                    description: format!("{first} {}: {}", f.name, e.message),
                });
                continue;
            }
        };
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
                line: n,
                span,
                replacement,
                description: format!("{n}:{column} {from} -> {target}"),
            });
        }
    }
    Ok((changes, unread))
}

pub struct Job<'a> {
    pub links: &'a [Link],
    pub hits: &'a Hits,
    pub record: &'a mut crate::store::Record,
}

#[derive(Default)]
struct Score {
    detected: usize,
    survived: usize,
    invalid: usize,
    inconclusive: usize,
    unread: usize,
}
impl Score {
    fn observe(&mut self, outcome: Option<Status>) -> &'static str {
        match outcome {
            Some(Status::Failed) => {
                self.detected += 1;
                "detected"
            }
            Some(Status::Verified) => {
                self.survived += 1;
                "survived"
            }
            Some(Status::Incomplete) => {
                self.inconclusive += 1;
                "inconclusive"
            }
            None => {
                self.invalid += 1;
                "unbuildable"
            }
        }
    }
    fn finish(self, record: &mut crate::store::Record) {
        let total = self.detected + self.survived;
        record.details.push(format!(
            "mutations {}/{total} detected, {} unbuildable, {} inconclusive",
            self.detected, self.invalid, self.inconclusive
        ));
        let status = if self.survived > 0 {
            Status::Failed
        } else if total == 0 || self.invalid > 0 || self.inconclusive > 0 || self.unread > 0 {
            Status::Incomplete
        } else {
            Status::Verified
        };
        record.status = record.status.max(status);
    }
}

pub fn rust_links(links: &[Link]) -> impl Iterator<Item = &Link> {
    links
        .iter()
        .filter(|l| l.file.extension().is_some_and(|e| e == "rs"))
}

pub fn mutations<'a>(registry: &Registry, jobs: impl Iterator<Item = Job<'a>>) -> Result<()> {
    // Different package sets can change Cargo feature unification.
    let mut groups = BTreeMap::new();
    for job in jobs {
        let packages = rust_links(job.links)
            .map(|link| runner::manifest(Path::new("."), link))
            .collect::<Result<BTreeSet<_>>>()?;
        groups
            .entry(packages)
            .or_insert_with(Vec::new)
            .push((job, Score::default()));
    }
    for mut group in groups.into_values() {
        campaign(registry, &mut group)?;
        for (job, score) in group {
            score.finish(job.record);
        }
    }
    Ok(())
}

fn campaign(registry: &Registry, jobs: &mut [(Job<'_>, Score)]) -> Result<()> {
    // Sibling copies preserve relative paths to external workspace dependencies.
    let workspace = env::current_dir().map_err(|e| e.to_string())?;
    let parent = workspace
        .parent()
        .ok_or("cannot isolate a filesystem root")?;
    let path = parent.join(format!(".forgecheck-mutations-{}", std::process::id()));
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(&path).map_err(|e| e.to_string())?;
    let sandbox = Sandbox(path);
    // Already absolute. Canonicalization would introduce a verbatim
    // Windows prefix that does not match Cargo's reported source paths.
    let root = sandbox.0.clone();
    for file in &registry.files {
        let dest = root.join(file);
        if let Some(parent) = dest.parent() {
            runner::ensure_dir(parent)?;
        }
        fs::copy(file, dest).map_err(|e| e.to_string())?;
    }
    let links: BTreeSet<_> = jobs
        .iter()
        .flat_map(|(job, _)| rust_links(job.links))
        .cloned()
        .collect();
    let mut harness = runner::Harness::new(&root, false)?;
    let baseline = harness.build(links.iter())?;
    for link in &links {
        let (bin, name) =
            runner::resolve(&root, &baseline, link).ok_or("missing test in mutation copy")?;
        let mut diagnostics = Vec::new();
        if runner::execute(bin, name, None, runner::Mode::Test(&mut diagnostics))?
            != Status::Verified
        {
            return Err(format!(
                "mutation baseline did not pass\n{}",
                diagnostics.join("\n")
            ));
        }
    }
    // Invert the coverage map so an unrelated test cannot kill a row's mutant.
    let mut owners: BTreeMap<&PathBuf, BTreeMap<usize, Vec<usize>>> = BTreeMap::new();
    for (id, (job, _)) in jobs.iter().enumerate() {
        for (file, line) in job.hits {
            owners
                .entry(file)
                .or_default()
                .entry(*line)
                .or_default()
                .push(id);
        }
    }
    for (file, by_line) in owners {
        let text = fs::read_to_string(file).map_err(|e| e.to_string())?;
        let lines = by_line.keys().copied().collect();
        let dest = root.join(file);
        let (changes, unread) =
            sites(&text, &lines).map_err(|e| format!("{}: {e}", file.display()))?;
        // Only the requirements that reach the function lose evidence.
        for Unread { lines, description } in unread {
            let affected: BTreeSet<_> = by_line.range(lines).flat_map(|(_, ids)| ids).collect();
            for id in affected {
                let (job, score) = jobs.get_mut(*id).ok_or("invalid mutation owner")?;
                score.unread += 1;
                job.record
                    .details
                    .push(format!("not mutated {}:{description}", file.display()));
            }
        }
        for Mutation {
            line,
            span,
            replacement,
            description,
        } in changes
        {
            let mut changed = text.clone();
            changed.replace_range(span.start..span.end, &replacement);
            fs::write(&dest, changed).map_err(|e| e.to_string())?;
            let result = harness.build(links.iter());
            let mut outcomes = BTreeMap::new();
            for id in by_line.get(&line).ok_or("unowned mutation")? {
                let (job, score) = jobs.get_mut(*id).ok_or("invalid mutation owner")?;
                let outcome = if let Ok(bins) = &result {
                    let mut status = Status::Verified;
                    for link in rust_links(job.links) {
                        let observed = match outcomes.entry(link.clone()) {
                            std::collections::btree_map::Entry::Occupied(e) => *e.get(),
                            std::collections::btree_map::Entry::Vacant(e) => {
                                let (bin, name) = runner::resolve(&root, bins, link)
                                    .ok_or("test missing from mutated build")?;
                                *e.insert(runner::execute(bin, name, None, runner::Mode::Mutant)?)
                            }
                        };
                        status = status.max(observed);
                        if status == Status::Failed {
                            break;
                        }
                    }
                    Some(status)
                } else {
                    None
                };
                let verdict = score.observe(outcome);
                job.record
                    .details
                    .push(format!("{verdict} {}:{description}", file.display()));
            }
            fs::write(&dest, &text).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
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
        let (found, _) = sites(text, &(1..=9).filter(|n| *n != 7).collect())?;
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
            assert!(sites(&text, &BTreeSet::from([1]))?.0.is_empty());
            let (found, _) = sites(&text, &BTreeSet::from([2]))?;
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
        let (found, _) = sites(text, &BTreeSet::from([1]))?;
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
