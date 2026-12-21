//! The machine-readable part of `docs/resource-ledger.md` and `xtask ledger
//! check`. Phase plan E0, 2.1, 2.10 and 5.2; rules, "Resource accounting".
//!
//! The ledger is a Markdown file a person reads. Five of its sections hold
//! what a program reads as well, each a table with a fixed first line or a
//! list of entries:
//!
//! - `## Measurements`: one row per benchmark and target.
//! - `## Sizes`: stripped binary sizes and the crate counts.
//! - `## Reference times`: times of the reference machine, per phase.
//! - `## Resources`: for each of the nine resources of the rules, what
//!   measures it, or `not-yet <phase>`.
//! - `## Entries for growth`: one `###` heading per entry with its fields
//!   as `- name: text` lines.
//!
//! A counter cell is `-` (nothing measured), a number (a baseline the gate
//! compares with) or `~` and a number (reported, never compared). Nothing
//! in this module touches a file: the callers read the texts.

use crate::error::Finding;
use crate::tiers::Target;
use testkit::bench::Budget;

/// The ledger, relative to the root of the tree.
pub const LEDGER_FILE: &str = "docs/resource-ledger.md";

/// The model of the reference machine (design plan, 3.7).
pub const REFERENCE_MACHINE: &str = "MacBookPro18,2";

/// The least number of runs a reference figure is the median of (design
/// plan, 3.7: "at least 10 runs").
pub const REFERENCE_RUNS: u64 = 10;

/// The first line of the table of measurements.
pub const MEASUREMENTS: [&str; 16] = [
    "benchmark",
    "target",
    "input",
    "profile",
    "runs",
    "machine",
    "toolchain",
    "commit",
    "allocations",
    "peak live bytes",
    "instructions",
    "time ns",
    "budget",
    "per",
    "state",
    "counterpart",
];

/// The first line of the table of sizes.
pub const SIZES: [&str; 10] = [
    "what",
    "target",
    "profile",
    "machine",
    "toolchain",
    "commit",
    "value",
    "budget",
    "per",
    "state",
];

/// The first line of the table of reference times.
pub const REFERENCES: [&str; 8] = [
    "benchmark",
    "phase",
    "machine",
    "profile",
    "power",
    "runs",
    "median ns",
    "commit",
];

/// The first line of the table of resources.
pub const RESOURCES: [&str; 2] = ["resource", "kind"];

/// The nine resources (rules, "Resource accounting", first paragraph), by
/// the names the table of resources uses.
pub const NINE: [&str; 9] = [
    "CPU time",
    "peak resident memory",
    "allocation count",
    "binary size",
    "file I/O",
    "GPU memory",
    "threads",
    "idle wake-ups",
    "dependencies",
];

/// The fields every entry for growth has (rules, "Resource accounting": the
/// four points; design plan 3.7: the reference figures before and after).
pub const ENTRY_FIELDS: [&str; 6] = ["grew", "before", "after", "buys", "considered", "paid"];

/// One counter of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    /// `-`: not measured, or it does not apply.
    Absent,
    /// A number: the recorded baseline, which the gate compares with.
    Gated(u64),
    /// `~` and a number: reported, never compared.
    Reported(u64),
}

/// A place in a phase plan: `E0 5.2` is section 5.2 of
/// `docs/phases/E0-plan.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRef {
    /// The plan's name: the file is `docs/phases/<phase>-plan.md`.
    pub phase: String,
    /// The number of the section.
    pub section: String,
}

/// One row of the table of measurements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The 1-based line of the ledger.
    pub line: usize,
    /// The benchmark's name.
    pub benchmark: String,
    /// The target it was measured on.
    pub target: Target,
    /// The SHA-256 of the input in hexadecimal; none for `tree`, an input
    /// that is the working tree and changes with it.
    pub input: Option<String>,
    /// The build profile.
    pub profile: String,
    /// The number of timed runs.
    pub runs: u64,
    /// The machine.
    pub machine: String,
    /// The toolchain.
    pub toolchain: String,
    /// The commit the tree was at.
    pub commit: String,
    /// Allocation count.
    pub allocations: Cell,
    /// Peak live heap bytes.
    pub peak_live: Cell,
    /// Instructions.
    pub instructions: Cell,
    /// Wall time in nanoseconds.
    pub time_ns: Cell,
    /// The budget.
    pub budget: Budget,
    /// Where the budget was set.
    pub per: Option<PlanRef>,
    /// Whether the figures were measured (`measured`) or not (`estimate`).
    pub measured: bool,
    /// The comparison with MuPDF and PDFium, or why there is none.
    pub counterpart: String,
}

/// One row of the table of sizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizeRow {
    /// The 1-based line of the ledger.
    pub line: usize,
    /// What was measured.
    pub what: String,
    /// The target.
    pub target: Target,
    /// The value: bytes, or a number of crates.
    pub value: Cell,
    /// The bound set in advance.
    pub budget: Option<u64>,
    /// Where it was set.
    pub per: Option<PlanRef>,
    /// Whether the value was measured.
    pub measured: bool,
}

/// One row of the table of reference times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceRow {
    /// The 1-based line of the ledger.
    pub line: usize,
    /// The benchmark's name.
    pub benchmark: String,
    /// The phase at whose end the time was measured.
    pub phase: String,
    /// The machine's model.
    pub machine: String,
    /// The build profile.
    pub profile: String,
    /// `ac` or `battery`.
    pub power: String,
    /// The number of runs.
    pub runs: u64,
    /// Their median, in nanoseconds.
    pub median_ns: u64,
}

/// One entry for growth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The 1-based line of its heading.
    pub line: usize,
    /// The heading.
    pub title: String,
    /// The fields, in file order: name and text.
    pub fields: Vec<(String, String)>,
}

/// What the ledger holds for a program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ledger {
    /// The table of measurements.
    pub rows: Vec<Row>,
    /// The table of sizes.
    pub sizes: Vec<SizeRow>,
    /// The table of reference times.
    pub references: Vec<ReferenceRow>,
    /// The table of resources: line, resource, kind.
    pub resources: Vec<(usize, String, String)>,
    /// The entries for growth.
    pub entries: Vec<Entry>,
}

impl Ledger {
    /// The row of `benchmark` on `target`.
    pub fn row(&self, benchmark: &str, target: Target) -> Option<&Row> {
        self.rows
            .iter()
            .find(|row| row.benchmark == benchmark && row.target == target)
    }

    /// The size row of `what` on `target`.
    pub fn size(&self, what: &str, target: Target) -> Option<&SizeRow> {
        self.sizes
            .iter()
            .find(|row| row.what == what && row.target == target)
    }
}

/// A benchmark file of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchFile {
    /// The benchmark's name: the file's name without `.rs`.
    pub name: String,
    /// The file, relative to the root.
    pub path: String,
}

/// The phase `ledger check --phase` closes, with the crate directories
/// the tree has at its end (`docs/phases/phases.tsv`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closing<'a> {
    /// The phase, as `phases.tsv` names it.
    pub phase: &'a str,
    /// The directories of its crates and of the crates of earlier phases.
    pub crates: &'a [String],
}

impl Closing<'_> {
    /// Whether the benchmark file `path` is in one of the crates.
    fn holds(&self, path: &str) -> bool {
        self.crates.iter().any(|krate| {
            path.strip_prefix(krate.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        })
    }
}

/// A phase plan of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The plan's name: the file is `docs/phases/<phase>-plan.md`.
    pub phase: String,
    /// Its text.
    pub text: String,
}

/// The name of a target in the ledger: the plan's letters.
pub fn target_name(target: Target) -> &'static str {
    match target {
        Target::H => "H",
        Target::R => "R",
        Target::La => "LA",
        Target::Lx => "LX",
    }
}

pub(crate) fn finding(code: &'static str, line: usize, text: String) -> Finding {
    Finding {
        code,
        location: format!("{LEDGER_FILE}:{line}"),
        text,
    }
}

pub(crate) fn number(text: &str) -> Option<u64> {
    // Digits only: `parse` alone would take a sign. An empty text has only
    // digits and is refused by `parse`.
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn cell(text: &str) -> Option<Cell> {
    match text.strip_prefix('~') {
        _ if text == "-" => Some(Cell::Absent),
        Some(reported) => number(reported).map(Cell::Reported),
        None => number(text).map(Cell::Gated),
    }
}

fn target(text: &str) -> Option<Target> {
    Target::ALL
        .into_iter()
        .find(|target| target_name(*target) == text)
}

fn plan_ref(text: &str) -> Result<Option<PlanRef>, String> {
    if text == "-" {
        return Ok(None);
    }
    match text.split_once(' ') {
        // A cell has no blank at either end, so neither part is empty; a
        // third word, or two blanks, leave a blank in the section.
        Some((phase, section)) if !section.contains(' ') => Ok(Some(PlanRef {
            phase: phase.to_string(),
            section: section.to_string(),
        })),
        _ => Err(format!(
            "`per` is {text:?}, not `-` or a plan and a section such as `E0 5.2`"
        )),
    }
}

fn state(text: &str) -> Result<bool, String> {
    match text {
        "measured" => Ok(true),
        "estimate" => Ok(false),
        _ => Err(format!(
            "`state` is {text:?}; a row says `measured` or `estimate`"
        )),
    }
}

fn row_budget(text: &str) -> Result<Budget, String> {
    let mut budget = Budget::default();
    if text == "-" {
        return Ok(budget);
    }
    for part in text.split(", ") {
        let slot = match part.split_once(' ') {
            Some(("allocations", value)) => (&mut budget.allocations, value),
            Some(("peak", value)) => (&mut budget.peak_live, value),
            Some(("instructions", value)) => (&mut budget.instructions, value),
            _ => {
                return Err(format!(
                    "the budget {part:?} names no counter; the gated counters are allocations, peak and instructions"
                ));
            }
        };
        let Some(value) = number(slot.1) else {
            return Err(format!("the budget {part:?} has no number"));
        };
        if slot.0.replace(value).is_some() {
            return Err(format!("the budget names a counter twice: {part:?}"));
        }
    }
    Ok(budget)
}

fn cells(line: &str) -> Option<Vec<&str>> {
    let inner = line.trim().strip_prefix('|')?.strip_suffix('|')?;
    Some(inner.split('|').map(str::trim).collect())
}

fn is_rule(line: &str) -> bool {
    cells(line).is_some_and(|cells| {
        cells
            .iter()
            .all(|cell| cell.len() >= 3 && cell.bytes().all(|byte| byte == b'-'))
    })
}

/// The lines of the section `title` (a `## ` heading), with their numbers;
/// none when the ledger has no such section.
fn section<'a>(text: &'a str, title: &str) -> Option<(usize, Vec<(usize, &'a str)>)> {
    let mut lines = text.lines().enumerate().map(|(i, line)| (i + 1, line));
    let heading = format!("## {title}");
    let (at, _) = lines.find(|(_, line)| line.trim_end() == heading)?;
    Some((
        at,
        lines
            .take_while(|(_, line)| !line.starts_with("## "))
            .collect(),
    ))
}

/// The rows of the table of the section `title` whose first line is
/// `header`: line number and cells. Each row has as many cells as the
/// header; what has not is a finding.
fn table<'a>(
    text: &'a str,
    title: &str,
    header: &[&str],
    findings: &mut Vec<Finding>,
) -> Vec<(usize, Vec<&'a str>)> {
    let Some((at, lines)) = section(text, title) else {
        findings.push(finding(
            "LG001",
            1,
            format!("the ledger has no section `## {title}`"),
        ));
        return Vec::new();
    };
    let mut lines = lines.into_iter();
    if !lines.any(|(_, line)| cells(line).is_some_and(|cells| cells == header)) {
        findings.push(finding(
            "LG001",
            at,
            format!(
                "the section has no table that begins `| {} |`",
                header.join(" | ")
            ),
        ));
        return Vec::new();
    }
    let mut rows = Vec::new();
    for (number, line) in lines {
        let Some(cells) = cells(line) else {
            break;
        };
        if is_rule(line) {
            continue;
        }
        if cells.len() == header.len() && cells.iter().all(|cell| !cell.is_empty()) {
            rows.push((number, cells));
        } else {
            findings.push(finding(
                "LG001",
                number,
                format!(
                    "the row has {} cells of which {} are empty; the table has {} and none is empty",
                    cells.len(),
                    cells.iter().filter(|cell| cell.is_empty()).count(),
                    header.len()
                ),
            ));
        }
    }
    rows
}

fn measurement(line: usize, cells: &[&str]) -> Result<Row, String> {
    let [
        benchmark,
        target_cell,
        input,
        profile,
        runs,
        machine,
        toolchain,
        commit,
        allocations,
        peak_live,
        instructions,
        time_ns,
        budget,
        per,
        state_cell,
        counterpart,
    ] = cells
    else {
        return Err("not sixteen cells".to_string());
    };
    let counter = |name: &str, text: &str| {
        cell(text)
            .ok_or_else(|| format!("`{name}` is {text:?}, not `-`, a number, or `~` and a number"))
    };
    let input = match *input {
        "tree" => None,
        hash if hash.len() == 64
            && hash
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) =>
        {
            Some(hash.to_string())
        }
        other => {
            return Err(format!(
                "`input` is {other:?}, not `tree` or the 64 hexadecimal digits of a SHA-256"
            ));
        }
    };
    Ok(Row {
        line,
        benchmark: benchmark.to_string(),
        target: target(target_cell)
            .ok_or_else(|| format!("`target` is {target_cell:?}, not H, R, LA or LX"))?,
        input,
        profile: profile.to_string(),
        runs: number(runs).ok_or_else(|| format!("`runs` is {runs:?}, not a number"))?,
        machine: machine.to_string(),
        toolchain: toolchain.to_string(),
        commit: commit.to_string(),
        allocations: counter("allocations", allocations)?,
        peak_live: counter("peak live bytes", peak_live)?,
        instructions: counter("instructions", instructions)?,
        time_ns: counter("time ns", time_ns)?,
        budget: row_budget(budget)?,
        per: plan_ref(per)?,
        measured: state(state_cell)?,
        counterpart: counterpart.to_string(),
    })
}

fn size_row(line: usize, cells: &[&str]) -> Result<SizeRow, String> {
    let [
        what,
        target_cell,
        _profile,
        _machine,
        _toolchain,
        _commit,
        value,
        budget,
        per,
        state_cell,
    ] = cells
    else {
        return Err("not ten cells".to_string());
    };
    Ok(SizeRow {
        line,
        what: what.to_string(),
        target: target(target_cell)
            .ok_or_else(|| format!("`target` is {target_cell:?}, not H, R, LA or LX"))?,
        value: cell(value).ok_or_else(|| {
            format!("`value` is {value:?}, not `-`, a number, or `~` and a number")
        })?,
        budget: match *budget {
            "-" => None,
            text => Some(
                number(text).ok_or_else(|| format!("`budget` is {text:?}, not `-` or a number"))?,
            ),
        },
        per: plan_ref(per)?,
        measured: state(state_cell)?,
    })
}

fn reference_row(line: usize, cells: &[&str]) -> Result<ReferenceRow, String> {
    let [
        benchmark,
        phase,
        machine,
        profile,
        power,
        runs,
        median,
        _commit,
    ] = cells
    else {
        return Err("not eight cells".to_string());
    };
    Ok(ReferenceRow {
        line,
        benchmark: benchmark.to_string(),
        phase: phase.to_string(),
        machine: machine.to_string(),
        profile: profile.to_string(),
        power: power.to_string(),
        runs: number(runs).ok_or_else(|| format!("`runs` is {runs:?}, not a number"))?,
        median_ns: number(median)
            .ok_or_else(|| format!("`median ns` is {median:?}, not a number"))?,
    })
}

fn entries(text: &str, findings: &mut Vec<Finding>) -> Vec<Entry> {
    let Some((_, lines)) = section(text, "Entries for growth") else {
        findings.push(finding(
            "LG001",
            1,
            "the ledger has no section `## Entries for growth`".to_string(),
        ));
        return Vec::new();
    };
    let mut entries: Vec<Entry> = Vec::new();
    for (number, line) in lines {
        if let Some(title) = line.strip_prefix("### ") {
            entries.push(Entry {
                line: number,
                title: title.trim().to_string(),
                fields: Vec::new(),
            });
        }
        let Some(entry) = entries.last_mut() else {
            continue;
        };
        if let Some((name, value)) = line
            .strip_prefix("- ")
            .and_then(|item| item.split_once(':'))
        {
            entry
                .fields
                .push((name.to_string(), value.trim().to_string()));
        } else if let (Some(more), Some(last)) = (line.strip_prefix("  "), entry.fields.last_mut())
        {
            // A field goes on in lines indented by two spaces.
            if !last.1.is_empty() {
                last.1.push(' ');
            }
            last.1.push_str(more.trim());
        }
    }
    entries
}

/// Reads the ledger. What cannot be read is a finding `LG001` with its
/// line, and is left out of what is returned.
pub fn parse(text: &str) -> (Ledger, Vec<Finding>) {
    let mut findings = Vec::new();
    let mut ledger = Ledger::default();
    for (line, cells) in table(text, "Measurements", &MEASUREMENTS, &mut findings) {
        match measurement(line, &cells) {
            Ok(row) if ledger.row(&row.benchmark, row.target).is_some() => {
                findings.push(finding(
                    "LG001",
                    line,
                    format!(
                        "a second row for {} on {}",
                        row.benchmark,
                        target_name(row.target)
                    ),
                ));
            }
            Ok(row) => ledger.rows.push(row),
            Err(text) => findings.push(finding("LG001", line, text)),
        }
    }
    for (line, cells) in table(text, "Sizes", &SIZES, &mut findings) {
        match size_row(line, &cells) {
            Ok(row) if ledger.size(&row.what, row.target).is_some() => {
                findings.push(finding(
                    "LG001",
                    line,
                    format!(
                        "a second row for {} on {}",
                        row.what,
                        target_name(row.target)
                    ),
                ));
            }
            Ok(row) => ledger.sizes.push(row),
            Err(text) => findings.push(finding("LG001", line, text)),
        }
    }
    for (line, cells) in table(text, "Reference times", &REFERENCES, &mut findings) {
        match reference_row(line, &cells) {
            Ok(row) => ledger.references.push(row),
            Err(text) => findings.push(finding("LG001", line, text)),
        }
    }
    for (line, cells) in table(text, "Resources", &RESOURCES, &mut findings) {
        if let [resource, kind] = cells.as_slice() {
            ledger
                .resources
                .push((line, resource.to_string(), kind.to_string()));
        }
    }
    ledger.entries = entries(text, &mut findings);
    (ledger, findings)
}

/// Whether `plans` holds the plan and the section `per` names: a heading
/// line of that plan whose first word after the `#`s is the section number.
fn plan_has(plans: &[Plan], per: &PlanRef) -> bool {
    plans
        .iter()
        .filter(|plan| plan.phase == per.phase)
        .any(|plan| {
            plan.text.lines().any(|line| {
                line.starts_with('#')
                    && line.trim_start_matches('#').split_whitespace().next()
                        == Some(per.section.as_str())
            })
        })
}

/// The figures of the program `name` in a comparison, whose parts are
/// separated by `; `: `<name> <ms> ms <KiB> KiB ...` gives the time and
/// the peak resident memory, `<name> none (<reason>)` gives `Some(None)`,
/// and no such part or another form gives `None`.
fn figures(counterpart: &str, name: &str) -> Option<Option<(f64, f64)>> {
    let part = counterpart
        .split("; ")
        .find_map(|part| part.strip_prefix(name)?.strip_prefix(' '))?;
    if part.starts_with("none (") {
        return Some(None);
    }
    let mut words = part.split_whitespace();
    let mut number = |unit: &str| {
        let value = words.next()?.parse::<f64>().ok()?;
        (words.next()? == unit).then_some(value)
    };
    let ms = number("ms")?;
    let kib = number("KiB")?;
    Some(Some((ms, kib)))
}

/// What is wrong with the comparison `counterpart` (rules
/// rules:resources:14 and :15): `MuPDF ...; PDFium ...; ours ...`, each
/// with its figures, an oracle at most without them; and where ours is
/// slower or larger than an oracle, a `see "<title>"` naming one of
/// `entries`.
fn comparison_fault(counterpart: &str, entries: &[Entry]) -> Option<String> {
    let (Some(mupdf), Some(pdfium), Some(Some((ms, kib)))) = (
        figures(counterpart, "MuPDF"),
        figures(counterpart, "PDFium"),
        figures(counterpart, "ours"),
    ) else {
        return Some(format!(
            "the comparison {counterpart:?} is not `MuPDF <ms> ms <KiB> KiB ...; PDFium <ms> ms <KiB> KiB ...; ours <ms> ms <KiB> KiB ...`, an oracle without figures written `none (<reason>)`"
        ));
    };
    let oracles: Vec<(f64, f64)> = [mupdf, pdfium].into_iter().flatten().collect();
    if oracles.is_empty() {
        return Some(format!(
            "the comparison {counterpart:?} has figures of neither MuPDF nor PDFium: write `none: <reason>`"
        ));
    }
    let worse = oracles
        .iter()
        .any(|&(their_ms, their_kib)| ms > their_ms || kib > their_kib);
    let named = counterpart
        .split("see \"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .any(|title| entries.iter().any(|entry| entry.title == title));
    (worse && !named).then(|| {
        "ours is slower or larger than MuPDF or PDFium, and the comparison names no entry under `## Entries for growth` (`see \"<title>\"`)".to_string()
    })
}

fn check_per(
    line: usize,
    has_budget: bool,
    per: Option<&PlanRef>,
    plans: &[Plan],
    findings: &mut Vec<Finding>,
) {
    match per {
        None if has_budget => findings.push(finding(
            "LG004",
            line,
            "the budget names no phase plan it was set in (`per`)".to_string(),
        )),
        Some(per) if !plan_has(plans, per) => findings.push(finding(
            "LG004",
            line,
            format!(
                "docs/phases/{}-plan.md has no section {}",
                per.phase, per.section
            ),
        )),
        _ => {}
    }
}

/// `xtask ledger check`: what is wrong with a ledger that could be read.
///
/// - `LG002`: a benchmark file without a row for H or for LA, or a row
///   without a benchmark file.
/// - `LG003`: an entry for growth without one of its fields, or whose
///   deferred algorithm no phase plan names.
/// - `LG004`: a budget that names no phase plan, a baseline that is no
///   measurement, a gated value where only a reported one can stand, a row
///   without the comparison with MuPDF and PDFium or the reason for none.
/// - `LG005`: the table of resources lacks one of the nine, or says neither
///   what measures it nor `not-yet <phase>`.
/// - `LG006`, with `closing`: a benchmark of the crates the tree has at
///   the end of that phase without a reference time labelled with the
///   phase, or a reference time that was not measured as the design plan
///   (3.7) says.
pub fn check(
    ledger: &Ledger,
    benches: &[BenchFile],
    plans: &[Plan],
    closing: Option<Closing<'_>>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for bench in benches {
        for target in [Target::H, Target::La] {
            if ledger.row(&bench.name, target).is_none() {
                findings.push(Finding {
                    code: "LG002",
                    location: format!("{}:1", bench.path),
                    text: format!(
                        "the benchmark {} has no row for {} in {LEDGER_FILE}",
                        bench.name,
                        target_name(target)
                    ),
                });
            }
        }
    }
    for row in &ledger.rows {
        let line = row.line;
        if !benches.iter().any(|bench| bench.name == row.benchmark) {
            findings.push(finding(
                "LG002",
                line,
                format!("no file `benches/{}.rs` exists", row.benchmark),
            ));
        }
        check_per(
            line,
            row.budget != Budget::default(),
            row.per.as_ref(),
            plans,
            &mut findings,
        );
        let gated = [row.allocations, row.peak_live, row.instructions]
            .iter()
            .any(|cell| matches!(cell, Cell::Gated(_)));
        if gated && !row.measured {
            findings.push(finding(
                "LG004",
                line,
                "a baseline is a measured value; the row says `estimate`".to_string(),
            ));
        }
        if matches!(row.time_ns, Cell::Gated(_)) {
            findings.push(finding(
                "LG004",
                line,
                "a time is reported, not gated: write it with `~`".to_string(),
            ));
        }
        if row.target != Target::La && matches!(row.instructions, Cell::Gated(_)) {
            findings.push(finding(
                "LG004",
                line,
                "instructions are gated under Callgrind on LA only: write them with `~`"
                    .to_string(),
            ));
        }
        let counterpart = row.counterpart.as_str();
        let fault = if counterpart.starts_with("MuPDF ") {
            comparison_fault(counterpart, &ledger.entries)
        } else if counterpart
            .strip_prefix("none: ")
            .is_some_and(|reason| !reason.trim().is_empty())
        {
            None
        } else if let Some(rest) = counterpart.strip_prefix("pending ") {
            let phase = rest.split(|c: char| c == ':' || c.is_whitespace()).next();
            closing
                .as_ref()
                .filter(|closing| phase == Some(closing.phase))
                .map(|closing| {
                    format!(
                        "the comparison is still pending {}, the phase being closed",
                        closing.phase
                    )
                })
        } else {
            Some(format!(
                "`counterpart` is {counterpart:?}, not the comparison (`MuPDF ...`), `pending <phase>` or `none: <reason>`"
            ))
        };
        if let Some(text) = fault {
            findings.push(finding("LG004", line, text));
        }
    }
    for row in &ledger.sizes {
        check_per(
            row.line,
            row.budget.is_some(),
            row.per.as_ref(),
            plans,
            &mut findings,
        );
        if matches!(row.value, Cell::Gated(_)) && !row.measured {
            findings.push(finding(
                "LG004",
                row.line,
                "a baseline is a measured value; the row says `estimate`".to_string(),
            ));
        }
    }
    for entry in &ledger.entries {
        for field in ENTRY_FIELDS {
            let filled = entry
                .fields
                .iter()
                .any(|(name, text)| name == field && !text.is_empty());
            if !filled {
                findings.push(finding(
                    "LG003",
                    entry.line,
                    format!("the entry {:?} does not say `- {field}: ...`", entry.title),
                ));
            }
        }
        for (_, name) in entry.fields.iter().filter(|(field, _)| field == "deferred") {
            if name.is_empty() || !plans.iter().any(|plan| plan.text.contains(name.as_str())) {
                findings.push(finding(
                    "LG003",
                    entry.line,
                    format!(
                        "the entry {:?} defers {name:?}, which no phase plan names",
                        entry.title
                    ),
                ));
            }
        }
    }
    for resource in NINE {
        let kind = ledger
            .resources
            .iter()
            .find(|(_, name, _)| name == resource);
        match kind {
            None => findings.push(finding(
                "LG005",
                1,
                format!("the table of resources has no row for {resource:?}"),
            )),
            Some((line, _, kind)) if kind == "not-yet" || kind == "-" => findings.push(finding(
                "LG005",
                *line,
                format!(
                    "{resource:?} says neither what measures it nor `not-yet <phase>`: {kind:?}"
                ),
            )),
            Some(_) => {}
        }
    }
    if let Some(closing) = closing {
        let phase = closing.phase;
        for bench in benches.iter().filter(|bench| closing.holds(&bench.path)) {
            let row = ledger
                .references
                .iter()
                .find(|row| row.benchmark == bench.name && row.phase == phase);
            let Some(row) = row else {
                findings.push(Finding {
                    code: "LG006",
                    location: format!("{}:1", bench.path),
                    text: format!(
                        "the benchmark {} has no reference time labelled {phase} in {LEDGER_FILE}",
                        bench.name
                    ),
                });
                continue;
            };
            let wrong = if row.machine != REFERENCE_MACHINE {
                Some(format!(
                    "the machine is {}, the reference machine is {REFERENCE_MACHINE}",
                    row.machine
                ))
            } else if row.profile != "release" {
                Some(format!("the profile is {}, not release", row.profile))
            } else if row.power != "ac" {
                Some(format!("the power is {}, not ac", row.power))
            } else if row.runs < REFERENCE_RUNS {
                Some(format!(
                    "{} runs, a reference time is the median of at least {REFERENCE_RUNS}",
                    row.runs
                ))
            } else {
                None
            };
            if let Some(wrong) = wrong {
                findings.push(finding("LG006", row.line, wrong));
            }
        }
    }
    findings
}

/// `LG007`: what grew from the ledger `before` (the one of the last commit)
/// to the ledger `now` without an entry for growth. A gated value that is
/// more than 1 % above the earlier one or is no longer gated, and a budget
/// above the earlier one or taken away, each need an entry of `now` that `before` did not have and whose
/// title names the benchmark or the size (rules, "Resource accounting": "A
/// change that makes any number worse may only be merged with a ledger
/// entry"; phase plan E0, 5.2: "Raising either needs a ledger entry").
pub fn grown(before: &Ledger, now: &Ledger) -> Vec<Finding> {
    let value = |was: Cell, is: Cell| match (was, is) {
        (Cell::Gated(was), Cell::Gated(is)) => testkit::bench::exceeds_baseline(was, is),
        // A baseline that is no longer one holds nothing any more.
        (Cell::Gated(_), _) => true,
        _ => false,
    };
    let budget = |was: Option<u64>, is: Option<u64>| match (was, is) {
        (Some(was), Some(is)) => is > was,
        // A bound that was taken away bounds nothing any more.
        (Some(_), None) => true,
        (None, _) => false,
    };
    let entered = |name: &str| {
        now.entries.iter().any(|entry| {
            entry.title.contains(name) && !before.entries.iter().any(|old| old.title == entry.title)
        })
    };
    let mut findings = Vec::new();
    let mut hold = |line: usize, name: &str, grew: bool| {
        if grew && !entered(name) {
            findings.push(finding(
                "LG007",
                line,
                format!(
                    "a baseline of {name} is more than 1 % above the one of the last commit or is no longer one, or a budget is above it or gone, and no new entry under `## Entries for growth` has {name} in its title"
                ),
            ));
        }
    };
    for row in &now.rows {
        let Some(was) = before.row(&row.benchmark, row.target) else {
            continue;
        };
        let grew = value(was.allocations, row.allocations)
            || value(was.peak_live, row.peak_live)
            || value(was.instructions, row.instructions)
            || budget(was.budget.allocations, row.budget.allocations)
            || budget(was.budget.peak_live, row.budget.peak_live)
            || budget(was.budget.instructions, row.budget.instructions);
        hold(row.line, &row.benchmark, grew);
    }
    for row in &now.sizes {
        let Some(was) = before.size(&row.what, row.target) else {
            continue;
        };
        let grew = value(was.value, row.value) || budget(was.budget, row.budget);
        hold(row.line, &row.what, grew);
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    const MEASUREMENTS_HEAD: &str = "| benchmark | target | input | profile | runs | machine | toolchain | commit | allocations | peak live bytes | instructions | time ns | budget | per | state | counterpart |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n";
    const SIZES_HEAD: &str = "| what | target | profile | machine | toolchain | commit | value | budget | per | state |\n|---|---|---|---|---|---|---|---|---|---|\n";
    const REFERENCES_HEAD: &str = "| benchmark | phase | machine | profile | power | runs | median ns | commit |\n|---|---|---|---|---|---|---|---|\n";

    fn resources() -> String {
        let mut text = String::from("| resource | kind |\n|---|---|\n");
        for (i, resource) in NINE.iter().enumerate() {
            let kind = if i < 4 { "column" } else { "not-yet E1" };
            text.push_str(&format!("| {resource} | {kind} |\n"));
        }
        text
    }

    /// A ledger with the given rows of measurements, sizes, reference
    /// times, and the given entries.
    fn ledger(rows: &str, sizes: &str, references: &str, entries: &str) -> String {
        format!(
            "# Resource ledger\n\n## Measurements\n\nText.\n\n{MEASUREMENTS_HEAD}{rows}\n## Sizes\n\n{SIZES_HEAD}{sizes}\n## Reference times\n\n{REFERENCES_HEAD}{references}\n## Resources\n\n{}\n## Entries for growth\n\n{entries}",
            resources()
        )
    }

    fn row_h() -> String {
        format!(
            "| one | H | {A} | release | 11 | MacBookPro18,2 | 1.100.1 | b3684de | 10000 | 4096 | ~500000 | ~1200 | allocations 12000, peak 8192 | E0 5.2 | measured | none: no PDF functionality |\n"
        )
    }

    fn row_la() -> String {
        format!(
            "| one | LA | {A} | release | 11 | container | 1.100.1 | b3684de | 10000 | 4096 | 480000 | ~1500 | allocations 12000, peak 8192, instructions 600000 | E0 5.2 | measured | none: no PDF functionality |\n"
        )
    }

    fn plans() -> Vec<Plan> {
        vec![Plan {
            phase: "E0".to_string(),
            text:
                "# Plan\n\n### 5.2 Budgets and baselines\n\nThe algorithm radix-tree is deferred.\n"
                    .to_string(),
        }]
    }

    fn benches() -> Vec<BenchFile> {
        vec![BenchFile {
            name: "one".to_string(),
            path: "tools/a/benches/one.rs".to_string(),
        }]
    }

    fn codes(findings: &[Finding]) -> Vec<(&'static str, String)> {
        findings
            .iter()
            .map(|finding| (finding.code, finding.location.clone()))
            .collect()
    }

    fn checked(text: &str, phase: Option<&str>) -> Vec<(&'static str, String)> {
        let (ledger, findings) = parse(text);
        assert_eq!(findings, [], "the ledger is read");
        let crates = ["tools/a".to_string()];
        let closing = phase.map(|phase| Closing {
            phase,
            crates: &crates,
        });
        codes(&check(&ledger, &benches(), &plans(), closing))
    }

    // spec: rules:resources:7 plan:4:35
    // Rules, "Resource accounting": "State measurements honestly: machine,
    // build profile, input, and number of runs." Phase plan E0, exit
    // criterion 11: a ledger row has "budget, baseline, toolchain, commit".
    // Every one of them is a cell of the row; the values are the ones
    // written into the row above.
    #[test]
    fn a_row_of_measurements_is_read_cell_by_cell() {
        let text = ledger(&(row_h() + &row_la()), "", "", "");
        let (ledger, findings) = parse(&text);
        assert_eq!(findings, []);
        assert_eq!(ledger.rows.len(), 2);
        let h = ledger.row("one", Target::H).unwrap();
        assert_eq!(h.line, 9);
        assert_eq!(h.input.as_deref(), Some(A));
        assert_eq!(
            (h.profile.as_str(), h.runs, h.machine.as_str()),
            ("release", 11, "MacBookPro18,2")
        );
        assert_eq!(
            (h.toolchain.as_str(), h.commit.as_str()),
            ("1.100.1", "b3684de")
        );
        assert_eq!(h.allocations, Cell::Gated(10_000));
        assert_eq!(h.peak_live, Cell::Gated(4096));
        assert_eq!(h.instructions, Cell::Reported(500_000));
        assert_eq!(h.time_ns, Cell::Reported(1200));
        assert_eq!(
            h.budget,
            Budget {
                allocations: Some(12_000),
                peak_live: Some(8192),
                instructions: None
            }
        );
        assert_eq!(
            h.per,
            Some(PlanRef {
                phase: "E0".to_string(),
                section: "5.2".to_string()
            })
        );
        assert!(h.measured);
        assert_eq!(h.counterpart, "none: no PDF functionality");
        let la = ledger.row("one", Target::La).unwrap();
        assert_eq!(la.line, 10);
        assert_eq!(la.instructions, Cell::Gated(480_000));
        assert_eq!(la.budget.instructions, Some(600_000));
        assert_eq!(ledger.row("one", Target::R), None);
        assert_eq!(ledger.row("two", Target::H), None);
    }

    // spec: none - the ledger's format is this step's (phase plan E0, 5.3):
    // a size row is found by what it measures and by its target, both.
    #[test]
    fn a_size_row_is_found_by_what_and_target() {
        let sizes = "| xtask | H | release | m | 1.100.1 | c | 1000 | 2097152 | E0 5.2 | measured |\n\
                     | crates | H | - | m | 1.100.1 | c | 7 | 10 | E0 5.2 | measured |\n\
                     | xtask | LA | release | m | 1.100.1 | c | 1100 | 2097152 | E0 5.2 | measured |\n";
        let (ledger, findings) = parse(&ledger(&(row_h() + &row_la()), sizes, "", ""));
        assert_eq!(findings, []);
        let value = |what: &str, target: Target| ledger.size(what, target).map(|row| row.value);
        assert_eq!(value("xtask", Target::H), Some(Cell::Gated(1000)));
        assert_eq!(value("crates", Target::H), Some(Cell::Gated(7)));
        assert_eq!(value("xtask", Target::La), Some(Cell::Gated(1100)));
        assert_eq!(value("crates", Target::La), None);
        assert_eq!(value("xtask", Target::R), None);
        assert_eq!(value("pdf-env", Target::H), None);
    }

    // spec: none - the ledger's format is this step's (phase plan E0, 5.3):
    // a finding says what is wrong in words a person can act on. The row
    // for LA has 16 cells; with its state emptied one of 16 is empty, with
    // a cell added there are 17 and none is empty. A SHA-256 has 64
    // hexadecimal digits; the regression bound is 1 % (design plan, 3.7).
    #[test]
    fn a_finding_says_what_is_wrong_with_the_row() {
        let text_of = |rows: String| {
            let (_, findings) = parse(&ledger(&rows, "", "", ""));
            assert_eq!(findings.len(), 1, "{rows}");
            findings[0].text.clone()
        };
        assert_eq!(
            text_of(row_la().replace("| measured |", "|  |")),
            "the row has 16 cells of which 1 are empty; the table has 16 and none is empty"
        );
        assert_eq!(
            text_of(row_la().replace("| measured |", "| measured | more |")),
            "the row has 17 cells of which 0 are empty; the table has 16 and none is empty"
        );
        assert!(
            text_of(row_la().replace(A, "abc")).ends_with(
                "`input` is \"abc\", not `tree` or the 64 hexadecimal digits of a SHA-256"
            )
        );
        let (before, _) = parse(&ledger(&row_la(), "", "", ""));
        let (now, _) = parse(&ledger(
            &row_la().replace("| 10000 |", "| 10101 |"),
            "",
            "",
            "",
        ));
        let findings = grown(&before, &now);
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].text,
            "a baseline of one is more than 1 % above the one of the last commit or is no longer one, or a budget is above it or gone, and no new entry under `## Entries for growth` has one in its title"
        );
    }

    // spec: none - the ledger's format is this step's (phase plan E0, A14:
    // "ledger format"); a row a program cannot read is a finding with the
    // row's line and never a row silently left out.
    #[test]
    fn a_row_that_cannot_be_read_is_lg001_with_its_line() {
        let good = row_h();
        let bad_rows = [
            good.replace("| H |", "| Q |"),
            good.replace(A, "abc"),
            good.replace("| 11 |", "| eleven |"),
            good.replace("| 10000 |", "| 10,000 |"),
            good.replace("| 4096 |", "| ~ |"),
            good.replace("allocations 12000,", "time 12000,"),
            good.replace("allocations 12000,", "allocations 1, allocations 2,"),
            good.replace("allocations 12000,", "allocations many,"),
            good.replace("| E0 5.2 |", "| E0 |"),
            good.replace("| E0 5.2 |", "| E0 5.2 5.3 |"),
            good.replace("| E0 5.2 |", "| E0  5.2 |"),
            good.replace("| 10000 |", "| +10000 |"),
            good.replace("| 10000 |", "| ~+10000 |"),
            good.replace("| measured |", "| guessed |"),
            good.replace("| measured |", "|  |"),
            good.replace("| measured |", "| measured | more |"),
            good.clone() + &good,
        ];
        for bad in bad_rows {
            let (read, findings) = parse(&ledger(&bad, "", "", ""));
            let last = 8 + bad.lines().count();
            assert_eq!(
                codes(&findings),
                [("LG001", format!("docs/resource-ledger.md:{last}"))],
                "{bad}"
            );
            assert_eq!(read.rows.len(), bad.lines().count() - 1, "{bad}");
        }
        // The same for the two smaller tables.
        let size =
            "| xtask | H | release | m | 1.100.1 | c | 1000 | 2097152 | E0 5.2 | measured |\n";
        for bad in [
            size.replace("| 1000 |", "| big |"),
            size.replace("| 2097152 |", "| 2 MiB |"),
            size.replace("| H |", "| host |"),
            size.to_string() + size,
        ] {
            let (_, findings) = parse(&ledger("", &bad, "", ""));
            assert_eq!(findings.len(), 1, "{bad}");
            assert_eq!(findings[0].code, "LG001", "{bad}");
        }
        let reference = "| one | E0a | MacBookPro18,2 | release | ac | 11 | 1200 | c |\n";
        for bad in [
            reference.replace("| 11 |", "| many |"),
            reference.replace("| 1200 |", "| ~1200 |"),
        ] {
            let (_, findings) = parse(&ledger("", "", &bad, ""));
            assert_eq!(findings.len(), 1, "{bad}");
            assert_eq!(findings[0].code, "LG001", "{bad}");
        }
    }

    // spec: none - the ledger's format is this step's: each of the five
    // sections a program reads must be there, with its table.
    #[test]
    fn a_missing_section_or_table_is_lg001() {
        let whole = ledger(&row_h(), "", "", "");
        for title in [
            "Measurements",
            "Sizes",
            "Reference times",
            "Resources",
            "Entries for growth",
        ] {
            let without = whole.replace(&format!("## {title}\n"), "");
            let (_, findings) = parse(&without);
            assert!(
                findings.iter().any(|finding| finding.code == "LG001"
                    && finding.location == "docs/resource-ledger.md:1"
                    && finding.text == format!("the ledger has no section `## {title}`")),
                "{title}: {findings:?}"
            );
        }
        let without = whole.replace("| what | target |", "| which | target |");
        let (_, findings) = parse(&without);
        assert_eq!(
            codes(&findings),
            [("LG001", "docs/resource-ledger.md:11".to_string())]
        );
    }

    // spec: rules:resources:1 plan:4:35 plan:3.14:5
    // Rules, "Resource accounting": "Every hot path has a benchmark that
    // records time, peak memory and allocation count on fixed input.
    // Results are stored in `docs/resource-ledger.md`, one row per
    // benchmark". Phase plan E0, 2.10: "`xtask ledger check` fails when a
    // bench file has no ledger row"; exit criterion 11: "a ledger row for H
    // and LA".
    #[test]
    fn a_bench_file_without_a_row_for_h_and_la_is_lg002() {
        let both = ledger(&(row_h() + &row_la()), "", "", "");
        assert_eq!(checked(&both, None), []);
        let file = "tools/a/benches/one.rs:1".to_string();
        assert_eq!(
            checked(&ledger(&row_h(), "", "", ""), None),
            [("LG002", file.clone())]
        );
        assert_eq!(
            checked(&ledger(&row_la(), "", "", ""), None),
            [("LG002", file.clone())]
        );
        assert_eq!(
            checked(&ledger("", "", "", ""), None),
            [("LG002", file.clone()), ("LG002", file)]
        );
        // And a row whose benchmark no longer exists.
        let stale = row_h().replace("| one |", "| gone |");
        assert_eq!(
            checked(&ledger(&(row_h() + &row_la() + &stale), "", "", ""), None),
            [("LG002", "docs/resource-ledger.md:11".to_string())]
        );
    }

    // spec: plan:3.7:23
    // Design plan, 3.7: "A budget is set in advance in the phase plan; a
    // baseline is the first measured value": a budget without a reference
    // to the phase plan, or to a section the plan does not have, and a
    // baseline on a row that says `estimate`, are rejected.
    #[test]
    fn a_budget_without_its_plan_or_a_baseline_without_a_measurement_is_lg004() {
        let at = |line: usize| vec![("LG004", format!("docs/resource-ledger.md:{line}"))];
        let rows = |h: String| ledger(&(h + &row_la()), "", "", "");
        assert_eq!(
            checked(&rows(row_h().replace("| E0 5.2 |", "| - |")), None),
            at(9)
        );
        assert_eq!(
            checked(&rows(row_h().replace("| E0 5.2 |", "| E0 5.3 |")), None),
            at(9)
        );
        assert_eq!(
            checked(&rows(row_h().replace("| E0 5.2 |", "| E7 5.2 |")), None),
            at(9)
        );
        assert_eq!(
            checked(&rows(row_h().replace("| measured |", "| estimate |")), None),
            at(9)
        );
        // One bound is a budget as much as three are.
        for one in ["allocations 12000", "peak 8192", "instructions 900000"] {
            let row = row_h()
                .replace("allocations 12000, peak 8192", one)
                .replace("| E0 5.2 |", "| - |");
            assert_eq!(checked(&rows(row), None), at(9), "{one}");
        }
        // Without a budget no plan is needed; without a baseline an
        // estimate may stand.
        let free = row_h()
            .replace("allocations 12000, peak 8192", "-")
            .replace("| E0 5.2 |", "| - |");
        assert_eq!(checked(&rows(free), None), []);
        let estimate = row_h()
            .replace("| 10000 | 4096 |", "| ~10000 | - |")
            .replace("| measured |", "| estimate |");
        assert_eq!(checked(&rows(estimate), None), []);
        // The same for a size.
        let size =
            "| xtask | H | release | m | 1.100.1 | c | 1000 | 2097152 | E0 5.2 | measured |\n";
        let sizes = |row: String| ledger(&(row_h() + &row_la()), &row, "", "");
        assert_eq!(checked(&sizes(size.to_string()), None), []);
        assert_eq!(
            checked(&sizes(size.replace("| E0 5.2 |", "| - |")), None),
            at(16)
        );
        assert_eq!(
            checked(&sizes(size.replace("| E0 5.2 |", "| E0 9.9 |")), None),
            at(16)
        );
        assert_eq!(
            checked(&sizes(size.replace("| measured |", "| estimate |")), None),
            at(16)
        );
    }

    // spec: rules:resources:8
    // Rules, "Resource accounting": "A number that was not measured is
    // called an estimate." A row says one of the two words; a row that says
    // neither is not read.
    #[test]
    fn a_row_says_measured_or_estimate() {
        for (word, measured) in [("measured", true), ("estimate", false)] {
            let row = row_h()
                .replace("| 10000 | 4096 |", "| ~10000 | ~4096 |")
                .replace("| measured |", &format!("| {word} |"));
            let (read, findings) = parse(&ledger(&row, "", "", ""));
            assert_eq!(findings, []);
            assert_eq!(read.rows[0].measured, measured);
        }
        let (read, findings) = parse(&ledger(
            &row_h().replace("| measured |", "| - |"),
            "",
            "",
            "",
        ));
        assert_eq!(read.rows, []);
        assert_eq!(
            findings[0].text,
            "`state` is \"-\"; a row says `measured` or `estimate`"
        );
    }

    // spec: rules:resources:17
    // Rules, "Resource accounting": "Times, resident memory and macOS
    // instruction counts are reported, not gated." A time or an instruction
    // count outside LA that is written as a baseline is a finding; with `~`
    // it is not.
    #[test]
    fn a_time_or_a_macos_instruction_count_cannot_be_a_baseline() {
        let at = |line: usize| vec![("LG004", format!("docs/resource-ledger.md:{line}"))];
        let rows = |h: String, la: String| ledger(&(h + &la), "", "", "");
        assert_eq!(checked(&rows(row_h(), row_la()), None), []);
        assert_eq!(
            checked(
                &rows(row_h().replace("| ~500000 |", "| 500000 |"), row_la()),
                None
            ),
            at(9)
        );
        assert_eq!(
            checked(
                &rows(row_h().replace("| ~1200 |", "| 1200 |"), row_la()),
                None
            ),
            at(9)
        );
        assert_eq!(
            checked(
                &rows(row_h(), row_la().replace("| ~1500 |", "| 1500 |")),
                None
            ),
            at(10)
        );
    }

    // spec: none - phase plan E0, 5.2: "the comparison with MuPDF and
    // PDFium does not apply to any E0 number, and the ledger says so in
    // each row". (The rule that a row needs the comparison or the reason is
    // rules:resources:14, a row of E0b.)
    #[test]
    fn a_row_without_the_comparison_or_the_reason_for_none_is_lg004() {
        let at = vec![("LG004", "docs/resource-ledger.md:9".to_string())];
        let rows = |h: String| ledger(&(h + &row_la()), "", "", "");
        let with = |text: &str| row_h().replace("| none: no PDF functionality |", text);
        assert_eq!(checked(&rows(with("| none |")), None), at);
        assert_eq!(checked(&rows(with("| none: |")), None), at);
        assert_eq!(checked(&rows(with("| n/a |")), None), at);
        assert_eq!(checked(&rows(with("| pending E0b |")), None), []);
        assert_eq!(
            checked(
                &rows(with(
                    "| MuPDF 12 ms 900 KiB; PDFium 14 ms 950 KiB; ours 11 ms 800 KiB |"
                )),
                None
            ),
            []
        );
    }

    /// The codes at the line of the H row (9) when its counterpart is
    /// `counterpart`, with `entries` under "Entries for growth".
    fn counterpart_codes(
        counterpart: &str,
        entries: &str,
        phase: Option<&str>,
    ) -> Vec<&'static str> {
        let h = row_h().replace(
            "| none: no PDF functionality |",
            &format!("| {counterpart} |"),
        );
        checked(&ledger(&(h + &row_la()), "", "", entries), phase)
            .into_iter()
            .filter(|(_, at)| at == "docs/resource-ledger.md:9")
            .map(|(code, _)| code)
            .collect()
    }

    // spec: rules:resources:14
    // Rules, "Resource accounting": "Compare against MuPDF and PDFium on
    // the same input whenever a benchmark is added." A comparison gives the
    // time and the peak resident memory of each program and of ours (E1
    // plan 4.8: "for time and peak RSS"), or for one oracle the reason it
    // has no figures; a cell that only names the oracles, or lacks our
    // figures, or has no oracle with figures, is no comparison.
    #[test]
    fn a_comparison_gives_time_and_peak_memory_of_each_program() {
        let lg004 = vec!["LG004"];
        for good in [
            "MuPDF 12 ms 900 KiB (mutool show); PDFium 14.5 ms 950 KiB; ours 11.2 ms 800 KiB",
            "MuPDF 12 ms 900 KiB; PDFium none (no program prints objects); ours 11 ms 800 KiB",
        ] {
            assert_eq!(
                counterpart_codes(good, "", None),
                Vec::<&str>::new(),
                "{good}"
            );
        }
        for bad in [
            "MuPDF 12 ms, PDFium 14 ms",
            "MuPDF 12 ms 900 KiB; PDFium 14 ms 950 KiB",
            "MuPDF 12 ms 900 KiB; PDFium 14 ms 950 KiB; ours 11 ms",
            "MuPDF 12 ms 900 MiB; PDFium 14 ms 950 KiB; ours 11 ms 800 KiB",
            "MuPDF none (a); PDFium none (b); ours 11 ms 800 KiB",
            "MuPDF 12 ms 900 KiB; ours 11 ms 800 KiB",
        ] {
            assert_eq!(counterpart_codes(bad, "", None), lg004, "{bad}");
        }
    }

    // spec: rules:resources:14
    // Rules, "Resource accounting": compare "whenever a benchmark is
    // added"; E1 plan, rules:resources:14/15 row: "a `pending <phase>`
    // names a phase that is not closed". When phase E1 is closed, a row
    // still `pending E1` is LG004; `pending E2` is not, and neither is
    // `pending E1` while no phase is being closed.
    #[test]
    fn a_comparison_pending_the_phase_being_closed_is_lg004() {
        let pending = |text: &str, phase| counterpart_codes(text, "", phase);
        assert_eq!(
            pending("pending E1: left for the E1 gate", Some("E1")),
            ["LG004"]
        );
        assert_eq!(pending("pending E1", Some("E1")), ["LG004"]);
        assert_eq!(pending("pending E2: later", Some("E1")), Vec::<&str>::new());
        assert_eq!(pending("pending E1: later", None), Vec::<&str>::new());
        assert_eq!(pending("pending E10", Some("E1")), Vec::<&str>::new());
    }

    // spec: rules:resources:15
    // Rules, "Resource accounting": "Being slower or larger than either
    // needs the same kind of ledger entry." Our time or our peak memory
    // above that of MuPDF or of PDFium needs `see "<title>"` naming an
    // entry under "Entries for growth"; equal or below needs none.
    #[test]
    fn slower_or_larger_than_an_oracle_names_an_entry() {
        let entry = "### json peak\n\n- grew: x\n- before: x\n- after: x\n- buys: x\n- considered: x\n- paid: x\n";
        let none = Vec::<&str>::new();
        let equal = "MuPDF 12 ms 900 KiB; PDFium 14 ms 950 KiB; ours 12 ms 900 KiB";
        assert_eq!(counterpart_codes(equal, "", None), none);
        for worse in [
            "MuPDF 12 ms 900 KiB; PDFium 14 ms 950 KiB; ours 12.1 ms 800 KiB",
            "MuPDF 12 ms 900 KiB; PDFium 14 ms 950 KiB; ours 11 ms 901 KiB",
            "MuPDF 15 ms 990 KiB; PDFium 14 ms 950 KiB; ours 14.5 ms 800 KiB",
            "MuPDF 15 ms 990 KiB; PDFium 14 ms 950 KiB; ours 11 ms 960 KiB",
        ] {
            assert_eq!(counterpart_codes(worse, "", None), ["LG004"], "{worse}");
            let named = format!("{worse}; see \"json peak\"");
            assert_eq!(counterpart_codes(&named, entry, None), none, "{named}");
            let unknown = format!("{worse}; see \"other\"");
            assert_eq!(
                counterpart_codes(&unknown, entry, None),
                ["LG004"],
                "{unknown}"
            );
        }
    }

    const ENTRY: &str = "### json peak\n\n- grew: peak live bytes of json_parse_1mib, by 3 %\n- before: 100\n- after: 103\n- buys: line numbers in errors\n- considered: a side table, which costs\n  more than it saves\n- paid: always\n";

    // spec: rules:resources:3 rules:resources:4 rules:resources:5 rules:resources:6 plan:3.7:22
    // Rules, "Resource accounting": a ledger entry "states: 1. what grew,
    // by how much, measured before and after on the same machine 2. what
    // the growth buys 3. which cheaper algorithms and data structures were
    // considered ... 4. whether the cost is paid always or only when the
    // feature is used". Design plan, 3.7: times are re-measured "before any
    // ledger entry". An entry without one of the six fields is rejected,
    // once per field.
    #[test]
    fn an_entry_for_growth_without_one_of_its_fields_is_lg003() {
        let rows = row_h() + &row_la();
        let (read, findings) = parse(&ledger(&rows, "", "", ENTRY));
        assert_eq!(findings, []);
        assert_eq!(read.entries.len(), 1);
        assert_eq!(read.entries[0].title, "json peak");
        assert_eq!(read.entries[0].line, 38);
        assert_eq!(
            read.entries[0].fields[4],
            (
                "considered".to_string(),
                "a side table, which costs more than it saves".to_string()
            )
        );
        assert_eq!(checked(&ledger(&rows, "", "", ENTRY), None), []);
        for field in ENTRY_FIELDS {
            let start = ENTRY.find(&format!("- {field}:")).unwrap();
            let end = start
                + ENTRY[start..]
                    .find("\n- ")
                    .map_or(ENTRY.len() - start, |n| n + 1);
            let without = format!("{}{}", &ENTRY[..start], &ENTRY[end..]);
            let found = check(
                &parse(&ledger(&rows, "", "", &without)).0,
                &benches(),
                &plans(),
                None,
            );
            assert_eq!(
                codes(&found),
                [("LG003", "docs/resource-ledger.md:38".to_string())]
            );
            assert_eq!(
                found[0].text,
                format!("the entry \"json peak\" does not say `- {field}: ...`")
            );
            // A field that is there but says nothing counts as missing.
            let empty = ENTRY.replace(&ENTRY[start..end], &format!("- {field}:\n"));
            assert_eq!(
                checked(&ledger(&rows, "", "", &empty), None),
                [("LG003", "docs/resource-ledger.md:38".to_string())],
                "{field}"
            );
        }
        // Two entries: each is judged by itself.
        let two = format!("{ENTRY}\n### second\n\n- grew: x\n");
        assert_eq!(checked(&ledger(&rows, "", "", &two), None).len(), 5);
    }

    // spec: rules:resources:11
    // Rules, "Resource accounting": "If a better algorithm exists but is
    // deferred, the entry says so, names it, and a tracking note goes into
    // the phase plan."
    #[test]
    fn a_deferred_algorithm_that_no_phase_plan_names_is_lg003() {
        let rows = row_h() + &row_la();
        let named = format!("{ENTRY}- deferred: radix-tree\n");
        assert_eq!(checked(&ledger(&rows, "", "", &named), None), []);
        let unnamed = format!("{ENTRY}- deferred: skip-list\n");
        assert_eq!(
            checked(&ledger(&rows, "", "", &unnamed), None),
            [("LG003", "docs/resource-ledger.md:38".to_string())]
        );
        let empty = format!("{ENTRY}- deferred:\n");
        assert_eq!(
            checked(&ledger(&rows, "", "", &empty), None),
            [("LG003", "docs/resource-ledger.md:38".to_string())]
        );
    }

    // spec: rules:resources:9
    // Rules, "Resource accounting": "Resources are: CPU time, peak resident
    // memory, allocation count, binary size, file I/O, GPU memory, threads,
    // idle wake-ups, and dependencies." The ledger has a kind for each of
    // the nine.
    #[test]
    fn the_table_of_resources_names_all_nine() {
        assert_eq!(NINE.len(), 9);
        let whole = ledger(&(row_h() + &row_la()), "", "", "");
        assert_eq!(checked(&whole, None), []);
        for (i, resource) in NINE.iter().enumerate() {
            let kind = if i < 4 { "column" } else { "not-yet E1" };
            let line = format!("| {resource} | {kind} |\n");
            assert!(whole.contains(&line));
            assert_eq!(
                checked(&whole.replace(&line, ""), None),
                [("LG005", "docs/resource-ledger.md:1".to_string())],
                "{resource}"
            );
            assert_eq!(
                checked(
                    &whole.replace(&line, &format!("| {resource} | not-yet |\n")),
                    None
                ),
                [("LG005", format!("docs/resource-ledger.md:{}", 26 + i))],
                "{resource}"
            );
        }
    }

    // spec: plan:3.7:8
    // Design plan, 3.7: "Absolute times are re-measured on the reference
    // machine at the end of each phase". `ledger check --phase <p>` wants a
    // reference time labelled `<p>` for every benchmark, measured as 3.7
    // says: "MacBookPro18,2 ..., release profile, power connected, at least
    // 10 runs".
    #[test]
    fn closing_a_phase_needs_a_reference_time_for_every_benchmark() {
        let rows = row_h() + &row_la();
        let reference = "| one | E0a | MacBookPro18,2 | release | ac | 10 | 1200 | c |\n";
        let with = |references: &str| ledger(&rows, "", references, "");
        let file = vec![("LG006", "tools/a/benches/one.rs:1".to_string())];
        let row = vec![("LG006", "docs/resource-ledger.md:21".to_string())];
        assert_eq!(checked(&with(reference), Some("E0a")), []);
        // Without `--phase` nothing is asked.
        assert_eq!(checked(&with(""), None), []);
        assert_eq!(checked(&with(""), Some("E0a")), file);
        // A time of another phase or another benchmark does not count.
        assert_eq!(checked(&with(reference), Some("E0b")), file);
        assert_eq!(
            checked(&with(&reference.replace("| one |", "| two |")), Some("E0a")),
            file
        );
        // Nor does one that was not measured as 3.7 says.
        for bad in [
            reference.replace("MacBookPro18,2", "MacBookPro18,1"),
            reference.replace("| release |", "| debug |"),
            reference.replace("| ac |", "| battery |"),
            reference.replace("| 10 |", "| 9 |"),
        ] {
            assert_eq!(checked(&with(&bad), Some("E0a")), row, "{bad}");
        }
        assert_eq!(
            checked(&with(&reference.replace("| 10 |", "| 11 |")), Some("E0a")),
            []
        );
    }

    // spec: plan:3.7:8
    // Design plan, 3.7: "Absolute times are re-measured on the reference
    // machine at the end of each phase". The benchmarks asked for are those
    // of the crates the tree has at the phase's end; `one` is in
    // `tools/a`, so a phase whose crates are others asks nothing of it, and
    // a crate is a whole directory, not a prefix of a name.
    #[test]
    fn closing_a_phase_judges_only_the_benchmarks_of_its_crates() {
        let (ledger, findings) = parse(&ledger(&(row_h() + &row_la()), "", "", ""));
        assert_eq!(findings, []);
        let judged = |crates: &[&str]| {
            let crates: Vec<String> = crates.iter().map(|c| (*c).to_string()).collect();
            let closing = Closing {
                phase: "E0a",
                crates: &crates,
            };
            codes(&check(&ledger, &benches(), &plans(), Some(closing)))
        };
        let file = vec![("LG006", "tools/a/benches/one.rs:1".to_string())];
        assert_eq!(judged(&["tools/a"]), file);
        assert_eq!(judged(&["tools/z", "tools/a"]), file);
        assert_eq!(judged(&["tools/b"]), []);
        assert_eq!(judged(&[]), []);
        assert_eq!(judged(&["tools/"]), []);
        assert_eq!(judged(&["tools/a/benches/one.rs"]), []);
        // `tools/ab` is not `tools/a`, nor the other way round.
        let other = vec![BenchFile {
            name: "one".to_string(),
            path: "tools/ab/benches/one.rs".to_string(),
        }];
        let crates = ["tools/a".to_string()];
        let closing = Closing {
            phase: "E0a",
            crates: &crates,
        };
        assert_eq!(codes(&check(&ledger, &other, &plans(), Some(closing))), []);
    }
    const GROWTH: &str = "### one: a second table\n\n- grew: allocations\n- before: 10000\n- after: 10101\n- buys: a table\n- considered: none\n- paid: always\n";

    // spec: rules:resources:10
    // Rules, "Resource accounting": "A change that makes any number worse
    // may only be merged with a ledger entry". Phase plan E0, 5.2: a
    // baseline may be exceeded by 1 %, and "Raising either needs a ledger
    // entry". The baseline of the rows above is 10,000 allocations: 10,100
    // is inside the 1 %, 10,101 is outside; the budget is 12,000.
    #[test]
    fn a_number_that_grew_without_an_entry_is_lg007() {
        let read = |text: String| {
            let (ledger, findings) = parse(&text);
            assert_eq!(findings, []);
            ledger
        };
        let rows = row_h() + &row_la();
        let size =
            "| xtask | H | release | m | 1.100.1 | b3684de | 1000 | 2000 | E0 5.2 | measured |\n";
        let before = read(ledger(&rows, size, "", ""));
        let grown_to = |from: &str, to: &str, entries: &str| {
            let now = read(ledger(
                &rows.replacen(from, to, 1),
                &size.replacen(from, to, 1),
                "",
                entries,
            ));
            codes(&grown(&before, &now))
        };
        let at = |line: usize| vec![("LG007", format!("docs/resource-ledger.md:{line}"))];
        // The row for H is line 9 of the ledger, the one for LA line 10,
        // the size line 16.
        assert_eq!(grown_to("| 10000 |", "| 10100 |", ""), []);
        assert_eq!(grown_to("| 10000 |", "| 10101 |", ""), at(9));
        assert_eq!(grown_to("| 4096 |", "| 4137 |", ""), at(9));
        assert_eq!(grown_to("| 480000 |", "| 484801 |", ""), at(10));
        assert_eq!(grown_to("| 480000 |", "| 484800 |", ""), []);
        assert_eq!(grown_to("| 1000 |", "| 1011 |", ""), at(16));
        // A value that fell, and one that is reported, need nothing.
        assert_eq!(grown_to("| 10000 |", "| 9000 |", ""), []);
        assert_eq!(grown_to("| ~500000 |", "| ~900000 |", ""), []);
        // A budget that was raised.
        assert_eq!(
            grown_to("allocations 12000", "allocations 12001", ""),
            at(9)
        );
        assert_eq!(grown_to("peak 8192", "peak 8193", ""), at(9));
        assert_eq!(
            grown_to("instructions 600000", "instructions 600001", ""),
            at(10)
        );
        assert_eq!(grown_to("| 2000 |", "| 2001 |", ""), at(16));
        // A budget that was taken away bounds nothing any more.
        assert_eq!(grown_to("| 2000 | E0 5.2 |", "| - | - |", ""), at(16));
        assert_eq!(
            grown_to("allocations 12000, peak 8192 |", "peak 8192 |", ""),
            at(9)
        );
        // A baseline that is no longer held against anything: written as
        // reported, or taken out.
        assert_eq!(grown_to("| 10000 |", "| ~10000 |", ""), at(9));
        assert_eq!(grown_to("| 480000 |", "| - |", ""), at(10));
        assert_eq!(grown_to("| 1000 |", "| ~1000 |", ""), at(16));
        // A reported value that becomes a baseline is a first baseline.
        assert_eq!(grown_to("| ~500000 |", "| 500000 |", ""), []);
        // With a new entry that names the benchmark nothing is found; an
        // entry for another benchmark does not help.
        assert_eq!(grown_to("| 10000 |", "| 10101 |", GROWTH), []);
        assert_eq!(
            grown_to("| 10000 |", "| 10101 |", &GROWTH.replace("one:", "two:")),
            at(9)
        );
        // An entry the earlier ledger had already is not one for this
        // change.
        let old = read(ledger(&rows, size, "", GROWTH));
        let now = read(ledger(
            &rows.replacen("| 10000 |", "| 10101 |", 1),
            size,
            "",
            GROWTH,
        ));
        assert_eq!(codes(&grown(&old, &now)), at(9));
        // A row the earlier ledger did not have is a first baseline.
        let first = read(ledger("", "", "", ""));
        assert_eq!(codes(&grown(&first, &before)), []);
    }

    // spec: none - the ledger's format is this step's (phase plan E0, 5.3):
    // its tables are Markdown tables, whose rule line below the header is
    // cells of at least three `-` each.
    #[test]
    fn a_rule_line_has_three_dashes_or_more_per_cell() {
        assert!(is_rule("|---|----|"));
        assert!(!is_rule("|---|--|"));
        assert!(!is_rule("|---| |"));
        assert!(!is_rule("|---|-x-|"));
    }

    // spec: rules:resources:15
    // Rules, "Resource accounting": "Being slower or larger than either
    // needs the same kind of ledger entry." Only a title after `see "`
    // names an entry; a quotation mark elsewhere in the comparison does
    // not.
    #[test]
    fn only_see_names_an_entry() {
        let entries = [Entry {
            line: 1,
            title: "MuPDF none (a".to_string(),
            fields: Vec::new(),
        }];
        let worse = "MuPDF none (a\"b); PDFium 14 ms 950 KiB; ours 15 ms 900 KiB";
        assert!(comparison_fault(worse, &entries).is_some());
        let named = format!("{worse}; see \"MuPDF none (a\"");
        assert_eq!(comparison_fault(&named, &entries), None);
    }
}
