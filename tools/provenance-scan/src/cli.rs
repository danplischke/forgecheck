//! The command line. Phase plan E0, 2.8.
//!
//! Exit codes: 0 pass, 1 findings, 2 usage or environment error.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use testkit::args::Args;
use testkit::json::{Member, Number, Value, Writer};

use crate::allow;
use crate::index::{Builder, Index, alias, extract, language};
use crate::scan::{Finding, SHARED, Scanner};

/// The commands, for the usage message.
///
/// `--reference`, `--background` and `--tree` may be given more than once
/// (step B1: the gate index holds MuPDF's `source/` and `include/`).
pub const USAGE: &str = "provenance-scan index --reference <dir> [--reference <dir>]... [--background <dir>]... --out target/<path>.idx [--format text|json]\n\
provenance-scan check (--index <idx> | --reference <dir> [--reference <dir>]... [--background <dir>]...) [--allow <file>] [--paths <path>...] [--format text|json]\n\
provenance-scan selfcheck --index <idx> --tree <dir> [--tree <dir>]... [--self-percent <n>] [--at-least <n>] [--format text|json]\n\
provenance-scan explain <file>:<line> (--index <idx> | --reference <dir> [--reference <dir>]... [--background <dir>]...) [--allow <file>] [--show-reference-path] [--format text|json]";

/// What a command produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The exit code: 0 pass, 1 findings, 2 usage or environment error.
    pub code: u8,
    /// What goes to standard output.
    pub stdout: String,
    /// What goes to standard error.
    pub stderr: String,
}

/// One line of what a command prints.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    /// A finding: `CODE file:line: text`.
    Finding {
        code: &'static str,
        file: String,
        line: u32,
        text: String,
    },
    /// A line of another kind; `indent` says that the text format sets
    /// it in by two spaces, below the finding it belongs to.
    Line { indent: bool, text: String },
}

/// What a command found, before it is formatted.
#[derive(Debug)]
struct Report {
    command: &'static str,
    code: u8,
    entries: Vec<Entry>,
}

impl Report {
    /// The text format: one line for each entry, in their order.
    fn text(&self) -> String {
        let mut out = String::new();
        for entry in &self.entries {
            match entry {
                Entry::Finding {
                    code,
                    file,
                    line,
                    text,
                } => out.push_str(&format!("{code} {file}:{line}: {text}\n")),
                Entry::Line { indent, text } => {
                    out.push_str(if *indent { "  " } else { "" });
                    out.push_str(text);
                    out.push('\n');
                }
            }
        }
        out
    }

    /// The report as one JSON object; its schema is
    /// `tools/provenance-scan/schema/output.schema.json`.
    fn json(&self) -> String {
        let text = |text: &str| Value::String(Cow::Owned(text.to_string()));
        let member = |name: &'static str, value| Member {
            name: Cow::Borrowed(name),
            // mutant-equivalent: the offset of a member is where a parser
            // found it in its input; `json::Writer` never reads it, so the
            // text written is the same whatever it is.
            offset: 0,
            value,
        };
        let (mut findings, mut lines) = (Vec::new(), Vec::new());
        for entry in &self.entries {
            match entry {
                Entry::Finding {
                    code,
                    file,
                    line: at,
                    text: message,
                } => findings.push(Value::Object(vec![
                    member("code", text(code)),
                    member("file", text(file)),
                    member("line", Value::Number(Number::Int(i64::from(*at)))),
                    member("text", text(message)),
                ])),
                Entry::Line { text: line, .. } => lines.push(text(line)),
            }
        }
        let value = Value::Object(vec![
            member("command", text(self.command)),
            member("findings", Value::Array(findings)),
            member("lines", Value::Array(lines)),
        ]);
        match Writer::new().write(&value) {
            Ok(mut out) => {
                out.push('\n');
                out
            }
            // Not reachable: no repeated name, no number beyond 2^53,
            // depth 3.
            Err(_) => String::from("{}\n"),
        }
    }
}

/// A line that is no finding and is not set in.
fn line(text: String) -> Entry {
    Entry::Line {
        indent: false,
        text,
    }
}

/// The directory of this tool's fixtures, which `check` leaves out
/// unless it is asked for: they hold what the scan must find.
pub const DEMOS: &str = "tools/provenance-scan/demos";

/// The allow-list that is read when `--allow` names no other.
pub const ALLOW: &str = "tools/provenance-scan/allow.tsv";

/// The directory of the requirement rows that an allow-list is keyed to.
const ROWS: &str = "spec-coverage";

/// The paths `check` scans when `--paths` names no others (plan 2.8).
const PATHS: [&str; 2] = ["crates", "tools"];

/// The most bytes of one source file.
pub const MAX_FILE_BYTES: u64 = 1 << 26;

/// The most bytes of an index file.
// mutant-equivalent: (`30` to `31`, not checkable in the run) only an
// index above 1 GiB tells the two apart, and the mutation run limits a
// test's files to 1 GiB (RLIMIT_FSIZE) and its memory to 896 MiB, so no
// test can write or read one; `an_index_may_hold_one_gib` pins the value.
const MAX_INDEX_BYTES: u64 = 1 << 30;

/// The most directories below one another.
const MAX_DEPTH: usize = 64;

fn wrong(text: impl std::fmt::Display) -> String {
    format!("{text}\n{USAGE}")
}

fn failed(error: &str) -> Outcome {
    Outcome {
        code: 2,
        stderr: format!("provenance-scan: {error}\n"),
        ..Outcome::default()
    }
}

/// Runs the command `arguments` (without the program name) in the
/// directory `cwd`. Only `index` writes a file: the one `--out` names.
pub fn run(arguments: &[String], cwd: &Path) -> Outcome {
    let mut args = Args::new(arguments.iter().cloned());
    let json = match args.value("--format") {
        Ok(None) => false,
        Ok(Some(format)) if format == "text" => false,
        Ok(Some(format)) if format == "json" => true,
        Ok(Some(format)) => return failed(&wrong(format!("no format `{format}`"))),
        Err(error) => return failed(&wrong(error)),
    };
    match command(args, cwd) {
        Ok(report) => Outcome {
            code: report.code,
            stdout: if json { report.json() } else { report.text() },
            stderr: String::new(),
        },
        Err(error) => failed(&error),
    }
}

/// The options of all commands.
struct Options {
    reference: Vec<String>,
    background: Vec<String>,
    out: Option<String>,
    index: Option<String>,
    allow: Option<String>,
    tree: Vec<String>,
    paths: Option<String>,
    percent: Option<String>,
    least: Option<String>,
    show: bool,
}

impl Options {
    /// The options that were given, by name.
    fn given(&self) -> [(&'static str, bool); 10] {
        [
            ("--reference", !self.reference.is_empty()),
            ("--background", !self.background.is_empty()),
            ("--out", self.out.is_some()),
            ("--index", self.index.is_some()),
            ("--allow", self.allow.is_some()),
            ("--tree", !self.tree.is_empty()),
            ("--paths", self.paths.is_some()),
            ("--self-percent", self.percent.is_some()),
            ("--at-least", self.least.is_some()),
            ("--show-reference-path", self.show),
        ]
    }
}

/// The options each command takes.
const TAKES: [(&str, &[&str]); 4] = [
    ("index", &["--reference", "--background", "--out"]),
    (
        "check",
        &[
            "--index",
            "--reference",
            "--background",
            "--allow",
            "--paths",
        ],
    ),
    (
        "selfcheck",
        &["--index", "--tree", "--self-percent", "--at-least"],
    ),
    (
        "explain",
        &[
            "--index",
            "--reference",
            "--background",
            "--allow",
            "--show-reference-path",
        ],
    ),
];

fn command(mut args: Args, cwd: &Path) -> Result<Report, String> {
    let options = Options {
        reference: args.values("--reference").map_err(wrong)?,
        background: args.values("--background").map_err(wrong)?,
        out: args.value("--out").map_err(wrong)?,
        index: args.value("--index").map_err(wrong)?,
        allow: args.value("--allow").map_err(wrong)?,
        tree: args.values("--tree").map_err(wrong)?,
        paths: args.value("--paths").map_err(wrong)?,
        percent: args.value("--self-percent").map_err(wrong)?,
        least: args.value("--at-least").map_err(wrong)?,
        show: args.flag("--show-reference-path").map_err(wrong)?,
    };
    let name = args
        .positional()
        .map_err(wrong)?
        .ok_or_else(|| wrong("no command"))?;
    let mut rest = Vec::new();
    while let Some(argument) = args.positional().map_err(wrong)? {
        rest.push(argument);
    }
    let takes = TAKES
        .iter()
        .find(|(command, _)| *command == name)
        .map(|(_, takes)| *takes)
        .ok_or_else(|| wrong(format!("`{name}` is no command")))?;
    if let Some((option, _)) = options
        .given()
        .iter()
        .find(|(option, given)| *given && !takes.contains(option))
    {
        return Err(wrong(format!("`{name}` does not take {option}")));
    }
    // What stands without an option: the place for `explain`, and the
    // second and later paths of `--paths a b`.
    let place = (name == "explain" && !rest.is_empty()).then(|| rest.remove(0));
    let mut paths: Vec<String> = options.paths.iter().cloned().collect();
    if !paths.is_empty() {
        paths.append(&mut rest);
    }
    if let Some(argument) = rest.first() {
        return Err(wrong(format!("unknown argument `{argument}`")));
    }
    for (option, trees) in [
        ("--reference", &options.reference),
        ("--background", &options.background),
        ("--tree", &options.tree),
    ] {
        let mut seen = BTreeSet::new();
        if let Some(twice) = trees
            .iter()
            .map(|dir| plain(dir))
            .find(|dir| !seen.insert(*dir))
        {
            return Err(wrong(format!("{option} names `{twice}` twice")));
        }
    }
    let needs = |option: &Option<String>, what: &str| -> Result<String, String> {
        option
            .clone()
            .ok_or_else(|| wrong(format!("`{name}` needs {what}")))
    };
    let needs_all = |trees: &[String], what: &str| -> Result<(), String> {
        if trees.is_empty() {
            return Err(wrong(format!("`{name}` needs {what}")));
        }
        Ok(())
    };
    match name.as_str() {
        "index" => {
            needs_all(&options.reference, "--reference")?;
            let out = needs(&options.out, "--out")?;
            index(cwd, &options.reference, &options.background, &out)
        }
        "selfcheck" => {
            let from = needs(&options.index, "--index")?;
            needs_all(&options.tree, "--tree")?;
            let percent = number(options.percent.as_deref(), "--self-percent", Some(100))?;
            let least = number(options.least.as_deref(), "--at-least", None)?;
            selfcheck(cwd, &from, &options.tree, percent, least)
        }
        _ => {
            if options.index.is_some() != options.reference.is_empty() {
                return Err(wrong("one of --index and --reference is needed"));
            }
            if !options.background.is_empty() && options.reference.is_empty() {
                return Err(wrong("--background goes with --reference"));
            }
            let place = match (name.as_str(), &place) {
                ("explain", None) => return Err(wrong("`explain` needs <file>:<line>")),
                ("explain", Some(place)) => {
                    let parsed = place
                        .rsplit_once(':')
                        .and_then(|(file, line)| Some((file, line.parse::<u32>().ok()?)));
                    Some(parsed.ok_or_else(|| {
                        wrong(format!("`explain` needs <file>:<line>, not `{place}`"))
                    })?)
                }
                _ => None,
            };
            let index = match &options.index {
                Some(from) => load(cwd, from)?,
                None => build(cwd, &options.reference, &options.background)?,
            };
            let allowed = allowed(cwd, options.allow.as_deref())?;
            let scanner = Scanner::new(&index, &allowed);
            match place {
                Some((file, line)) => explain(cwd, &scanner, &index, file, line, options.show),
                None => check(cwd, &scanner, &paths),
            }
        }
    }
}

/// The value of an option that takes a number of at most `most`.
fn number(value: Option<&str>, option: &str, most: Option<usize>) -> Result<Option<usize>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
    match value
        .parse::<usize>()
        .ok()
        .filter(|n| digits && most.is_none_or(|most| *n <= most))
    {
        Some(number) => Ok(Some(number)),
        None => {
            let kind = most.map_or(String::new(), |most| format!(" up to {most}"));
            Err(wrong(format!(
                "{option} takes a number{kind}, not `{value}`"
            )))
        }
    }
}

/// The path as it is written in output: without `./` in front and `/`
/// behind.
fn plain(path: &str) -> &str {
    let mut path = path;
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    let path = path.trim_end_matches('/');
    if path == "." { "" } else { path }
}

/// The source files at and below `at`, each with the name it has in
/// output, which begins with `shown`; in the order of their names. A link
/// is not followed. `skip` says which directories are left out.
fn walk(
    at: &Path,
    shown: &str,
    skip: &dyn Fn(&str, &str) -> bool,
    depth: usize,
    into: &mut Vec<(String, PathBuf)>,
) -> Result<(), String> {
    let fails = |error: std::io::Error| format!("{shown}: {error}");
    // The path that was given is taken as it is; what is found below it
    // is taken only if it is no link.
    let kind = if depth == 0 {
        std::fs::metadata(at)
    } else {
        std::fs::symlink_metadata(at)
    }
    .map_err(fails)?;
    if kind.is_file() {
        if language(shown).is_some() {
            into.push((shown.to_string(), at.to_path_buf()));
        }
        return Ok(());
    }
    if !kind.is_dir() {
        return Ok(());
    }
    if depth > MAX_DEPTH {
        return Err(format!(
            "{shown}: more than {MAX_DEPTH} directories below one another"
        ));
    }
    let mut names = Vec::new();
    for entry in std::fs::read_dir(at).map_err(fails)? {
        names.push(entry.map_err(fails)?.file_name());
    }
    names.sort();
    for name in names {
        let text = name.to_string_lossy();
        if text.contains(['\n', '\r']) {
            return Err(format!("{shown}: a name with a line break"));
        }
        let below = if shown.is_empty() {
            text.to_string()
        } else {
            format!("{shown}/{text}")
        };
        if !skip(&below, &text) {
            walk(&at.join(&name), &below, skip, depth + 1, into)?;
        }
    }
    Ok(())
}

/// The bytes `from` gives, if they are at most `most`; no more than one
/// byte above that is read.
fn bounded(from: impl Read, most: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    from.take(most.saturating_add(1)).read_to_end(&mut bytes)?;
    let within = u64::try_from(bytes.len()).unwrap_or(u64::MAX) <= most;
    Ok(within.then_some(bytes))
}

/// The text of the file `at`, of at most [`MAX_FILE_BYTES`] bytes; bytes
/// that are not UTF-8 are replaced.
fn text(at: &Path, shown: &str) -> Result<String, String> {
    let bytes = std::fs::File::open(at)
        .and_then(|file| bounded(file, MAX_FILE_BYTES))
        .map_err(|error| format!("{shown}: {error}"))?
        .ok_or_else(|| format!("{shown}: more than {MAX_FILE_BYTES} bytes"))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The source files of the tree `dir`, named from its root, with nothing
/// left out.
fn tree(cwd: &Path, dir: &str) -> Result<Vec<(String, PathBuf)>, String> {
    let mut files = Vec::new();
    let at = cwd.join(dir);
    if !std::fs::metadata(&at)
        .map_err(|error| format!("{dir}: {error}"))?
        .is_dir()
    {
        return Err(format!("{dir}: not a directory"));
    }
    walk(&at, "", &|_, _| false, 0, &mut files)
        .map_err(|error| format!("{dir}: {}", error.trim_start_matches(": ")))?;
    Ok(files)
}

/// The source files of the trees `dirs`. One tree alone names its files
/// from its root, as [`tree`] does; of several, each file's name begins
/// with its tree's path as given, so that no two files share a name.
fn trees(cwd: &Path, dirs: &[String]) -> Result<Vec<(String, PathBuf)>, String> {
    if let [dir] = dirs {
        return tree(cwd, dir);
    }
    let mut files = Vec::new();
    for dir in dirs {
        let shown = plain(dir);
        files.extend(
            tree(cwd, dir)?
                .into_iter()
                .map(|(name, at)| (format!("{shown}/{name}"), at)),
        );
    }
    Ok(files)
}

/// The index of the reference trees `references` and the background
/// trees.
fn build(cwd: &Path, references: &[String], backgrounds: &[String]) -> Result<Index, String> {
    let mut builder = Builder::default();
    let files = trees(cwd, references)?;
    if files.is_empty() {
        return Err(format!(
            "{}: no file of C or Rust in the reference tree",
            references.join(", ")
        ));
    }
    for (name, at) in &files {
        if let Some(lang) = language(name) {
            builder.reference(name, &text(at, name)?, lang);
        }
    }
    for (name, at) in &trees(cwd, backgrounds)? {
        if let Some(lang) = language(name) {
            builder.background(&text(at, name)?, lang);
        }
    }
    Ok(builder.finish())
}

/// The index that the file `from` holds.
fn load(cwd: &Path, from: &str) -> Result<Index, String> {
    let file = std::fs::File::open(cwd.join(from)).map_err(|error| format!("{from}: {error}"))?;
    index_from(file, MAX_INDEX_BYTES, from)
}

/// The index that `file` holds, of at most `most` bytes; `shown` names it
/// in errors.
fn index_from(file: impl Read, most: u64, shown: &str) -> Result<Index, String> {
    let bytes = bounded(file, most)
        .map_err(|error| format!("{shown}: {error}"))?
        .ok_or_else(|| format!("{shown}: more than {most} bytes"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{shown}: not UTF-8"))?;
    Index::read(&text).map_err(|error| format!("{shown}: {error}"))
}

/// The hashes of the allow-list: of the file `--allow` names, or of
/// [`ALLOW`] where that exists.
fn allowed(cwd: &Path, given: Option<&str>) -> Result<BTreeSet<u64>, String> {
    let name = match given {
        Some(name) => name,
        None if cwd.join(ALLOW).is_file() => ALLOW,
        None => return Ok(BTreeSet::new()),
    };
    let list = text(&cwd.join(name), name)?;
    // The requirement rows that exist: every table of `spec-coverage/`.
    let mut known = BTreeSet::new();
    let mut tables = Vec::new();
    if let Ok(entries) = std::fs::read_dir(cwd.join(ROWS)) {
        tables.extend(entries.filter_map(Result::ok).map(|entry| entry.path()));
    }
    for table in tables
        .iter()
        .filter(|table| table.extension().is_some_and(|e| e == "tsv"))
    {
        let rows = text(table, &table.to_string_lossy())?;
        known.extend(allow::requirement_ids(&rows));
    }
    allow::parse(&list, &known).map_err(|error| format!("{name}: {error}"))
}

/// `index`: writes the index of a reference tree.
fn index(
    cwd: &Path,
    references: &[String],
    backgrounds: &[String],
    out: &str,
) -> Result<Report, String> {
    // Plan 2.8: the index "lives under `target/`".
    let mut parts = Path::new(out).components();
    let below = parts.next() == Some(Component::Normal("target".as_ref()));
    let rest: Vec<Component<'_>> = parts.collect();
    if !below || rest.is_empty() || !rest.iter().all(|part| matches!(part, Component::Normal(_))) {
        return Err(format!("{out}: an index is written below `target/` only"));
    }
    let index = build(cwd, references, backgrounds)?;
    let at = cwd.join(out);
    let fails = |error: std::io::Error| format!("{out}: {error}");
    if let Some(parent) = at.parent() {
        std::fs::create_dir_all(parent).map_err(fails)?;
    }
    std::fs::write(&at, index.write()).map_err(fails)?;
    let prints: usize = index
        .functions
        .iter()
        .map(|function| function.prints.len())
        .sum();
    Ok(Report {
        command: "index",
        code: 0,
        entries: vec![line(format!(
            "provenance-scan index: {} files, {} functions, {prints} fingerprints, {} numeric windows, {} comment 5-grams, {} generic",
            index.files.len(),
            index.functions.len(),
            index.numbers.len(),
            index.shingles.len(),
            index.generic.len()
        ))],
    })
}

/// The findings in the file `at` of ours.
fn scanned(scanner: &Scanner<'_>, at: &Path, name: &str) -> Result<Vec<Finding>, String> {
    let Some(lang) = language(name) else {
        return Err(format!("{name}: neither C nor Rust by its name"));
    };
    Ok(scanner.scan(&text(at, name)?, lang))
}

/// `check`: scans the paths of ours.
fn check(cwd: &Path, scanner: &Scanner<'_>, paths: &[String]) -> Result<Report, String> {
    let defaults: Vec<String> = PATHS.iter().map(ToString::to_string).collect();
    let paths = if paths.is_empty() { &defaults } else { paths };
    let skip = |below: &str, name: &str| name == "target" || name == ".git" || below == DEMOS;
    let mut files = Vec::new();
    for path in paths {
        walk(&cwd.join(path), plain(path), &skip, 0, &mut files)?;
    }
    let mut entries = Vec::new();
    for (name, at) in &files {
        for finding in scanned(scanner, at, name)? {
            entries.push(Entry::Finding {
                code: finding.code,
                file: name.clone(),
                line: finding.line,
                text: finding.message,
            });
        }
    }
    let count = entries.len();
    entries.push(line(format!(
        "provenance-scan check: {} files, {count} findings",
        files.len()
    )));
    Ok(Report {
        command: "check",
        code: u8::from(count > 0),
        entries,
    })
}

/// `selfcheck`: the three counts of plan 6.11 (a) and (b) for the trees
/// `dirs`, named as [`trees`] names them, against the index `from`: the functions with at least
/// [`SHARED`] fingerprints, those of them that match the function of the
/// index with their own path and number, and the functions that match
/// any.
fn selfcheck(
    cwd: &Path,
    from: &str,
    dirs: &[String],
    percent: Option<usize>,
    least: Option<usize>,
) -> Result<Report, String> {
    let index = load(cwd, from)?;
    let none = BTreeSet::new();
    let scanner = Scanner::new(&index, &none);
    let (mut eligible, mut own, mut any) = (0usize, 0usize, 0usize);
    for (name, at) in trees(cwd, dirs)? {
        let Some(lang) = language(&name) else {
            continue;
        };
        let ours = extract(&text(&at, &name)?, lang);
        for (ordinal, function) in (1u32..).zip(&ours.functions) {
            let hashes: Vec<u64> = function.prints.iter().map(|print| print.0).collect();
            let candidates = scanner.candidates(&hashes);
            let itself = |function: u32| {
                let held = usize::try_from(function)
                    .ok()
                    .and_then(|at| index.functions.get(at));
                held.is_some_and(|held| {
                    let file = usize::try_from(held.file)
                        .ok()
                        .and_then(|at| index.files.get(at));
                    held.ordinal == ordinal && file == Some(&name)
                })
            };
            if scanner.counted(&hashes).len() >= SHARED {
                eligible += 1;
                own += usize::from(
                    candidates
                        .iter()
                        .any(|candidate| itself(candidate.function)),
                );
            }
            any += usize::from(!candidates.is_empty());
        }
    }
    // A share of nothing is no pass.
    let low = percent.is_some_and(|percent| eligible == 0 || own * 100 < percent * eligible);
    let few = least.is_some_and(|least| any < least);
    Ok(Report {
        command: "selfcheck",
        code: u8::from(low || few),
        entries: vec![line(format!("{eligible} {own} {any}"))],
    })
}

/// `explain`: the findings at one line of a file of ours, with the
/// places in the reference they point at. Plan 2.8: a place is named
/// "only as `ref:<8 hex digits of the path hash>:<function ordinal>`; the
/// path is printed only with the flag".
fn explain(
    cwd: &Path,
    scanner: &Scanner<'_>,
    index: &Index,
    file: &str,
    line: u32,
    show: bool,
) -> Result<Report, String> {
    let name = plain(file);
    let mut entries = Vec::new();
    for finding in scanned(scanner, &cwd.join(file), name)?
        .iter()
        .filter(|finding| finding.line == line)
    {
        entries.push(Entry::Finding {
            code: finding.code,
            file: name.to_string(),
            line,
            text: finding.message.clone(),
        });
        for reference in &finding.references {
            let path = usize::try_from(reference.file)
                .ok()
                .and_then(|at| index.files.get(at));
            let path = path.map_or("", String::as_str);
            let mut text = alias(path);
            if let Some(ordinal) = reference.ordinal {
                text.push_str(&format!(":{ordinal}"));
            }
            if show {
                text.push_str(&format!(" = {path}:{}", reference.line));
            }
            text.push_str(&format!(": {}", reference.note));
            entries.push(Entry::Line { indent: true, text });
        }
    }
    if entries.is_empty() {
        return Err(format!("no finding at {name}:{line}"));
    }
    Ok(Report {
        command: "explain",
        code: 0,
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: none - CLAUDE.md, rule 9: "respect the limits"; the limit of
    // a file is a number of bytes, and a file of exactly that many passes.
    #[test]
    fn bytes_above_the_limit_are_refused() {
        let five: &[u8] = b"12345";
        assert_eq!(bounded(five, 5).unwrap(), Some(five.to_vec()));
        assert_eq!(bounded(five, 6).unwrap(), Some(five.to_vec()));
        assert_eq!(bounded(five, 4).unwrap(), None);
        assert_eq!(bounded(five, 0).unwrap(), None);
        assert_eq!(bounded(&five[..0], 0).unwrap(), Some(Vec::new()));
        assert_eq!(bounded(five, u64::MAX).unwrap(), Some(five.to_vec()));
        assert_eq!(MAX_FILE_BYTES, 64 * 1024 * 1024);
        assert_eq!(MAX_DEPTH, 64);
    }

    // spec: none - phase plan E0, 2.8: "a file above 64 MiB ... is
    // refused". /dev/zero never ends, so it is above every limit; the
    // message names the limit, 2^26 = 67,108,864 bytes.
    #[cfg(unix)]
    #[test]
    fn a_source_file_above_64_mib_is_refused() {
        assert_eq!(
            text(Path::new("/dev/zero"), "zero"),
            Err("zero: more than 67108864 bytes".to_string())
        );
    }

    // spec: none - phase plan E0, 2.8: "a file above 64 MiB ... is
    // refused". A file of 2^26 + 1 bytes, one byte above the limit, is
    // refused, though it would fit under any greater limit.
    #[test]
    fn a_source_file_one_byte_above_64_mib_is_refused() {
        let at = std::env::temp_dir().join(format!("provenance-scan-big-{}.c", std::process::id()));
        std::fs::File::create(&at)
            .unwrap()
            .set_len((1 << 26) + 1)
            .unwrap();
        // The length, not the text: a failure prints no 64 MiB of zeros.
        let read = text(&at, "big").map(|text| text.len());
        std::fs::remove_file(&at).unwrap();
        assert_eq!(read, Err("big: more than 67108864 bytes".to_string()));
    }

    // spec: none - CLAUDE.md, rule 9, and the limit of this tool (phase
    // plan E0, 2.8): 64 directories below the given one are walked, a 65th
    // is refused. The same case as the integration test
    // `a_tree_deeper_than_the_limit_is_refused`, cheap enough to run for
    // every mutant of `walk`.
    #[test]
    fn a_tree_is_walked_to_64_directories_below_its_root_and_no_further() {
        let root =
            std::env::temp_dir().join(format!("provenance-scan-deep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut at = root.join("t");
        for _ in 0..64 {
            at.push("d");
        }
        std::fs::create_dir_all(&at).unwrap();
        std::fs::write(at.join("a.rs"), b"").unwrap();
        let found = tree(&root, "t").map(|files| {
            files
                .into_iter()
                .map(|(shown, _)| shown)
                .collect::<Vec<_>>()
        });
        std::fs::create_dir_all(at.join("d")).unwrap();
        let deeper = tree(&root, "t");
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, Ok(vec![format!("{}a.rs", "d/".repeat(64))]));
        assert_eq!(
            deeper.err(),
            Some(format!(
                "t: {}: more than 64 directories below one another",
                vec!["d"; 65].join("/")
            ))
        );
    }

    // spec: none - phase plan E0, 2.8: the allow-list is the file
    // `--allow` names, else `tools/provenance-scan/allow.tsv` where it
    // exists, else none. Its one row names the requirement row A:1 of a
    // table in `spec-coverage/`.
    #[test]
    fn the_default_allow_list_is_read_where_it_exists() {
        let root =
            std::env::temp_dir().join(format!("provenance-scan-allow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(allowed(&root, None), Ok(BTreeSet::new()));
        let list = root.join(ALLOW);
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        std::fs::create_dir_all(root.join(ROWS)).unwrap();
        std::fs::write(&list, "hash\trequirement\tnote\n00000000000000ff\tA:1\tn\n").unwrap();
        std::fs::write(root.join(ROWS).join("a.tsv"), "id\tloc\nA:1\tp1\n").unwrap();
        let found = allowed(&root, None);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, Ok(BTreeSet::from([0xff])));
    }

    // spec: none - phase plan E0, 2.8: "a file above 64 MiB or an index
    // above 1 GiB is refused".
    #[test]
    fn an_index_may_hold_one_gib() {
        assert_eq!(MAX_INDEX_BYTES, 1024 * 1024 * 1024);
    }

    // spec: none - phase plan E0, 2.8: "an index above 1 GiB is refused".
    // An index one byte over the limit is refused as a whole, never cut
    // to the limit and read in part; one of exactly the limit is read.
    #[test]
    fn an_index_over_the_limit_is_refused_not_cut() {
        let mut builder = Builder::default();
        builder.reference(
            "a.c",
            "int f(int a) { return a + 1; }\n",
            language("a.c").unwrap(),
        );
        let full = builder.finish().write();
        let most = u64::try_from(full.len()).unwrap();
        assert!(index_from(full.as_bytes(), most, "i").is_ok());
        assert_eq!(
            index_from(full.as_bytes(), most - 1, "i").err(),
            Some(format!("i: more than {} bytes", most - 1))
        );
    }

    // spec: none - the promise at `bounded`: "no more than one byte above
    // that is read". Of seven bytes with a limit of four, five are taken
    // and two are left.
    #[test]
    fn bounded_reads_one_byte_past_the_limit_and_no_more() {
        let mut source: &[u8] = b"1234567";
        assert_eq!(bounded(&mut source, 4).unwrap(), None);
        assert_eq!(source, b"67");
    }

    // spec: none - the form of a path in output, stated at `plain`.
    #[test]
    fn a_path_is_shown_without_dot_and_slash() {
        let cases = [
            ("a/b", "a/b"),
            ("./a", "a"),
            ("././a/", "a"),
            ("a//", "a"),
            (".", ""),
            ("./", ""),
            (".a", ".a"),
            ("a/./b", "a/./b"),
        ];
        for (given, shown) in cases {
            assert_eq!(plain(given), shown, "{given}");
        }
    }

    // spec: none - CLAUDE.md, rule 9, and the limit of this tool (phase
    // plan E0, 2.8): `check` walks each path it is given from level 0, so
    // 64 directories below it are walked and a 65th is refused. The same
    // case as the integration test `a_tree_deeper_than_the_limit_is_refused`,
    // cheap enough to run for every mutant of `check`.
    #[test]
    fn check_walks_64_directories_below_a_path_and_no_further() {
        let root =
            std::env::temp_dir().join(format!("provenance-scan-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut at = root.join("t");
        for _ in 0..64 {
            at.push("d");
        }
        std::fs::create_dir_all(&at).unwrap();
        std::fs::write(at.join("a.rs"), b"").unwrap();
        let index = Index::default();
        let none = BTreeSet::new();
        let scanner = Scanner::new(&index, &none);
        let paths = ["t".to_string()];
        let walked = check(&root, &scanner, &paths).map(|_| ());
        std::fs::create_dir_all(at.join("d")).unwrap();
        let deeper = check(&root, &scanner, &paths).map(|_| ());
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(walked, Ok(()));
        assert_eq!(
            deeper,
            Err(format!(
                "t/{}: more than 64 directories below one another",
                vec!["d"; 65].join("/")
            ))
        );
    }

    // spec: none - phase plan E0, 2.8: the reference files of an index are
    // "sorted" (`Index::files`), whatever order the file system lists them
    // in. 26 names, written from z to a, which neither APFS nor ext4 lists
    // in that order by chance.
    #[test]
    fn a_tree_is_walked_in_the_order_of_its_names() {
        let root =
            std::env::temp_dir().join(format!("provenance-scan-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let at = root.join("t");
        std::fs::create_dir_all(&at).unwrap();
        let names: Vec<String> = (b'a'..=b'z').map(|c| format!("{}.rs", c as char)).collect();
        for name in names.iter().rev() {
            std::fs::write(at.join(name), b"").unwrap();
        }
        let found = tree(&root, "t").map(|files| {
            files
                .into_iter()
                .map(|(shown, _)| shown)
                .collect::<Vec<_>>()
        });
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, Ok(names));
    }
}
