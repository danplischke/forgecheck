//! `cargo xtask fuzz`: the fuzz targets of the workspace, what links them
//! and what a run of one found. Phase plan E0, 2.10, 4.7 and 6.9.
//!
//! This module decides; `run.rs` reads the tree, builds and starts the
//! programs.
//!
//! - **`FZ001`**: a file under a crate's `fuzz/` directory that is no
//!   target with a `[[bin]]` entry in `tools/fuzz/Cargo.toml` and no input
//!   of such a target, or an entry without its file.
//! - **`FZ002`**: a file under `fuzz/regressions/` that the corpus manifest
//!   does not list with its hash, or that no test of the fast tier replays.
//! - **`FZ003`** to **`FZ005`**: what a run found: an input that makes the
//!   target panic or die, one that takes longer than the time limit, one
//!   that takes more memory than the limits allow.
//! - **`TC002`**: the compiler or the libFuzzer runtime archive is not the
//!   pair `tools/fuzz/runtime-pins.tsv` records for the platform.

use crate::error::{Finding, XtaskError};
use crate::pin::StablePin;
use crate::process::{Facts, environment, finding};
use crate::toml::{self, Table};
use std::collections::{BTreeMap, BTreeSet};
use testkit::tsv;

/// The manifest of the package that holds one `[[bin]]` per target.
pub const MANIFEST_FILE: &str = "tools/fuzz/Cargo.toml";
/// The test of the fast tier that replays every target's committed inputs.
pub const REPLAY_FILE: &str = "tools/fuzz/tests/replay.rs";
/// The corpus manifest (phase plan E0, 6.12).
pub const CORPUS_FILE: &str = crate::process::MANIFEST_FILE;

/// A fuzz target: a file `<crate>/fuzz/<name>.rs` with its `[[bin]]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzTarget {
    /// The target's name: the file's stem and the program's name.
    pub name: String,
    /// The file, relative to the root of the tree.
    pub file: String,
}

/// What `fuzz --list` prints and finds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    /// The targets that have a file and an entry, sorted by name.
    pub targets: Vec<FuzzTarget>,
    /// The compiler flags of a fuzz build, from `[package.metadata.fuzz]`.
    pub flags: Vec<String>,
    /// `FZ001` and `FZ002`.
    pub findings: Vec<Finding>,
}

/// Reads the targets from `facts` and judges them.
///
/// # Errors
///
/// An environment error when the manifest of the fuzz package is there and
/// cannot be read as TOML: a gate that cannot read its data has not run.
pub fn list(facts: &Facts) -> Result<Listing, XtaskError> {
    let manifest = match facts.text(MANIFEST_FILE) {
        Some(text) => {
            Some(toml::parse(text).map_err(|e| environment(format!("{MANIFEST_FILE}: {e}")))?)
        }
        None => None,
    };
    let (entries, flags) = match &manifest {
        Some(manifest) => (entries(manifest)?, flags(manifest)?),
        None => (Vec::new(), Vec::new()),
    };
    let replayed = manifest.as_ref().is_some_and(lists_the_replay_test);

    // The file each entry names.
    let mut by_file: BTreeSet<String> = BTreeSet::new();
    let mut findings = Vec::new();
    for entry in &entries {
        let file = resolve(&entry.path);
        let place = format!("{MANIFEST_FILE}:{}", entry.line);
        let shown = file.as_deref().unwrap_or(&entry.path);
        let target = file
            .as_deref()
            .filter(|file| facts.files.contains_key(*file))
            .and_then(target_of);
        match target {
            Some(name) if name == entry.name => {
                by_file.insert(file.unwrap_or_default());
            }
            Some(name) => findings.push(finding(
                "FZ001",
                place,
                format!(
                    "the `[[bin]]` entry `{}` names the file of the target `{name}` \
                     ({shown}); a target's program carries its name",
                    entry.name,
                ),
            )),
            None => findings.push(finding(
                "FZ001",
                place,
                format!(
                    "the `[[bin]]` entry `{}` names {shown}, which is not a fuzz target (a \
                     file <crate>/fuzz/<target>.rs)",
                    entry.name,
                ),
            )),
        }
    }

    let corpus = corpus_entries(facts);
    let replay = facts.text(REPLAY_FILE).unwrap_or_default();
    let mut targets = Vec::new();
    for (path, bytes) in &facts.files {
        let Some((dir, rest)) = under_fuzz(path) else {
            continue;
        };
        let place = format!("{path}:1");
        if let Some(name) = target_of(path) {
            if by_file.contains(path) {
                targets.push(FuzzTarget {
                    name: name.to_string(),
                    file: path.clone(),
                });
            } else {
                findings.push(finding(
                    "FZ001",
                    place,
                    format!("the fuzz target `{name}` has no `[[bin]]` entry in {MANIFEST_FILE}"),
                ));
            }
            continue;
        }
        let input = input_of(rest)
            .filter(|(_, target)| facts.files.contains_key(&format!("{dir}/fuzz/{target}.rs")));
        let Some((regression, target)) = input else {
            findings.push(finding(
                "FZ001",
                place,
                "is neither a fuzz target (fuzz/<target>.rs) nor an input of a target of this \
                 crate (fuzz/corpus/<target>/<file>, fuzz/regressions/<target>/<file>)",
            ));
            continue;
        };
        if !regression {
            continue;
        }
        match corpus.get(path.as_str()) {
            None => findings.push(finding(
                "FZ002",
                place.clone(),
                format!("has no entry in {CORPUS_FILE}; a file that crashed goes into the corpus"),
            )),
            Some((line, recorded)) => {
                let hash = crate::tree::text_hash(bytes)?;
                if hash != *recorded {
                    findings.push(finding(
                        "FZ002",
                        place.clone(),
                        format!(
                            "{CORPUS_FILE}:{line} records the SHA-256 {recorded} and the file \
                             has {hash}"
                        ),
                    ));
                }
            }
        }
        let variable = format!("CARGO_BIN_EXE_{target}");
        let unreplayed = if !replayed {
            Some(format!(
                "{MANIFEST_FILE} lists no `[[test]]` named `replay`"
            ))
        } else if !names_word(replay, &variable) {
            Some(format!("{REPLAY_FILE} does not name {variable}"))
        } else {
            None
        };
        if let Some(why) = unreplayed {
            findings.push(finding(
                "FZ002",
                place,
                format!("is not replayed by a test of the fast tier: {why}"),
            ));
        }
    }
    targets.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Listing {
        targets,
        flags,
        findings,
    })
}

/// The file that pins the libFuzzer runtime of each platform.
pub const PINS_FILE: &str = "tools/fuzz/runtime-pins.tsv";
/// The header line of [`PINS_FILE`].
pub const PINS_HEADER: &str = "target\trustc\tllvm\truntime\tarchive\tsha256\tlink\tdemo-runs";

/// One row of [`PINS_FILE`]: a compiler and a libFuzzer runtime that were
/// shown to work together on a platform (phase plan E0, 6.9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePin {
    /// The line of the row.
    pub line: usize,
    /// The target triple the row is for.
    pub target: String,
    /// The release of the compiler.
    pub rustc: String,
    /// The compiler's LLVM version.
    pub llvm: String,
    /// The package the runtime comes from, with its version.
    pub runtime: String,
    /// The absolute path of the runtime archive.
    pub archive: String,
    /// The SHA-256 of the archive file.
    pub sha256: String,
    /// The libraries the archive needs, separated by commas: the C++
    /// library (`c++` or `stdc++`) and, where the linker does not find them
    /// after the archive by itself, `m`, `gcc` and `c`.
    pub link: String,
    /// The `-runs` of the three fuzz demos with this pair and `-seed=1`.
    pub demo_runs: u64,
}

/// Reads [`PINS_FILE`].
///
/// # Errors
///
/// The first line that is not a row of the table, with its number.
pub fn parse_pins(text: &str) -> Result<Vec<RuntimePin>, String> {
    let rows = tsv::rows_strict(text, 8).map_err(|e| {
        if e.line == 1 {
            header_error()
        } else {
            e.to_string()
        }
    })?;
    let mut rows = rows.into_iter();
    if rows
        .next()
        .map(|header| header.fields.join("\t"))
        .as_deref()
        != Some(PINS_HEADER)
    {
        return Err(header_error());
    }
    let mut pins: Vec<RuntimePin> = Vec::new();
    for row in rows {
        let error = |text: String| Err(format!("line {}: {text}", row.line));
        let [
            target,
            rustc,
            llvm,
            runtime,
            archive,
            sha256,
            link,
            demo_runs,
        ] = row.fields.as_slice()
        else {
            return error(format!("{} fields, expected 8", row.fields.len()));
        };
        for (value, name) in [
            (target, "target"),
            (rustc, "rustc release"),
            (llvm, "LLVM version"),
            (runtime, "runtime"),
        ] {
            if value.is_empty() {
                return error(format!("the {name} is empty"));
            }
        }
        if !archive.starts_with('/') {
            return error(format!(
                "the archive must be an absolute path, not {archive:?}"
            ));
        }
        if sha256.len() != 64
            || !sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return error("the SHA-256 must be 64 hexadecimal digits in lower case".to_string());
        }
        if !link
            .split(',')
            .all(|name| matches!(name, "c++" | "stdc++" | "m" | "gcc" | "c"))
        {
            return error(format!(
                "the libraries to link are `c++`, `stdc++`, `m`, `gcc` and `c`, separated by commas, \
                 not {link:?}"
            ));
        }
        let Some(runs) = demo_runs.parse::<u64>().ok().filter(|runs| *runs > 0) else {
            return error(format!(
                "the demo runs must be a number from 1 on, not {demo_runs:?}"
            ));
        };
        if pin_for(&pins, target).is_some() {
            return error(format!("second row for {target}"));
        }
        pins.push(RuntimePin {
            line: row.line,
            target: (*target).to_string(),
            rustc: (*rustc).to_string(),
            llvm: (*llvm).to_string(),
            runtime: (*runtime).to_string(),
            archive: (*archive).to_string(),
            sha256: (*sha256).to_string(),
            link: (*link).to_string(),
            demo_runs: runs,
        });
    }
    Ok(pins)
}

fn header_error() -> String {
    format!("line 1: the header must be {PINS_HEADER:?}")
}

/// The row for the target `triple`.
pub fn pin_for<'a>(pins: &'a [RuntimePin], triple: &str) -> Option<&'a RuntimePin> {
    pins.iter().find(|pin| pin.target == triple)
}

/// Compares the pinned compiler (`stable`, the row of `toolchains.tsv`) and
/// the hash of the installed archive with the pinned pair (`TC002`). That
/// the compiler that runs is the pinned one is `TC001`'s to say: one cause,
/// one finding.
pub fn compare_runtime(pin: &RuntimePin, stable: &StablePin, archive_hash: &str) -> Vec<Finding> {
    let again = "the three fuzz demos are run again and the new pair is recorded";
    let place = format!("{PINS_FILE}:{}", pin.line);
    let mut findings = Vec::new();
    if stable.channel != pin.rustc || stable.llvm != pin.llvm {
        findings.push(finding(
            "TC002",
            place.clone(),
            format!(
                "the runtime {} is pinned with rustc {} (LLVM {}) but \
                 tools/xtask/toolchains.tsv:{} pins rustc {} (LLVM {}); after a change of the \
                 compiler {again}",
                pin.runtime, pin.rustc, pin.llvm, stable.line, stable.channel, stable.llvm
            ),
        ));
    }
    if archive_hash != pin.sha256 {
        findings.push(finding(
            "TC002",
            place,
            format!(
                "the runtime archive {} has the SHA-256 {archive_hash}, the pinned one is {}; \
                 after a change of the runtime {again}",
                pin.archive, pin.sha256
            ),
        ));
    }
    findings
}

/// How long a run goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Budget {
    /// A number of executions, from the committed corpus with `-seed=1`.
    Runs(u64),
    /// A number of seconds.
    Seconds(u64),
}

/// The executions of a run of the commit tier (phase plan E0, 4.7).
pub const COMMIT_RUNS: u64 = 10_000;
/// `-timeout`: the seconds one input may take.
pub const TIMEOUT_SECONDS: u64 = 2;
/// `-rss_limit_mb`: the resident memory a run may reach: the 1024 MiB of
/// live heap that `testrt::TestAlloc` admits plus 1.5 times the largest
/// overhead measured over a nightly run of every target (30 MiB peak
/// resident memory in step A19b, all of it counted as overhead), rounded
/// up: 1024 + 45 = 1069 (phase plan E0, 6.9).
pub const RSS_LIMIT_MB: u64 = 1069;

/// The value of `CARGO_ENCODED_RUSTFLAGS` for a fuzz build: the flags of
/// the manifest, then the runtime archive and its C++ library.
pub fn encoded_rustflags(flags: &[String], pin: &RuntimePin) -> String {
    let mut all: Vec<String> = flags.to_vec();
    all.push(format!("-Clink-arg={}", pin.archive));
    all.extend(
        pin.link
            .split(',')
            .map(|name| format!("-Clink-arg=-l{name}")),
    );
    all.join("\u{1f}")
}

/// The arguments of the `cargo` that builds the target `name` for `triple`.
pub fn build_arguments(names: &[&str], triple: &str) -> Vec<String> {
    let head = ["build", "--locked", "--offline", "--release", "-p", "fuzz"];
    head.into_iter()
        .chain(["--features", "libfuzzer"])
        .chain(names.iter().flat_map(|name| ["--bin", name]))
        .chain(["--target", triple])
        .map(str::to_string)
        .collect()
}

/// The demos of phase plan E0, 4.9: `xtask demo` runs them, and they fail
/// by design, so `fuzz --all` leaves them out.
pub const DEMOS: [&str; 3] = ["demo_alloc", "demo_crash", "demo_hang"];

/// The targets `fuzz --all` runs: every listed one but the demos.
#[must_use]
pub fn side_by_side(targets: &[FuzzTarget]) -> Vec<&FuzzTarget> {
    targets
        .iter()
        .filter(|target| !DEMOS.contains(&target.name.as_str()))
        .collect()
}

/// How many targets run at once on a machine with `cores` cores: at most
/// five, which at [`RSS_LIMIT_MB`] each stays well inside the container's
/// 12 GiB, at most half the cores, and at least one (phase plan E0, 6.9).
#[must_use]
pub fn at_once(cores: usize) -> usize {
    (cores / 2).clamp(1, 5)
}

/// The arguments that replay one input alone under the limits of a run.
#[must_use]
pub fn replay_arguments(input: &str) -> Vec<String> {
    vec![
        format!("-timeout={TIMEOUT_SECONDS}"),
        format!("-rss_limit_mb={RSS_LIMIT_MB}"),
        input.to_string(),
    ]
}

/// Where `fuzz --keep` copies the input `file_name` of `target`: the
/// target's regressions, `<crate dir>/fuzz/regressions/<target>/` (phase
/// plan E0, 2.10). None for a name that is not one plain path component.
#[must_use]
pub fn regression_path(target: &FuzzTarget, file_name: &str) -> Option<String> {
    let plain = !matches!(file_name, "" | "." | "..")
        && !file_name
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control());
    let dir = target.file.rsplit_once('/')?.0;
    plain.then(|| format!("{dir}/regressions/{}/{file_name}", target.name))
}

/// The corpus manifest line of a kept crash: our own file, in the set
/// `reduced` (docs/plan.md, section 6: "the reduced cases from every
/// bug") and in the fast subset, with what its replay found as the note.
#[must_use]
pub fn kept_line(
    path: &str,
    sha256: &str,
    bytes: usize,
    target: &FuzzTarget,
    rule: &str,
) -> String {
    format!(
        "{path}\t{sha256}\t{bytes}\trepo:{}\tApache-2.0\treduced\tyes\t-\tfuzz --keep: {rule} of {}\n",
        target.file, target.name
    )
}

/// The manifest with `line` in the order of the paths after the header;
/// none when the line is there already.
///
/// # Errors
///
/// A manifest without a header or a final line feed, or one that lists
/// the line's path with another line.
pub fn insert_line(manifest: &str, line: &str) -> Result<Option<String>, String> {
    if manifest.is_empty() {
        return Err("the manifest has no header".to_string());
    }
    if !manifest.ends_with('\n') {
        return Err("the manifest does not end with a line feed".to_string());
    }
    let path = line.split('\t').next().unwrap_or_default();
    let mut at = manifest.find('\n').map_or(manifest.len(), |end| end + 1);
    for (index, existing) in manifest.split_inclusive('\n').enumerate().skip(1) {
        let listed = existing.split('\t').next().unwrap_or_default();
        if listed == path {
            return if existing == line {
                Ok(None)
            } else {
                Err(format!("line {} lists {path} with another line", index + 1))
            };
        }
        // mutant-equivalent: (`>` to `>=`) an equal path returned above.
        if listed > path {
            break;
        }
        at += existing.len();
    }
    let (before, after) = manifest.split_at(at);
    Ok(Some(format!("{before}{line}{after}")))
}

/// Whether the log of a lone replay reports the timeout again.
#[must_use]
pub fn timeout_recurs(log: &str) -> bool {
    log.contains("libFuzzer: timeout")
}

/// The arguments of the target's program: the budget, the limits, the
/// final statistics (for the peak resident memory), where a
/// reproducer is written (`artifacts`, a prefix), and the directories: the
/// one new inputs are written to first, then the committed corpus if the
/// target has one.
pub fn run_arguments(
    budget: Budget,
    artifacts: &str,
    scratch: &str,
    corpus: Option<&str>,
) -> Vec<String> {
    let mut arguments = match budget {
        Budget::Runs(runs) => vec!["-seed=1".to_string(), format!("-runs={runs}")],
        Budget::Seconds(seconds) => vec![format!("-max_total_time={seconds}")],
    };
    arguments.push(format!("-timeout={TIMEOUT_SECONDS}"));
    arguments.push(format!("-rss_limit_mb={RSS_LIMIT_MB}"));
    arguments.push("-print_final_stats=1".to_string());
    arguments.push(format!("-artifact_prefix={artifacts}"));
    arguments.push(scratch.to_string());
    arguments.extend(corpus.map(str::to_string));
    arguments
}

/// What a run that found nothing did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clean {
    /// The executions libFuzzer reports.
    pub runs: u64,
    /// The seconds libFuzzer reports for them.
    pub seconds: u64,
    /// The coverage counters libFuzzer found in the program.
    pub counters: u64,
    /// The peak resident memory of the final statistics, in MiB.
    pub peak_rss_mb: Option<u64>,
}

/// Judges the run of the target `name` that ended with `code` (none for a
/// signal) and wrote `log` to standard error.
///
/// # Errors
///
/// `FZ003`, `FZ004` or `FZ005` with the reproducer as the place; an
/// environment error for a run that says neither that it finished nor what
/// it found, or whose program has no coverage counters.
pub fn judge(name: &str, code: Option<i32>, log: &str) -> Result<Clean, XtaskError> {
    let ended = match code {
        Some(code) => format!("exit code {code}"),
        None => "a signal".to_string(),
    };
    // What the run found, most specific first: the allocator's abort and a
    // panic both reach libFuzzer as a deadly signal.
    let allocator = log
        .lines()
        .find(|line| line.starts_with("testrt: allocation limit"));
    let resident = log.lines().find_map(|line| {
        let at = line.find("libFuzzer: out-of-memory")?;
        line.get(at..)
    });
    let found = if let Some(reason) = allocator.or(resident) {
        Some((
            "FZ005",
            format!("takes more memory than the limits allow on this input ({reason}; {ended})"),
        ))
    } else if log.contains("libFuzzer: timeout") {
        Some((
            "FZ004",
            format!(
                "takes longer than {TIMEOUT_SECONDS} s on this input (libFuzzer: timeout; {ended})"
            ),
        ))
    } else if log.contains("libFuzzer: deadly signal") {
        Some((
            "FZ003",
            format!("panics or dies on this input (libFuzzer: deadly signal; {ended})"),
        ))
    } else {
        None
    };
    if let Some((rule, what)) = found {
        let text = format!("the fuzz target {name} {what}");
        let reproducer = log.lines().find_map(|line| {
            line.split_once("Test unit written to ")
                .map(|(_, path)| path)
        });
        return Err(XtaskError::Findings(vec![match reproducer {
            Some(path) => finding(rule, format!("{path}:1"), text),
            None => finding(
                rule,
                format!("{name}:1"),
                format!("{text}; libFuzzer named no reproducer"),
            ),
        }]));
    }
    let done = log.lines().find_map(|line| {
        let (runs, rest) = line.strip_prefix("Done ")?.split_once(" runs in ")?;
        let seconds = rest.strip_suffix(" second(s)")?;
        Some((runs.parse::<u64>().ok()?, seconds.parse::<u64>().ok()?))
    });
    let (Some(0), Some((runs, seconds))) = (code, done) else {
        return Err(environment(format!(
            "the fuzz run of {name} ended with {ended} and reported neither a finding nor its \
             executions; its last line: {}",
            log.lines()
                .rfind(|line| !line.is_empty())
                .unwrap_or_default()
        )));
    };
    let counters = log
        .lines()
        .find_map(|line| {
            let (before, _) = line.split_once(" inline 8-bit counters)")?;
            before.rsplit_once('(')?.1.parse::<u64>().ok()
        })
        .unwrap_or(0);
    if counters == 0 {
        return Err(environment(format!(
            "the fuzz run of {name}: libFuzzer reports no coverage counters; the compiler and \
             the runtime do not match (phase plan E0, 6.9)"
        )));
    }
    let peak_rss_mb = log.lines().find_map(|line| {
        line.strip_prefix("stat::peak_rss_mb:")?
            .trim()
            .parse::<u64>()
            .ok()
    });
    Ok(Clean {
        runs,
        seconds,
        counters,
        peak_rss_mb,
    })
}

/// One `[[bin]]` entry of the fuzz package.
struct BinEntry {
    name: String,
    path: String,
    /// The line of the entry's `name`.
    line: usize,
}

fn entries(manifest: &Table) -> Result<Vec<BinEntry>, XtaskError> {
    let bins = manifest
        .get("bin")
        .and_then(toml::Value::as_array)
        .unwrap_or_default();
    let mut entries = Vec::new();
    for bin in bins {
        let table = bin.as_table();
        let name = table.and_then(|table| table.entry("name"));
        let text = |key: &str| table.and_then(|table| table.get(key)?.as_str());
        match (name, text("name"), text("path")) {
            (Some(entry), Some(name), Some(path)) => entries.push(BinEntry {
                name: name.to_string(),
                path: path.to_string(),
                line: entry.line,
            }),
            _ => {
                return Err(environment(format!(
                    "{MANIFEST_FILE}: line {}: a `[[bin]]` entry needs `name` and `path`, both \
                     strings",
                    table.map_or(0, |table| table.line)
                )));
            }
        }
    }
    Ok(entries)
}

/// `rustflags` of `[package.metadata.fuzz]`; none when the key is absent.
fn flags(manifest: &Table) -> Result<Vec<String>, XtaskError> {
    let entry = manifest
        .table("package")
        .and_then(|package| package.table("metadata")?.table("fuzz")?.entry("rustflags"));
    let Some(entry) = entry else {
        return Ok(Vec::new());
    };
    let flags: Option<Vec<String>> = entry.value.as_array().and_then(|values| {
        values
            .iter()
            .map(|value| value.as_str().map(str::to_string))
            .collect()
    });
    flags.ok_or_else(|| {
        environment(format!(
            "{MANIFEST_FILE}: line {}: `rustflags` of `[package.metadata.fuzz]` must be an \
             array of strings",
            entry.line
        ))
    })
}

/// Whether cargo runs `tests/replay.rs`: the package sets `autotests =
/// false`, so only a `[[test]]` entry makes it a test.
fn lists_the_replay_test(manifest: &Table) -> bool {
    manifest
        .get("test")
        .and_then(toml::Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(toml::Value::as_table)
        .any(|test| test.get("name").and_then(toml::Value::as_str) == Some("replay"))
}

/// The path of a `[[bin]]` entry, which is relative to the fuzz package,
/// as a path relative to the root of the tree; none for a path that is
/// absolute or leaves the tree.
fn resolve(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = MANIFEST_FILE.split('/').collect();
    parts.pop();
    for part in path.split('/') {
        match part {
            "" => return None,
            "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    Some(parts.join("/"))
}

/// The crate directory of a path below a crate's `fuzz/` directory, and
/// the path below that directory.
fn under_fuzz(path: &str) -> Option<(&str, &str)> {
    let mut parts = path.splitn(4, '/');
    let (top, name, fuzz, rest) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    if !matches!(top, "crates" | "tools") || fuzz != "fuzz" {
        return None;
    }
    Some((path.get(..top.len() + 1 + name.len())?, rest))
}

/// The name of the target the file `path` is.
fn target_of(path: &str) -> Option<&str> {
    let (_, rest) = under_fuzz(path)?;
    let name = rest.strip_suffix(".rs")?;
    (!name.is_empty() && !name.contains('/')).then_some(name)
}

/// For a path below `fuzz/` that has the place of an input: whether it is
/// a regression input, and the target it belongs to.
fn input_of(rest: &str) -> Option<(bool, &str)> {
    let mut parts = rest.split('/');
    let (kind, target, _file, end) = (parts.next()?, parts.next()?, parts.next()?, parts.next());
    let regression = match kind {
        "corpus" => false,
        "regressions" => true,
        _ => return None,
    };
    end.is_none().then_some((regression, target))
}

/// The files the corpus manifest lists: path, and the line and the hash of
/// its entry. Empty for a manifest that is missing or lacks the columns.
fn corpus_entries(facts: &Facts) -> BTreeMap<&str, (usize, &str)> {
    let mut rows = tsv::rows(facts.text(CORPUS_FILE).unwrap_or_default()).into_iter();
    let column =
        |header: &tsv::Row<'_>, name: &str| header.fields.iter().position(|field| *field == name);
    let Some((path, hash)) = rows
        .next()
        .and_then(|header| Some((column(&header, "path")?, column(&header, "sha256")?)))
    else {
        return BTreeMap::new();
    };
    rows.filter_map(|row| Some((*row.fields.get(path)?, (row.line, *row.fields.get(hash)?))))
        .collect()
}

/// Whether `text` holds `word` with no further character of a name after
/// it.
fn names_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        !text
            .get(at + word.len()..)
            .and_then(|rest| rest.bytes().next())
            .is_some_and(|next| next.is_ascii_alphanumeric() || next == b'_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lexer() -> FuzzTarget {
        FuzzTarget {
            name: "lexer".to_string(),
            file: "crates/pdf-syntax/fuzz/lexer.rs".to_string(),
        }
    }

    // spec: plan:6:10
    // docs/plan.md, section 6: "every crash becomes a regression file";
    // phase plan E0, 2.10: the regressions of a target are `<crate
    // dir>/fuzz/regressions/<target>/`. The file keeps the name libFuzzer
    // gave it; a name that is not one plain path component is refused.
    #[test]
    fn a_kept_crash_lies_in_the_regressions_of_its_target() {
        assert_eq!(
            regression_path(&lexer(), "crash-0a1b").as_deref(),
            Some("crates/pdf-syntax/fuzz/regressions/lexer/crash-0a1b")
        );
        for bad in ["", ".", "..", "a/b", "a\\b", "a\tb", "a\nb"] {
            assert_eq!(regression_path(&lexer(), bad), None, "{bad:?}");
        }
    }

    // spec: plan:6:10
    // docs/plan.md, section 6: "the reduced cases from every bug" form the
    // set `reduced`, and "every crash becomes a regression file". The line
    // is one of the corpus manifest (phase plan E0, 6.12: path, sha256,
    // bytes, url, licence, sets, fast, pages, note): the file is our own
    // (`repo:` the target, Apache-2.0), in the fast subset, and the note
    // names what the replay found.
    #[test]
    fn a_kept_crash_has_a_manifest_line_of_the_reduced_set() {
        assert_eq!(
            kept_line(
                "crates/pdf-syntax/fuzz/regressions/lexer/crash-0a1b",
                ABC,
                3,
                &lexer(),
                "FZ004"
            ),
            format!(
                "crates/pdf-syntax/fuzz/regressions/lexer/crash-0a1b\t{ABC}\t3\t\
                 repo:crates/pdf-syntax/fuzz/lexer.rs\tApache-2.0\treduced\tyes\t-\t\
                 fuzz --keep: FZ004 of lexer\n"
            )
        );
    }

    // spec: none - phase plan E0, 2.9: `corpus add` keeps the manifest "in
    // path order" and is idempotent; `fuzz --keep` writes the same file
    // and keeps the same order. A path that is listed with another line is
    // refused, and a manifest without its header is not written to.
    #[test]
    fn a_kept_line_goes_into_the_manifest_in_path_order_once() {
        let header = "path\tsha256\n";
        let manifest = format!("{header}b\t1\nd\t1\n");
        assert_eq!(
            insert_line(&manifest, "c\t2\n"),
            Ok(Some(format!("{header}b\t1\nc\t2\nd\t1\n")))
        );
        assert_eq!(
            insert_line(&manifest, "a\t2\n"),
            Ok(Some(format!("{header}a\t2\nb\t1\nd\t1\n")))
        );
        assert_eq!(
            insert_line(&manifest, "e\t2\n"),
            Ok(Some(format!("{header}b\t1\nd\t1\ne\t2\n")))
        );
        assert_eq!(
            insert_line(header, "q\t2\n"),
            Ok(Some(format!("{header}q\t2\n")))
        );
        assert_eq!(insert_line(&manifest, "d\t1\n"), Ok(None));
        assert_eq!(
            insert_line(&manifest, "d\t2\n"),
            Err("line 3 lists d with another line".to_string())
        );
        assert_eq!(
            insert_line("", "d\t2\n"),
            Err("the manifest has no header".to_string())
        );
        assert_eq!(
            insert_line("path\tsha256", "d\t2\n"),
            Err("the manifest does not end with a line feed".to_string())
        );
    }

    fn facts(files: &[(&str, &str)]) -> Facts {
        Facts {
            files: files
                .iter()
                .map(|(path, text)| ((*path).to_string(), text.as_bytes().to_vec()))
                .collect(),
        }
    }

    fn printed(listing: &Listing) -> Vec<String> {
        listing.findings.iter().map(Finding::to_string).collect()
    }

    fn names(listing: &Listing) -> Vec<(&str, &str)> {
        listing
            .targets
            .iter()
            .map(|target| (target.name.as_str(), target.file.as_str()))
            .collect()
    }

    /// A manifest of the fuzz package with the given `[[bin]]` entries
    /// (name, path). The first entry's `name` stands on line 9, and each
    /// entry takes four lines.
    fn manifest(bins: &[(&str, &str)]) -> String {
        let mut text = String::from(
            "[package]\nname = \"fuzz\"\n[package.metadata.fuzz]\nrustflags = [\"-Ca\", \"-Cb=c\"]\n[[test]]\nname = \"replay\"\n\n",
        );
        for (name, path) in bins {
            text.push_str(&format!(
                "[[bin]]\nname = \"{name}\"\npath = \"{path}\"\n\n"
            ));
        }
        text
    }

    const REPLAYS_A_AND_B: &str =
        "const T: [&str; 2] = [env!(\"CARGO_BIN_EXE_a\"), env!(\"CARGO_BIN_EXE_b\")];\n";

    // spec: plan:6:9 rules:tdd:51
    // Phase plan E0, 2.10: "A fuzz target is a file `<crate
    // dir>/fuzz/<target>.rs`", "Its corpus is `<crate
    // dir>/fuzz/corpus/<target>/`, its regressions `<crate
    // dir>/fuzz/regressions/<target>/`", and the package `tools/fuzz` holds
    // "one `[[bin]]` per target whose `path` points at that file, and the
    // build flags". A tree in which every file has its entry and every
    // entry its file has no finding; the targets are listed by name with
    // their files, and the flags are those of the manifest.
    #[test]
    fn targets_with_file_and_entry_are_listed_without_a_finding() {
        let manifest = manifest(&[
            ("b", "../../crates/pdf-io/fuzz/b.rs"),
            ("a", "../kit/fuzz/a.rs"),
        ]);
        let listing = list(&facts(&[
            (MANIFEST_FILE, &manifest),
            (REPLAY_FILE, REPLAYS_A_AND_B),
            ("tools/kit/Cargo.toml", ""),
            ("tools/kit/fuzz/a.rs", ""),
            ("tools/kit/fuzz/corpus/a/seed", ""),
            ("crates/pdf-io/fuzz/b.rs", ""),
            ("crates/pdf-io/fuzz/corpus/b/one", ""),
            // Not a `fuzz/` directory of a crate: the fuzz package's own
            // files, and a directory of that name deeper in a crate.
            ("tools/fuzz/tests/replay.rs", ""),
            ("tools/kit/src/fuzz/mod.rs", ""),
        ]))
        .unwrap();
        assert_eq!(printed(&listing), Vec::<String>::new());
        assert_eq!(
            names(&listing),
            [
                ("a", "tools/kit/fuzz/a.rs"),
                ("b", "crates/pdf-io/fuzz/b.rs")
            ]
        );
        assert_eq!(listing.flags, ["-Ca", "-Cb=c"]);
    }

    // spec: plan:6:9
    // Phase plan E0, 2.10: "`xtask fuzz --list` fails with `FZ001` when a
    // file under any `fuzz/` directory has no `[[bin]]` entry or the
    // reverse." The target `c` has no entry; the entry `gone` (its name on
    // line 13) has no file; the entry `other` (line 17) points at the file
    // of the target `d`, whose program would not carry its name, so that
    // its corpus `fuzz/corpus/d/` would not be found by it.
    #[test]
    fn a_file_without_an_entry_and_an_entry_without_a_file_are_fz001() {
        let manifest = manifest(&[
            ("a", "../kit/fuzz/a.rs"),
            ("gone", "../kit/fuzz/gone.rs"),
            ("other", "../kit/fuzz/d.rs"),
        ]);
        let listing = list(&facts(&[
            (MANIFEST_FILE, &manifest),
            ("tools/kit/fuzz/a.rs", ""),
            ("tools/kit/fuzz/c.rs", ""),
            ("tools/kit/fuzz/d.rs", ""),
        ]))
        .unwrap();
        assert_eq!(
            printed(&listing),
            [
                "FZ001 tools/fuzz/Cargo.toml:13: the `[[bin]]` entry `gone` names \
                 tools/kit/fuzz/gone.rs, which is not a fuzz target (a file <crate>/fuzz/<target>.rs)",
                "FZ001 tools/fuzz/Cargo.toml:17: the `[[bin]]` entry `other` names the file of \
                 the target `d` (tools/kit/fuzz/d.rs); a target's program carries its name",
                "FZ001 tools/kit/fuzz/c.rs:1: the fuzz target `c` has no `[[bin]]` entry in \
                 tools/fuzz/Cargo.toml",
                "FZ001 tools/kit/fuzz/d.rs:1: the fuzz target `d` has no `[[bin]]` entry in \
                 tools/fuzz/Cargo.toml",
            ]
        );
        assert_eq!(names(&listing), [("a", "tools/kit/fuzz/a.rs")]);
    }

    // spec: plan:6:9
    // Phase plan E0, 2.10: "a file under any `fuzz/` directory has no
    // `[[bin]]` entry", read strictly (step A15): a file under a crate's
    // `fuzz/` directory is a target, or an input directly in the corpus or
    // regression directory of a target of that crate. Anything else is
    // found: a file that is not Rust source, a file one directory too deep
    // (the replay reads the files directly in the directory), an input of a
    // target that crate does not have, and a target file when the tree has
    // no fuzz package at all.
    #[test]
    fn a_file_under_a_fuzz_directory_that_is_neither_target_nor_input_is_fz001() {
        let manifest = manifest(&[("a", "../kit/fuzz/a.rs")]);
        let stray = "is neither a fuzz target (fuzz/<target>.rs) nor an input of a target of \
                     this crate (fuzz/corpus/<target>/<file>, fuzz/regressions/<target>/<file>)";
        let listing = list(&facts(&[
            (MANIFEST_FILE, &manifest),
            ("tools/kit/fuzz/a.rs", ""),
            ("tools/kit/fuzz/corpus/a/deep/x", ""),
            ("tools/kit/fuzz/corpus/b/x", ""),
            ("tools/kit/fuzz/corpus/x", ""),
            ("tools/kit/fuzz/notes.txt", ""),
            ("tools/kit/fuzz/sub/t.rs", ""),
            // The target `a` is the other crate's.
            ("tools/more/fuzz/corpus/a/x", ""),
        ]))
        .unwrap();
        assert_eq!(
            printed(&listing),
            [
                format!("FZ001 tools/kit/fuzz/corpus/a/deep/x:1: {stray}"),
                format!("FZ001 tools/kit/fuzz/corpus/b/x:1: {stray}"),
                format!("FZ001 tools/kit/fuzz/corpus/x:1: {stray}"),
                format!("FZ001 tools/kit/fuzz/notes.txt:1: {stray}"),
                format!("FZ001 tools/kit/fuzz/sub/t.rs:1: {stray}"),
                format!("FZ001 tools/more/fuzz/corpus/a/x:1: {stray}"),
            ]
        );
        let none = list(&facts(&[("crates/pdf-io/fuzz/b.rs", "")])).unwrap();
        assert_eq!(
            printed(&none),
            [
                "FZ001 crates/pdf-io/fuzz/b.rs:1: the fuzz target `b` has no `[[bin]]` entry in \
                 tools/fuzz/Cargo.toml"
            ]
        );
        assert_eq!(none.flags, Vec::<String>::new());
    }

    // spec: none - phase plan E0, section 2: "a gate never exits 0 when it
    // could not run". A manifest of the fuzz package that is not TOML, or
    // whose `[[bin]]` entries have no `name` and `path`, is an environment
    // error that names the line.
    #[test]
    fn a_manifest_that_cannot_be_read_is_an_environment_error() {
        let broken = list(&facts(&[(MANIFEST_FILE, "[package\n")]));
        assert_eq!(
            broken,
            Err(environment(
                "tools/fuzz/Cargo.toml: line 1: expected `]`".to_string()
            ))
        );
        let nameless = list(&facts(&[(
            MANIFEST_FILE,
            "[package]\nname = \"fuzz\"\n\n[[bin]]\npath = \"x.rs\"\n",
        )]));
        assert_eq!(
            nameless,
            Err(environment(
                "tools/fuzz/Cargo.toml: line 4: a `[[bin]]` entry needs `name` and `path`, \
                 both strings"
                    .to_string()
            ))
        );
    }

    /// SHA-256 of the three bytes `abc` (FIPS 180-4, appendix B.1).
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    /// SHA-256 of the empty message (NIST, "SHA256 ShortMsg", Len = 0).
    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    fn corpus_manifest(rows: &[(&str, &str)]) -> String {
        let mut text = String::from("path\tsha256\tbytes\n");
        for (path, hash) in rows {
            text.push_str(&format!("{path}\t{hash}\t3\n"));
        }
        text
    }

    // spec: rules:tdd:36
    // CLAUDE.md, "Test-driven development": "A file that crashed or
    // rendered wrongly goes into the corpus". Phase plan E0, 2.10: "`xtask
    // fuzz --list` fails with `FZ002` when a file under a
    // `fuzz/regressions/` directory has no entry with its hash in the
    // corpus manifest, or is not replayed by a fast-tier test"; 4.9, the
    // fixture: "a file under `fuzz/regressions/` without a manifest entry".
    // The good twin first: both files are listed with their hashes (`abc`
    // and the empty file) and the replay test names both programs.
    #[test]
    fn a_regression_file_without_its_hash_in_the_corpus_manifest_is_fz002() {
        let manifest = manifest(&[("a", "../kit/fuzz/a.rs"), ("b", "../kit/fuzz/b.rs")]);
        let tree = |corpus: Option<&str>| {
            let mut files = vec![
                (MANIFEST_FILE, manifest.as_str()),
                (REPLAY_FILE, REPLAYS_A_AND_B),
                ("tools/kit/fuzz/a.rs", ""),
                ("tools/kit/fuzz/b.rs", ""),
                ("tools/kit/fuzz/regressions/a/crash-1", "abc"),
                ("tools/kit/fuzz/regressions/b/empty", ""),
            ];
            if let Some(corpus) = corpus {
                files.push((CORPUS_FILE, corpus));
            }
            printed(&list(&facts(&files)).unwrap())
        };
        let (crash, empty) = (
            "tools/kit/fuzz/regressions/a/crash-1",
            "tools/kit/fuzz/regressions/b/empty",
        );
        let good = corpus_manifest(&[("specs/x.pdf", EMPTY), (crash, ABC), (empty, EMPTY)]);
        assert_eq!(tree(Some(&good)), Vec::<String>::new());

        let unlisted = "has no entry in tools/corpus/manifest.tsv; a file that crashed goes \
                        into the corpus";
        // No entry for the one; the other's entry (line 3) holds another
        // hash.
        let bad = corpus_manifest(&[("specs/x.pdf", ABC), (empty, ABC)]);
        assert_eq!(
            tree(Some(&bad)),
            [
                format!("FZ002 {crash}:1: {unlisted}"),
                format!(
                    "FZ002 {empty}:1: tools/corpus/manifest.tsv:3 records the SHA-256 {ABC} \
                     and the file has {EMPTY}"
                ),
            ]
        );
        // No manifest at all, and one without the two columns.
        let both = [
            format!("FZ002 {crash}:1: {unlisted}"),
            format!("FZ002 {empty}:1: {unlisted}"),
        ];
        assert_eq!(tree(None), both);
        assert_eq!(tree(Some("path\tbytes\nx\t3\n")), both);
    }

    // spec: rules:tdd:36
    // Phase plan E0, 2.10: `FZ002` also when a regression file "is not
    // replayed by a fast-tier test". The test is `tools/fuzz/tests/replay.rs`
    // (step A15), which starts the program of every target it names by
    // `CARGO_BIN_EXE_<target>` over the target's regression directory, and
    // which cargo runs only when the manifest lists it (`autotests =
    // false`). A name that merely begins like the target's does not count.
    #[test]
    fn a_regression_file_that_no_fast_tier_test_replays_is_fz002() {
        let with_test = manifest(&[("a", "../kit/fuzz/a.rs")]);
        let crash = "tools/kit/fuzz/regressions/a/crash-1";
        let corpus = corpus_manifest(&[(crash, ABC)]);
        let tree = |manifest: &str, replay: Option<&str>| {
            let mut files = vec![
                (MANIFEST_FILE, manifest),
                (CORPUS_FILE, corpus.as_str()),
                ("tools/kit/fuzz/a.rs", ""),
                (crash, "abc"),
            ];
            if let Some(replay) = replay {
                files.push((REPLAY_FILE, replay));
            }
            printed(&list(&facts(&files)).unwrap())
        };
        assert_eq!(
            tree(&with_test, Some("env!(\"CARGO_BIN_EXE_a\")")),
            Vec::<String>::new()
        );
        let unnamed = [format!(
            "FZ002 {crash}:1: is not replayed by a test of the fast tier: \
             tools/fuzz/tests/replay.rs does not name CARGO_BIN_EXE_a"
        )];
        assert_eq!(
            tree(&with_test, Some("env!(\"CARGO_BIN_EXE_ab\")")),
            unnamed
        );
        assert_eq!(tree(&with_test, Some("env!(\"CARGO_BIN_EXE_b\")")), unnamed);
        assert_eq!(tree(&with_test, None), unnamed);
        let without_test = with_test.replace("[[test]]\nname = \"replay\"\n", "");
        assert_ne!(without_test, with_test);
        assert_eq!(
            tree(&without_test, Some("env!(\"CARGO_BIN_EXE_a\")")),
            [format!(
                "FZ002 {crash}:1: is not replayed by a test of the fast tier: \
                 tools/fuzz/Cargo.toml lists no `[[test]]` named `replay`"
            )]
        );
    }

    // spec: none - the error path of the reader of `[package.metadata.fuzz]`
    // (step A15); phase plan E0, section 2: "a gate never exits 0 when it
    // could not run". Flags that are no array of strings would otherwise
    // build the targets without coverage counters.
    #[test]
    fn build_flags_that_are_no_array_of_strings_are_an_environment_error() {
        for value in ["\"-Ca\"", "[\"-Ca\", 1]"] {
            let text = format!(
                "[package]\nname = \"fuzz\"\n[package.metadata.fuzz]\nrustflags = {value}\n"
            );
            assert_eq!(
                list(&facts(&[(MANIFEST_FILE, &text)])),
                Err(environment(
                    "tools/fuzz/Cargo.toml: line 4: `rustflags` of `[package.metadata.fuzz]` \
                     must be an array of strings"
                        .to_string()
                )),
                "{value}"
            );
        }
        // Without the key there are no flags.
        let none = list(&facts(&[(MANIFEST_FILE, "[package]\nname = \"fuzz\"\n")])).unwrap();
        assert_eq!(none.flags, Vec::<String>::new());
    }

    const PIN_ROWS: &str = "target\trustc\tllvm\truntime\tarchive\tsha256\tlink\tdemo-runs\n\
        aarch64-apple-darwin\t1.100.1\t23.1.5\thomebrew llvm 23.1.6\t/opt/llvm/lib/libfuzzer.a\tba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\tc++\t3000000\n\
        aarch64-unknown-linux-gnu\t1.100.1\t23.1.5\tlibclang-rt-19-dev 1:19.1.7-3+b1\t/usr/lib/rt/libfuzzer.a\te3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\tstdc++,m,gcc,c\t2000000\n";

    fn mac_pin() -> RuntimePin {
        RuntimePin {
            line: 2,
            target: "aarch64-apple-darwin".to_string(),
            rustc: "1.100.1".to_string(),
            llvm: "23.1.5".to_string(),
            runtime: "homebrew llvm 23.1.6".to_string(),
            archive: "/opt/llvm/lib/libfuzzer.a".to_string(),
            sha256: ABC.to_string(),
            link: "c++".to_string(),
            demo_runs: 3_000_000,
        }
    }

    // spec: none - phase plan E0, 6.9: "a (rustc, runtime package) pair
    // matches when it is listed in `tools/fuzz/runtime-pins.tsv`",
    // "`runtime-pins.tsv` also records the SHA-256 of the runtime archive
    // file on each platform", "the demo's N is recorded per pinned pair".
    // The columns are step A15's.
    #[test]
    fn runtime_pins_reader_returns_the_row_of_each_platform() {
        let pins = parse_pins(PIN_ROWS).unwrap();
        assert_eq!(pins.len(), 2);
        assert_eq!(pins.first(), Some(&mac_pin()));
        assert_eq!(pin_for(&pins, "aarch64-apple-darwin"), Some(&mac_pin()));
        let linux = pin_for(&pins, "aarch64-unknown-linux-gnu").unwrap();
        assert_eq!(
            (linux.line, linux.link.as_str(), linux.demo_runs),
            (3, "stdc++,m,gcc,c", 2_000_000)
        );
        assert_eq!(linux.sha256, EMPTY);
        assert_eq!(linux.archive, "/usr/lib/rt/libfuzzer.a");
        assert_eq!(linux.runtime, "libclang-rt-19-dev 1:19.1.7-3+b1");
        assert_eq!(pin_for(&pins, "x86_64-apple-darwin"), None);
        // A table with the header alone pins nothing.
        assert_eq!(parse_pins(&format!("{PINS_HEADER}\n")), Ok(Vec::new()));
    }

    // spec: none - the reader of `runtime-pins.tsv` (step A15) is strict: a
    // row it cannot read is named with its line, never skipped, because a
    // skipped row would leave a platform's runtime unchecked.
    #[test]
    fn runtime_pins_reader_rejects_each_malformed_shape() {
        let row = |fields: [&str; 8]| format!("{PINS_HEADER}\n{}\n", fields.join("\t"));
        let good = [
            "aarch64-apple-darwin",
            "1.100.1",
            "23.1.5",
            "homebrew llvm 23.1.6",
            "/opt/a.a",
            ABC,
            "c++",
            "3000000",
        ];
        assert!(parse_pins(&row(good)).is_ok());
        let with = |index: usize, value: &'static str| {
            let mut fields = good;
            fields[index] = value;
            parse_pins(&row(fields))
        };
        // The smallest number of demo runs is 1.
        assert_eq!(
            with(7, "1").map(|pins| pins.iter().map(|pin| pin.demo_runs).collect::<Vec<_>>()),
            Ok(vec![1])
        );
        let upper = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        // 64 characters, the last of which is the letter after `f`.
        let letter = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ag";
        let cases: [(Result<Vec<RuntimePin>, String>, &str); 16] = [
            (
                parse_pins(""),
                "line 1: the header must be \"target\\trustc\\tllvm\\truntime\\tarchive\\tsha256\\tlink\\tdemo-runs\"",
            ),
            (
                parse_pins("target\trustc\n"),
                "line 1: the header must be \"target\\trustc\\tllvm\\truntime\\tarchive\\tsha256\\tlink\\tdemo-runs\"",
            ),
            (
                parse_pins(&format!("{PINS_HEADER}\na\tb\n")),
                "line 2: 2 fields, expected 8",
            ),
            (
                parse_pins(&format!("{PINS_HEADER}\n{}", good.join("\t"))),
                "line 2: the last line does not end with a line feed",
            ),
            (with(0, ""), "line 2: the target is empty"),
            (with(1, ""), "line 2: the rustc release is empty"),
            (with(2, ""), "line 2: the LLVM version is empty"),
            (with(3, ""), "line 2: the runtime is empty"),
            (
                with(4, "lib/a.a"),
                "line 2: the archive must be an absolute path, not \"lib/a.a\"",
            ),
            (
                with(5, "ba78"),
                "line 2: the SHA-256 must be 64 hexadecimal digits in lower case",
            ),
            (
                with(5, upper),
                "line 2: the SHA-256 must be 64 hexadecimal digits in lower case",
            ),
            (
                with(5, letter),
                "line 2: the SHA-256 must be 64 hexadecimal digits in lower case",
            ),
            (
                with(6, "z"),
                "line 2: the libraries to link are `c++`, `stdc++`, `m`, `gcc` and `c`, separated by commas, not \"z\"",
            ),
            (
                with(6, ""),
                "line 2: the libraries to link are `c++`, `stdc++`, `m`, `gcc` and `c`, separated by commas, not \"\"",
            ),
            (
                with(6, "stdc++,"),
                "line 2: the libraries to link are `c++`, `stdc++`, `m`, `gcc` and `c`, separated by commas, not \"stdc++,\"",
            ),
            (
                with(7, "0"),
                "line 2: the demo runs must be a number from 1 on, not \"0\"",
            ),
        ];
        for (result, expected) in cases {
            assert_eq!(result, Err(expected.to_string()));
        }
        assert_eq!(
            with(7, "many"),
            Err("line 2: the demo runs must be a number from 1 on, not \"many\"".to_string())
        );
        let twice = format!("{PINS_HEADER}\n{0}\n{0}\n", good.join("\t"));
        assert_eq!(
            parse_pins(&twice),
            Err("line 3: second row for aarch64-apple-darwin".to_string())
        );
    }

    fn seen(release: &str, llvm: &str) -> StablePin {
        StablePin {
            channel: release.to_string(),
            commit_hash: "20ddd01716a87c0fcf06ae4752d85a4abc15bcdf".to_string(),
            llvm: llvm.to_string(),
            line: 2,
        }
    }

    // spec: none - phase plan E0, 6.9: "`xtask toolchain` checks the
    // installed pair and the file hash against the list (`TC002`)"; 4.9,
    // "Toolchain drift": "a fuzz runtime archive whose SHA-256 differs from
    // `runtime-pins.tsv`" is `TC002`. The pair that is listed, with the
    // archive that is listed, has no finding.
    #[test]
    fn runtime_archive_with_another_hash_than_the_pinned_one_is_tc002() {
        let pin = mac_pin();
        assert_eq!(
            compare_runtime(&pin, &seen("1.100.1", "23.1.5"), ABC),
            Vec::new()
        );
        let found: Vec<String> = compare_runtime(&pin, &seen("1.100.1", "23.1.5"), EMPTY)
            .iter()
            .map(Finding::to_string)
            .collect();
        assert_eq!(
            found,
            [format!(
                "TC002 tools/fuzz/runtime-pins.tsv:2: the runtime archive \
                 /opt/llvm/lib/libfuzzer.a has the SHA-256 {EMPTY}, the pinned one is {ABC}; \
                 after a change of the runtime the three fuzz demos are run again and the new \
                 pair is recorded"
            )]
        );
    }

    // spec: none - phase plan E0, 6.9: the pin is of a pair, "(rustc,
    // runtime package)", and "a toolchain or runtime bump re-runs the demos
    // and records the new pair". The compiler of the pair is compared with
    // the pinned one, the `stable` row of `toolchains.tsv` (that the
    // compiler that runs is that one is `TC001`). Another release, or the
    // same release with another LLVM, is not the listed pair; with another
    // archive as well there are two causes and two findings.
    #[test]
    fn compiler_other_than_the_one_of_the_pinned_pair_is_tc002() {
        let pin = mac_pin();
        let text = |seen: &StablePin, hash: &str| -> Vec<String> {
            compare_runtime(&pin, seen, hash)
                .iter()
                .map(Finding::to_string)
                .collect()
        };
        let pair = |release: &str, llvm: &str| {
            format!(
                "TC002 tools/fuzz/runtime-pins.tsv:2: the runtime homebrew llvm 23.1.6 is pinned \
                 with rustc 1.100.1 (LLVM 23.1.5) but tools/xtask/toolchains.tsv:2 pins rustc \
                 {release} (LLVM {llvm}); after a change of the compiler the three fuzz demos \
                 are run again and the new pair is recorded"
            )
        };
        assert_eq!(
            text(&seen("1.101.0", "23.1.5"), ABC),
            [pair("1.101.0", "23.1.5")]
        );
        assert_eq!(
            text(&seen("1.100.1", "23.1.6"), ABC),
            [pair("1.100.1", "23.1.6")]
        );
        let both = text(&seen("1.101.0", "24.0.0"), EMPTY);
        assert_eq!(both.len(), 2);
        assert_eq!(both.first(), Some(&pair("1.101.0", "24.0.0")));
        assert!(
            both.last()
                .is_some_and(|line| line.contains("the runtime archive"))
        );
    }

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_string()).collect()
    }

    // spec: none - phase plan E0, 6.9: the flags of a fuzz build on stable
    // ("-Cpasses=sancov-module …") and "-Clink-arg=<archive> -Clink-arg=-lc++"
    // (`-lstdc++` on Linux). They go to cargo in `CARGO_ENCODED_RUSTFLAGS`,
    // whose separator is the byte 0x1f (The Cargo Book, "Environment
    // variables"), so that an archive path with a space stays one argument.
    #[test]
    fn fuzz_build_passes_the_manifest_flags_and_links_the_pinned_archive() {
        let mut pin = mac_pin();
        pin.archive = "/opt/my llvm/libfuzzer.a".to_string();
        assert_eq!(
            encoded_rustflags(&strings(&["-Ca", "-Cb=c"]), &pin),
            "-Ca\u{1f}-Cb=c\u{1f}-Clink-arg=/opt/my llvm/libfuzzer.a\u{1f}-Clink-arg=-lc++"
        );
        // The runtime of the Linux image also needs, after itself on the
        // linker's line, the mathematics library (`nextafter`), the static
        // part of the compiler's library (`__aarch64_ldadd4_acq_rel`) and
        // that of the C library (`atexit`): measured in step A15.
        pin.link = "stdc++,m,gcc,c".to_string();
        assert_eq!(
            encoded_rustflags(&[], &pin),
            "-Clink-arg=/opt/my llvm/libfuzzer.a\u{1f}-Clink-arg=-lstdc++\u{1f}-Clink-arg=-lm\u{1f}-Clink-arg=-lgcc\u{1f}-Clink-arg=-lc"
        );
    }

    // spec: none - phase plan E0, section 2: "every `cargo` it starts gets `--locked
    // --offline`". The fuzz build is a release build of the one target's
    // program with the feature that links the libFuzzer driver, for an
    // explicit target triple, so that the flags do not reach build scripts
    // (The Cargo Book, `build.rustflags`: with `--target`, flags are passed
    // to the target's artifacts only).
    #[test]
    fn fuzz_build_is_locked_offline_and_for_one_target() {
        let arguments = build_arguments(&["json_parse"], "aarch64-apple-darwin");
        assert_eq!(
            arguments,
            strings(&[
                "build",
                "--locked",
                "--offline",
                "--release",
                "-p",
                "fuzz",
                "--features",
                "libfuzzer",
                "--bin",
                "json_parse",
                "--target",
                "aarch64-apple-darwin",
            ])
        );
        assert!(crate::tiers::is_locked_and_offline(&arguments));
    }

    // spec: plan:6:9
    // Phase plan E0, 6.9, "Targets side by side": `fuzz --all` builds every
    // target it runs; one build of the package with one `--bin` per target
    // compiles the shared crates once.
    #[test]
    fn fuzz_build_of_several_targets_names_each_once() {
        let arguments = build_arguments(&["a", "b", "c"], "aarch64-apple-darwin");
        assert_eq!(
            arguments,
            strings(&[
                "build",
                "--locked",
                "--offline",
                "--release",
                "-p",
                "fuzz",
                "--features",
                "libfuzzer",
                "--bin",
                "a",
                "--bin",
                "b",
                "--bin",
                "c",
                "--target",
                "aarch64-apple-darwin",
            ])
        );
    }

    // spec: plan:6:9
    // Phase plan E0, 6.9: `fuzz --all` "runs every target of `fuzz --list`
    // except the demos (`demo_alloc`, `demo_crash`, `demo_hang`, which
    // `xtask demo` runs and which fail by design)".
    #[test]
    fn fuzz_all_leaves_out_the_three_demos() {
        let target = |name: &str| FuzzTarget {
            name: name.to_string(),
            file: format!("tools/x/fuzz/{name}.rs"),
        };
        let targets = [
            target("arlington_expr"),
            target("demo_alloc"),
            target("demo_crash"),
            target("demo_hang"),
            target("demo_hangs"),
            target("json_parse"),
        ];
        let names: Vec<&str> = side_by_side(&targets)
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(names, ["arlington_expr", "demo_hangs", "json_parse"]);
    }

    // spec: plan:6:9
    // Phase plan E0, 6.9: "the number of targets running at once is at most
    // floor(10 GiB / 2 GiB) = 5 and at most half the cores"; "With more
    // targets than the bound they run in rounds: ... ceil(7 / 5) = 2
    // rounds".
    #[test]
    fn targets_run_at_most_five_and_half_the_cores_at_once_in_rounds() {
        assert_eq!(at_once(10), 5);
        assert_eq!(at_once(16), 5);
        assert_eq!(at_once(11), 5);
        assert_eq!(at_once(9), 4);
        assert_eq!(at_once(4), 2);
        assert_eq!(at_once(1), 1);
        assert_eq!(at_once(0), 1);
        let seven: Vec<u32> = (1..=7).collect();
        let rounds: Vec<&[u32]> = seven.chunks(at_once(10)).collect();
        assert_eq!(rounds, [&[1, 2, 3, 4, 5][..], &[6, 7][..]]);
    }

    // spec: plan:6:9
    // Phase plan E0, 6.9: the report gives "its executions as well as its
    // seconds", and each target's peak resident memory is measured "from
    // libFuzzer's final statistics, `-print_final_stats=1`, line
    // `stat::peak_rss_mb`" (seen in step A19b with the pinned runtime:
    // "stat::peak_rss_mb:              26").
    #[test]
    fn a_clean_run_reports_its_seconds_and_peak_resident_memory() {
        let log = format!(
            "{LOG_HEAD}Done 1234567 runs in 61 second(s)\n\
             stat::number_of_executed_units: 1234567\n\
             stat::average_exec_per_sec:     20238\n\
             stat::new_units_added:          168\n\
             stat::slowest_unit_time_sec:    0\n\
             stat::peak_rss_mb:              26\n"
        );
        assert_eq!(
            judge("json_parse", Some(0), &log),
            Ok(Clean {
                runs: 1_234_567,
                seconds: 61,
                counters: 150,
                peak_rss_mb: Some(26),
            })
        );
    }

    // spec: plan:6:9
    // Phase plan E0, 6.9: "libFuzzer's `-timeout=2` counts wall time" (seen
    // in step A19b: a hanging input under load was stopped after 2.01 s of
    // wall time and 1.55 s of CPU time), so "each `FZ004` from `--all` is
    // confirmed by replaying its input alone under the same limit". The
    // replay runs the one file with both limits; it is confirmed when
    // libFuzzer reports the timeout again.
    #[test]
    fn a_timeout_is_confirmed_by_replaying_its_input_alone() {
        assert_eq!(
            replay_arguments("/t/a/timeout-1"),
            strings(&["-timeout=2", "-rss_limit_mb=1069", "/t/a/timeout-1"])
        );
        let again = "Running: /t/a/timeout-1\nALARM: working on the last Unit for 2 seconds\n\
                     ==1== ERROR: libFuzzer: timeout after 2 seconds\nSUMMARY: libFuzzer: timeout\n";
        assert!(timeout_recurs(again));
        let gone = "Running: /t/a/timeout-1\nExecuted /t/a/timeout-1 in 0 ms\n\
                    *** NOTE: fuzzing was not performed, you have only\n";
        assert!(!timeout_recurs(gone));
    }

    // spec: plan:4:33
    // Phase plan E0, 4.7: "`commit`: 10,000 executions each from the
    // committed corpus with `-seed=1`. `nightly`: S seconds each, side by
    // side ... Every run passes `-timeout=2` and `-rss_limit_mb=1069`" (6.9:
    // 1024 MiB of live heap plus 1.5 times the largest measured overhead,
    // 30 MiB, measured in step A19b; 2048 before).
    #[test]
    fn fuzz_run_passes_seed_budget_and_both_limits() {
        assert_eq!(COMMIT_RUNS, 10_000);
        assert_eq!(
            run_arguments(Budget::Runs(10_000), "/t/a/", "/t/s", Some("/r/corpus/x")),
            strings(&[
                "-seed=1",
                "-runs=10000",
                "-timeout=2",
                "-rss_limit_mb=1069",
                "-print_final_stats=1",
                "-artifact_prefix=/t/a/",
                "/t/s",
                "/r/corpus/x",
            ])
        );
        // A run by the clock has no fixed seed to promise anything about;
        // a target without a committed corpus has the one directory.
        assert_eq!(
            run_arguments(Budget::Seconds(600), "/t/a/", "/t/s", None),
            strings(&[
                "-max_total_time=600",
                "-timeout=2",
                "-rss_limit_mb=1069",
                "-print_final_stats=1",
                "-artifact_prefix=/t/a/",
                "/t/s",
            ])
        );
    }

    const LOG_HEAD: &str = "INFO: Running with entropic power schedule (0xFF, 100).\n\
        INFO: Seed: 1\n\
        INFO: Loaded 1 modules   (150 inline 8-bit counters): 150 [0x1020dc5b8, 0x1020dc64e), \n\
        INFO: Loaded 1 PC tables (150 PCs): 150 [0x1020dc650,0x1020dcfb0), \n\
        INFO:        0 files found in /t/s\n\
        #2\tINITED cov: 2 ft: 2 corp: 1/1b exec/s: 0 rss: 25Mb\n";

    // spec: none - phase plan E0, 6.9: a pair matches when "libFuzzer
    // reports a non-zero counter count". A run that found nothing ends
    // with 0 and says how many executions it did; a program without
    // counters was not fuzzed, whatever it ended with, and a program that
    // ends with 0 without the line did not run (libFuzzer ends with 0 also
    // when a directory it was given does not exist; seen in step A15).
    #[test]
    fn a_run_that_found_nothing_reports_its_executions_and_counters() {
        let done = format!("{LOG_HEAD}Done 10000 runs in 1 second(s)\n");
        assert_eq!(
            judge("json_parse", Some(0), &done),
            Ok(Clean {
                runs: 10_000,
                seconds: 1,
                counters: 150,
                peak_rss_mb: None,
            })
        );
        let no_counters = "INFO: Seed: 1\nINFO: Loaded 0 modules   (0 inline 8-bit counters): \n\
                           Done 10000 runs in 1 second(s)\n";
        assert_eq!(
            judge("json_parse", Some(0), no_counters),
            Err(environment(
                "the fuzz run of json_parse: libFuzzer reports no coverage counters; the \
                 compiler and the runtime do not match (phase plan E0, 6.9)"
                    .to_string()
            ))
        );
        let nothing_loaded = "INFO: Seed: 1\nDone 10000 runs in 1 second(s)\n";
        assert!(matches!(
            judge("json_parse", Some(0), nothing_loaded),
            Err(XtaskError::Environment(text)) if text.contains("no coverage counters")
        ));
        let not_run = format!("{LOG_HEAD}ERROR: The required directory \"/t/s\" does not exist\n");
        assert_eq!(
            judge("json_parse", Some(0), &not_run),
            Err(environment(
                "the fuzz run of json_parse ended with exit code 0 and reported neither a \
                 finding nor its executions; its last line: ERROR: The required directory \
                 \"/t/s\" does not exist"
                    .to_string()
            ))
        );
        assert_eq!(
            judge("json_parse", None, LOG_HEAD),
            Err(environment(
                "the fuzz run of json_parse ended with a signal and reported neither a finding \
                 nor its executions; its last line: #2\tINITED cov: 2 ft: 2 corp: 1/1b exec/s: \
                 0 rss: 25Mb"
                    .to_string()
            ))
        );
    }

    fn found(result: Result<Clean, XtaskError>) -> Vec<String> {
        match result {
            Err(XtaskError::Findings(findings)) => {
                findings.iter().map(Finding::to_string).collect()
            }
            other => vec![format!("{other:?}")],
        }
    }

    // spec: rules:tdd:20
    // CLAUDE.md, the table of test kinds: "Fuzz | No panic, hang or runaway
    // allocation on arbitrary bytes". Phase plan E0, 4.7: "A crash, timeout
    // or limit abort fails the tier and prints the reproducer path". The
    // panic: libFuzzer's "deadly signal" (the build aborts on panic) and
    // the file it wrote.
    #[test]
    fn an_input_that_makes_the_target_panic_is_fz003_at_the_reproducer() {
        let log = format!(
            "{LOG_HEAD}\nthread 'main' (36631808) panicked at tools/fuzz/../testrt/fuzz/demo_crash.rs:21:9:\n\
             demo_crash: the planted panic\n\
             ==73436== ERROR: libFuzzer: deadly signal\n\
             SUMMARY: libFuzzer: deadly signal\n\
             MS: 1 InsertByte-; base unit: 92e4cf774ec452547a5a7d885d2c30521ac4f347\n\
             0x50,0x44,0x46,0x21,0x46,\nPDF!F\n\
             artifact_prefix='/t/a/'; Test unit written to /t/a/crash-3d0ff52d\n\
             Base64: UERGIUY=\n"
        );
        assert_eq!(
            found(judge("demo_crash", Some(77), &log)),
            [
                "FZ003 /t/a/crash-3d0ff52d:1: the fuzz target demo_crash panics or dies on this \
              input (libFuzzer: deadly signal; exit code 77)"
            ]
        );
    }

    // spec: rules:tdd:20 rules:never-broken:11
    // CLAUDE.md, rule 9: "Hostile input never panics, hangs or exhausts
    // memory." Phase plan E0, 6.9: "`-timeout=2` stops a hanging input with
    // \"ALARM … SUMMARY: libFuzzer: timeout\" and exit code 70".
    #[test]
    fn an_input_that_takes_longer_than_the_time_limit_is_fz004() {
        let log = format!(
            "{LOG_HEAD}ALARM: working on the last Unit for 3 seconds\n\
             \x20      and the timeout value is 2 (use -timeout=N to change)\n\
             artifact_prefix='/t/a/'; Test unit written to /t/a/timeout-cf0ff644\n\
             Base64: SEFORw==\n\
             ==73443== ERROR: libFuzzer: timeout after 3 seconds\n\
             SUMMARY: libFuzzer: timeout\n"
        );
        assert_eq!(
            found(judge("demo_hang", Some(70), &log)),
            [
                "FZ004 /t/a/timeout-cf0ff644:1: the fuzz target demo_hang takes longer than 2 s \
              on this input (libFuzzer: timeout; exit code 70)"
            ]
        );
    }

    // spec: rules:tdd:20 rules:never-broken:11
    // Phase plan E0, 6.9: "Large allocations are therefore caught by
    // `testrt::TestAlloc`, which aborts when one allocation exceeds 256 MiB
    // or the live total exceeds 1 GiB. `-rss_limit_mb=2048` is passed as a
    // second line of defence for touched memory". The allocator's abort
    // reaches libFuzzer as a deadly signal like a panic; the line the
    // allocator wrote before tells the two apart. libFuzzer's own limit
    // (seen to fire on macOS without a sanitizer in step A15) ends with 71.
    #[test]
    fn an_input_that_takes_more_memory_than_the_limits_is_fz005() {
        let allocator = format!(
            "{LOG_HEAD}testrt: allocation limit: one allocation of 3221225472 bytes, limit 268435456\n\
             ==73488== ERROR: libFuzzer: deadly signal\n\
             SUMMARY: libFuzzer: deadly signal\n\
             artifact_prefix='/t/a/'; Test unit written to /t/a/crash-20524eb0\n"
        );
        assert_eq!(
            found(judge("demo_alloc", Some(77), &allocator)),
            [
                "FZ005 /t/a/crash-20524eb0:1: the fuzz target demo_alloc takes more memory than \
              the limits allow on this input (testrt: allocation limit: one allocation of \
              3221225472 bytes, limit 268435456; exit code 77)"
            ]
        );
        let resident = format!(
            "{LOG_HEAD}==73664== ERROR: libFuzzer: out-of-memory (used: 425Mb; limit: 100Mb)\n\
             \x20  To change the out-of-memory limit use -rss_limit_mb=<N>\n\n\
             artifact_prefix='/t/a/'; Test unit written to /t/a/oom-20524eb0\n\
             SUMMARY: libFuzzer: out-of-memory\n"
        );
        assert_eq!(
            found(judge("demo_alloc", Some(71), &resident)),
            [
                "FZ005 /t/a/oom-20524eb0:1: the fuzz target demo_alloc takes more memory than \
              the limits allow on this input (libFuzzer: out-of-memory (used: 425Mb; limit: \
              100Mb); exit code 71)"
            ]
        );
    }

    // spec: none - phase plan E0, 4.7: a failed run "prints the reproducer
    // path". A run that names a finding and no file (libFuzzer could not
    // write it) is still the finding, placed at the target; a run that ends
    // with a failure and names nothing is an environment error.
    #[test]
    fn a_finding_without_a_reproducer_is_placed_at_the_target() {
        let log = format!("{LOG_HEAD}SUMMARY: libFuzzer: timeout\n");
        assert_eq!(
            found(judge("demo_hang", Some(70), &log)),
            [
                "FZ004 demo_hang:1: the fuzz target demo_hang takes longer than 2 s on this input \
              (libFuzzer: timeout; exit code 70); libFuzzer named no reproducer"
            ]
        );
        assert_eq!(
            judge("demo_hang", Some(1), "dyld: Library not loaded\n"),
            Err(environment(
                "the fuzz run of demo_hang ended with exit code 1 and reported neither a finding \
                 nor its executions; its last line: dyld: Library not loaded"
                    .to_string()
            ))
        );
    }

    // spec: none - phase plan E0, 4.7: "A crash, timeout or limit abort
    // fails the tier". A run that reports its executions and still ends
    // with a failure or a signal is no clean run: only exit 0 is.
    #[test]
    fn a_run_that_reports_its_executions_and_does_not_end_with_0_is_not_clean() {
        let done = format!("{LOG_HEAD}Done 10000 runs in 1 second(s)\n");
        assert_eq!(
            judge("json_parse", Some(1), &done),
            Err(environment(
                "the fuzz run of json_parse ended with exit code 1 and reported neither a \
                 finding nor its executions; its last line: Done 10000 runs in 1 second(s)"
                    .to_string()
            ))
        );
        assert_eq!(
            judge("json_parse", None, &done),
            Err(environment(
                "the fuzz run of json_parse ended with a signal and reported neither a finding \
                 nor its executions; its last line: Done 10000 runs in 1 second(s)"
                    .to_string()
            ))
        );
    }

    // spec: none - `judge` (step A15): "most specific first". A log that
    // holds both the allocator's line and libFuzzer's out-of-memory line
    // is reported with the allocator's, which names the request.
    #[test]
    fn the_allocator_line_is_the_reason_when_both_memory_limits_are_named() {
        let log = format!(
            "{LOG_HEAD}==1== ERROR: libFuzzer: out-of-memory (used: 425Mb; limit: 100Mb)\n\
             testrt: allocation limit: live total 1073741825 bytes, limit 1073741824\n\
             artifact_prefix='/t/a/'; Test unit written to /t/a/crash-1\n"
        );
        assert_eq!(
            found(judge("demo_alloc", Some(77), &log)),
            [
                "FZ005 /t/a/crash-1:1: the fuzz target demo_alloc takes more memory than the \
              limits allow on this input (testrt: allocation limit: live total 1073741825 \
              bytes, limit 1073741824; exit code 77)"
            ]
        );
    }

    // spec: plan:6:9
    // Phase plan E0, 2.10: one `[[bin]]` per target "whose `path` points at
    // that file". The path is relative to `tools/fuzz`: a `.` part changes
    // nothing; a path with an empty part, and one that leaves the tree, is
    // no path of a target, although dropping the offending part would give
    // one.
    #[test]
    fn the_path_of_an_entry_is_resolved_part_by_part() {
        let one = |path: &str| {
            let manifest = manifest(&[("a", path)]);
            printed(
                &list(&facts(&[
                    (MANIFEST_FILE, &manifest),
                    ("tools/kit/fuzz/a.rs", ""),
                ]))
                .unwrap(),
            )
        };
        assert_eq!(one(".././kit/./fuzz/a.rs"), Vec::<String>::new());
        let orphan = "FZ001 tools/kit/fuzz/a.rs:1: the fuzz target `a` has no `[[bin]]` entry in \
                      tools/fuzz/Cargo.toml";
        for path in ["../kit//fuzz/a.rs", "../../../tools/kit/fuzz/a.rs"] {
            assert_eq!(
                one(path),
                [
                    format!(
                        "FZ001 tools/fuzz/Cargo.toml:9: the `[[bin]]` entry `a` names {path}, \
                         which is not a fuzz target (a file <crate>/fuzz/<target>.rs)"
                    ),
                    orphan.to_string()
                ]
            );
        }
    }

    // spec: plan:6:9
    // Phase plan E0, 2.10: "A fuzz target is a file `<crate
    // dir>/fuzz/<target>.rs`", and crates stand under `crates/` and
    // `tools/` (plan section 2). A `fuzz/` directory two levels below
    // another top directory is no crate's: its files are neither listed
    // nor findings. A file named `.rs` has no target name: it is a stray
    // file, not a target without an entry.
    #[test]
    fn only_a_named_file_of_a_crate_is_a_target() {
        let manifest = manifest(&[("a", "../kit/fuzz/a.rs")]);
        let listing = list(&facts(&[
            (MANIFEST_FILE, &manifest),
            ("tools/kit/fuzz/a.rs", ""),
            ("docs/kit/fuzz/b.rs", ""),
            ("docs/kit/fuzz/notes.txt", ""),
            ("tools/kit/fuzz/.rs", ""),
        ]))
        .unwrap();
        assert_eq!(
            printed(&listing),
            [
                "FZ001 tools/kit/fuzz/.rs:1: is neither a fuzz target (fuzz/<target>.rs) nor an \
                 input of a target of this crate (fuzz/corpus/<target>/<file>, \
                 fuzz/regressions/<target>/<file>)"
            ]
        );
        assert_eq!(names(&listing), [("a", "tools/kit/fuzz/a.rs")]);
    }

    // spec: rules:tdd:36
    // Phase plan E0, 2.10: `FZ002` when a regression file "is not replayed
    // by a fast-tier test". The name of another target that begins with
    // this target's name and an underscore does not name this one.
    #[test]
    fn a_longer_target_name_does_not_count_as_the_replay_of_a_shorter_one() {
        let manifest = manifest(&[("a", "../kit/fuzz/a.rs")]);
        let crash = "tools/kit/fuzz/regressions/a/crash-1";
        let corpus = corpus_manifest(&[(crash, ABC)]);
        let listing = list(&facts(&[
            (MANIFEST_FILE, &manifest),
            (CORPUS_FILE, &corpus),
            (REPLAY_FILE, "env!(\"CARGO_BIN_EXE_a_b\")"),
            ("tools/kit/fuzz/a.rs", ""),
            (crash, "abc"),
        ]))
        .unwrap();
        assert_eq!(
            printed(&listing),
            [format!(
                "FZ002 {crash}:1: is not replayed by a test of the fast tier: \
                 tools/fuzz/tests/replay.rs does not name CARGO_BIN_EXE_a"
            )]
        );
    }
}
