//! What `xtask bench` and `xtask size` decide. Phase plan E0, 2.1, 5.1 and
//! 5.2. Nothing here touches a file or a process: the figures come from
//! [`crate::bench_run`], the stored values from [`crate::ledger`].
//!
//! The findings:
//!
//! - `BN001`: a gated counter is more than 1 % above its recorded baseline.
//! - `BN002`: a gated counter is above its budget, whatever the history.
//! - `BN003`: two runs of one benchmark under Callgrind counted different
//!   numbers of instructions.
//! - `BN004`: the input a benchmark ran on is not the one its row pins.
//! - `BN005`: there is nothing to compare with: no row, or the budget of
//!   the row is not the one the benchmark was built with.

use crate::error::{Finding, XtaskError};
use crate::ledger::{
    Cell, Ledger, REFERENCE_MACHINE, REFERENCE_RUNS, Row, SizeRow, finding, number, target_name,
};
use crate::tiers::Target;
use testkit::bench::{Budget, Report, exceeds_baseline};
use testkit::json::{self, Document, Value};

/// The two crate counts of the lock file (phase plan E0, 5.1 and 5.2).
pub const CRATES_ALL: &str = "crates";
/// See [`CRATES_ALL`].
pub const CRATES_EXTERNAL: &str = "crates-external";

/// Holds one measured value against its row: `BN002` when it is above the
/// budget, `BN001` when it is more than 1 % above a gated baseline. A
/// reported or absent baseline compares with nothing.
pub fn judge(
    what: &str,
    line: usize,
    baseline: Cell,
    budget: Option<u64>,
    measured: u64,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    if let Some(budget) = budget.filter(|budget| measured > *budget) {
        findings.push(finding(
            "BN002",
            line,
            format!("{what} is {measured}, the budget is {budget}"),
        ));
    }
    if let Cell::Gated(baseline) = baseline
        && exceeds_baseline(baseline, measured)
    {
        findings.push(finding(
            "BN001",
            line,
            format!("{what} is {measured}, more than 1 % above the baseline {baseline}"),
        ));
    }
    findings
}

/// Holds the report of one benchmark, and its instruction count under
/// Callgrind if there is one, against its row.
pub fn compare(row: &Row, report: &Report, callgrind: Option<u64>) -> Vec<Finding> {
    let name = &report.name;
    let mut findings = Vec::new();
    let budget = &row.budget;
    let built = &report.budget;
    if budget != built {
        findings.push(finding(
            "BN005",
            row.line,
            format!(
                "the budget of the row is not the one {name} was built with (allocations {:?}, peak {:?}, instructions {:?})",
                built.allocations, built.peak_live, built.instructions
            ),
        ));
    }
    // A baseline was measured on the pinned input and says nothing about
    // another; the budget holds for whatever was run.
    let pinned = row
        .input
        .as_ref()
        .is_none_or(|input| *input == report.input);
    if !pinned {
        findings.push(finding(
            "BN004",
            row.line,
            format!(
                "{name} ran on the input {}, the row pins another",
                report.input
            ),
        ));
    }
    let baseline = |cell: Cell| if pinned { cell } else { Cell::Absent };
    findings.extend(counters(
        report,
        callgrind,
        row.line,
        budget,
        [
            baseline(row.allocations),
            baseline(row.peak_live),
            baseline(row.instructions),
        ],
    ));
    findings
}

/// Holds the counters of `report`, and the instruction count under
/// Callgrind if there is one, to `budget` and to the baselines given in the
/// order allocations, peak live bytes, instructions.
fn counters(
    report: &Report,
    callgrind: Option<u64>,
    line: usize,
    budget: &Budget,
    [allocations, peak_live, instructions]: [Cell; 3],
) -> Vec<Finding> {
    let name = &report.name;
    let mut findings = judge(
        &format!("{name}: allocations"),
        line,
        allocations,
        budget.allocations,
        report.allocations,
    );
    findings.extend(judge(
        &format!("{name}: peak live bytes"),
        line,
        peak_live,
        budget.peak_live,
        report.peak_live,
    ));
    if let Some(counted) = callgrind {
        findings.extend(judge(
            &format!("{name}: instructions"),
            line,
            instructions,
            budget.instructions,
            counted,
        ));
    }
    findings
}

/// What `--record` holds a benchmark to (decision U17-E1): `BN002` for each
/// counter above the budget the benchmark was built with, the instruction
/// count included when Callgrind counted one. `line` is the row's line, or
/// 1 when the ledger has no row yet. Baselines are not consulted: a new
/// baseline is what `--record` is for.
pub fn over_budget(report: &Report, callgrind: Option<u64>, line: usize) -> Vec<Finding> {
    counters(report, callgrind, line, &report.budget, [Cell::Absent; 3])
}

/// What `--record` holds a size or crate count to: `BN002` above the
/// budget of its row (decision U17-E1).
pub fn size_over_budget(row: &SizeRow, measured: u64) -> Vec<Finding> {
    judge(&row.what, row.line, Cell::Absent, row.budget, measured)
}

/// Holds a measured size or crate count against its row.
pub fn compare_size(row: &SizeRow, measured: u64) -> Vec<Finding> {
    judge(&row.what, row.line, row.value, row.budget, measured)
}

/// The finding for something measured on `target` that the ledger has no
/// row for.
pub fn no_row(what: &str, target: Target) -> Finding {
    finding(
        "BN005",
        1,
        format!("no row for {what} on {}", target_name(target)),
    )
}

/// Whether `xtask bench` runs a benchmark under Callgrind on LA, given its
/// row; `record` for `--record`, else `--compare` (phase plan E0, 5.3).
///
/// Both run it for a row with an instruction baseline or budget. A row
/// with `-` for instructions and no instruction budget declares that the
/// benchmark has no repeatable count (it hands work between threads, and
/// under Callgrind their interleaving differs from run to run); neither
/// mode runs it, so `--record` does not end with `BN003` for it. `--record`
/// alone runs it for a benchmark without a row, which is then held to
/// `BN003` until a person has written the row, and for a reported count,
/// which it prints.
pub fn under_callgrind(row: Option<&Row>, record: bool) -> bool {
    match row {
        None => record,
        Some(row) => {
            row.budget.instructions.is_some()
                || match row.instructions {
                    Cell::Gated(_) => true,
                    Cell::Reported(_) => record,
                    Cell::Absent => false,
                }
        }
    }
}

/// The instructions of `calls` calls of a workload (phase plan E0, 5.1):
/// the benchmark ran twice with `calls` calls (`once`) and twice with
/// double that (`twice`), and what the second pair counted more is the
/// workload's alone, without the start of the program. Two runs of a pair
/// that differ are `BN003`.
pub fn callgrind_instructions(
    name: &str,
    line: usize,
    once: [u64; 2],
    twice: [u64; 2],
) -> Result<u64, Finding> {
    let [a, b] = once;
    let [c, d] = twice;
    if a != b || c != d {
        return Err(finding(
            "BN003",
            line,
            format!(
                "{name} is not deterministic under Callgrind: {a} and {b} instructions, with twice the calls {c} and {d}"
            ),
        ));
    }
    c.checked_sub(a).ok_or_else(|| {
        finding(
            "BN003",
            line,
            format!("{name}: twice the calls took fewer instructions ({c}) than once ({a})"),
        )
    })
}

/// The instruction count of a Callgrind output file: the number of its
/// `summary:` line, or of its `totals:` line when it has no summary. The
/// file's `events:` line must name `Ir` alone, or the number is not an
/// instruction count.
pub fn callgrind_total(out: &str) -> Option<u64> {
    let field = |name: &str| {
        out.lines()
            .find_map(|line| line.strip_prefix(name))
            .map(str::trim)
    };
    if field("events:") != Some("Ir") {
        return None;
    }
    let total = field("summary:").or_else(|| field("totals:"))?;
    number(total)
}

/// What a machine says about itself; asked through a trait so that the
/// tests answer for it (phase plan E0, 5.1: "asked through the helper
/// trait, so the test uses a fake").
pub trait Probe {
    /// The model, as `sysctl -n hw.model` prints it.
    fn model(&self) -> Result<String, String>;
    /// Whether the machine draws from its battery.
    fn on_battery(&self) -> Result<bool, String>;
}

/// A time that may stand in the ledger's table of reference times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceTime {
    /// The benchmark.
    pub benchmark: String,
    /// The machine's model.
    pub machine: String,
    /// The number of runs.
    pub runs: u64,
    /// Their median, in nanoseconds.
    pub median_ns: u64,
}

/// `bench --reference`: labels the time of `report` as a reference figure,
/// or refuses (exit code 2) when it was not measured as the design plan
/// (3.7) says: in a release build, with at least 10 runs, on the reference
/// machine, with the power connected.
pub fn reference(report: &Report, probe: &dyn Probe) -> Result<ReferenceTime, XtaskError> {
    let refuse = |why: String| {
        XtaskError::Environment(format!("{} is no reference figure: {why}", report.name))
    };
    if report.profile != "release" {
        return Err(refuse(format!(
            "the build profile is {}, not release",
            report.profile
        )));
    }
    let runs = u64::from(report.runs);
    if runs < REFERENCE_RUNS {
        return Err(refuse(format!(
            "{runs} runs, at least {REFERENCE_RUNS} are needed"
        )));
    }
    let Some(median_ns) = report.time_ns else {
        return Err(refuse("no time was measured".to_string()));
    };
    let machine = probe
        .model()
        .map_err(|why| refuse(format!("the machine's model is not known: {why}")))?;
    if machine != REFERENCE_MACHINE {
        return Err(refuse(format!(
            "the machine is {machine}, the reference machine is {REFERENCE_MACHINE}"
        )));
    }
    match probe.on_battery() {
        Ok(false) => {}
        Ok(true) => return Err(refuse("the machine runs on battery".to_string())),
        Err(why) => {
            return Err(refuse(format!(
                "whether the power is connected is not known: {why}"
            )));
        }
    }
    Ok(ReferenceTime {
        benchmark: report.name.clone(),
        machine,
        runs,
        median_ns,
    })
}

/// What `pmset -g batt` says in its first line: whether the machine draws
/// from the battery. `None` for a text that says neither.
pub fn drawing_from_battery(pmset: &str) -> Option<bool> {
    let first = pmset.lines().next()?;
    let source = first
        .strip_prefix("Now drawing from '")?
        .strip_suffix('\'')?;
    match source {
        "AC Power" => Some(false),
        "Battery Power" => Some(true),
        _ => None,
    }
}

/// The program `cargo` built for the benchmark `bench`: the `executable`
/// of the `compiler-artifact` message whose target is that benchmark, among
/// the lines `cargo --message-format=json` printed (The Cargo Book,
/// "External tools", "JSON messages").
pub fn executable(messages: &str, bench: &str) -> Option<String> {
    let text = |value: &Value<'_>| match value {
        Value::String(text) => Some(text.to_string()),
        _ => None,
    };
    messages.lines().find_map(|line| {
        let document = Document::strict(json::parse(line.as_bytes()).ok()?).ok()?;
        let root = document.root();
        let target = root.get("target")?;
        let is_bench = target
            .get("kind")?
            .elements()?
            .any(|kind| text(kind.value()).as_deref() == Some("bench"));
        if text(root.get("reason")?.value())? == "compiler-artifact"
            && is_bench
            && text(target.get("name")?.value())? == bench
        {
            text(root.get("executable")?.value())
        } else {
            None
        }
    })
}

/// A cell of a recorded row: as the existing row has it, gated or
/// reported; a counter that cannot be a baseline (`reported`) and one the
/// ledger has no row for yet are written as reported and as gated.
fn recorded(value: Option<u64>, was: Option<Cell>, reported: bool) -> String {
    match (value, was) {
        (None, _) => "-".to_string(),
        (Some(value), Some(Cell::Reported(_))) => format!("~{value}"),
        (Some(value), _) if reported => format!("~{value}"),
        (Some(value), _) => value.to_string(),
    }
}

/// What a recorded row says besides its figures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded<'a> {
    /// The target the benchmark ran on.
    pub target: Target,
    /// The machine.
    pub machine: &'a str,
    /// The toolchain.
    pub toolchain: &'a str,
    /// The commit.
    pub commit: &'a str,
    /// The instruction count under Callgrind, if the benchmark ran there.
    pub callgrind: Option<u64>,
}

/// `bench --record`: the row of the table of measurements for `report`, to
/// be entered into the ledger by hand (phase plan E0, 2.1: "No tool writes
/// a tracked file"). What a figure cannot say (whether a counter is gated,
/// where the budget was set, the comparison with other engines) is taken
/// from the row the ledger has; without one the counters are written as
/// baselines and the rest as `-`, which `ledger check` does not accept
/// for a row with a budget.
pub fn record_row(report: &Report, with: &Recorded<'_>, ledger: &Ledger) -> String {
    let was = ledger.row(&report.name, with.target);
    let mut budget = Vec::new();
    for (name, bound) in [
        ("allocations", report.budget.allocations),
        ("peak", report.budget.peak_live),
        ("instructions", report.budget.instructions),
    ] {
        if let Some(bound) = bound {
            budget.push(format!("{name} {bound}"));
        }
    }
    let instructions = match with.callgrind {
        Some(counted) => recorded(Some(counted), was.map(|row| row.instructions), false),
        None => recorded(report.instructions, None, true),
    };
    let cells = [
        report.name.clone(),
        target_name(with.target).to_string(),
        match was {
            Some(row) if row.input.is_none() => "tree".to_string(),
            _ => report.input.clone(),
        },
        report.profile.clone(),
        report.runs.to_string(),
        with.machine.to_string(),
        with.toolchain.to_string(),
        with.commit.to_string(),
        recorded(
            Some(report.allocations),
            was.map(|row| row.allocations),
            false,
        ),
        recorded(Some(report.peak_live), was.map(|row| row.peak_live), false),
        instructions,
        recorded(report.time_ns, None, true),
        if budget.is_empty() {
            "-".to_string()
        } else {
            budget.join(", ")
        },
        was.and_then(|row| row.per.as_ref())
            .map_or("-".to_string(), |per| {
                format!("{} {}", per.phase, per.section)
            }),
        "measured".to_string(),
        was.map_or("-".to_string(), |row| row.counterpart.clone()),
    ];
    format!("| {} |", cells.join(" | "))
}

/// `bench --record`: the row of the table of sizes for a measured size or
/// crate count. The budget and where it was set are taken from the row the
/// ledger has (`was`); without one they are `-`.
pub fn record_size(
    what: &str,
    profile: &str,
    with: &Recorded<'_>,
    value: u64,
    was: Option<&SizeRow>,
) -> String {
    let cells = [
        what.to_string(),
        target_name(with.target).to_string(),
        profile.to_string(),
        with.machine.to_string(),
        with.toolchain.to_string(),
        with.commit.to_string(),
        value.to_string(),
        was.and_then(|row| row.budget)
            .map_or("-".to_string(), |budget| budget.to_string()),
        was.and_then(|row| row.per.as_ref())
            .map_or("-".to_string(), |per| {
                format!("{} {}", per.phase, per.section)
            }),
        "measured".to_string(),
    ];
    format!("| {} |", cells.join(" | "))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ledger::PlanRef;
    use testkit::bench::Budget;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    /// The row of plan 4.9: "fixture bench with baseline 10,000
    /// allocations", here with a baseline for each counter and budgets far
    /// above them.
    pub(crate) fn row() -> Row {
        Row {
            line: 12,
            benchmark: "fixture".to_string(),
            target: Target::La,
            input: Some(A.to_string()),
            profile: "release".to_string(),
            runs: 11,
            machine: "container".to_string(),
            toolchain: "1.100.1".to_string(),
            commit: "b3684de".to_string(),
            allocations: Cell::Gated(10_000),
            peak_live: Cell::Gated(20_000),
            instructions: Cell::Gated(3_000_000),
            time_ns: Cell::Reported(1200),
            budget: Budget {
                allocations: Some(50_000),
                peak_live: Some(60_000),
                instructions: Some(7_000_000),
            },
            per: Some(PlanRef {
                phase: "E0".to_string(),
                section: "5.2".to_string(),
            }),
            measured: true,
            counterpart: "none: no PDF functionality".to_string(),
        }
    }

    /// A report that is exactly at the baselines of [`row`].
    fn report() -> Report {
        Report {
            name: "fixture".to_string(),
            input: A.to_string(),
            profile: "release".to_string(),
            calls: 1,
            allocations: 10_000,
            frees: 10_000,
            bytes: 80_000,
            peak_live: 20_000,
            instructions: None,
            time_ns: Some(1300),
            runs: 11,
            budget: Budget {
                allocations: Some(50_000),
                peak_live: Some(60_000),
                instructions: Some(7_000_000),
            },
        }
    }

    fn codes(findings: &[Finding]) -> Vec<&'static str> {
        findings.iter().map(|finding| finding.code).collect()
    }

    // spec: rules:resources:2
    // rules: "the gate fails when a deterministic counter ... exceeds its
    // budget"; decision U17-E1: `--record` holds each counter of the report,
    // and a Callgrind count, to the budget the benchmark was built with
    // (50,000 allocations, 60,000 peak bytes, 7,000,000 instructions), and
    // ignores baselines.
    #[test]
    fn record_holds_each_counter_to_its_budget() {
        let mut measured = report();
        measured.allocations = 50_000;
        measured.peak_live = 60_000;
        assert_eq!(over_budget(&measured, Some(7_000_000), 12), []);
        measured.allocations = 50_001;
        measured.peak_live = 60_001;
        let findings = over_budget(&measured, Some(7_000_001), 12);
        assert_eq!(codes(&findings), ["BN002", "BN002", "BN002"]);
        let texts: Vec<&str> = findings.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "fixture: allocations is 50001, the budget is 50000",
                "fixture: peak live bytes is 60001, the budget is 60000",
                "fixture: instructions is 7000001, the budget is 7000000",
            ]
        );
        assert_eq!(findings[0].location, "docs/resource-ledger.md:12");
        // Without a Callgrind count, instructions are not judged.
        assert_eq!(codes(&over_budget(&measured, None, 12)), ["BN002", "BN002"]);
        // A budget of none holds nothing.
        measured.budget = Budget {
            allocations: None,
            peak_live: None,
            instructions: None,
        };
        assert_eq!(over_budget(&measured, Some(u64::MAX), 12), []);
        // A size or crate count is held to its budget, and a baseline it
        // exceeds by more than 1 % is not judged by `--record`; a row
        // without a budget is never over it.
        let size = SizeRow {
            line: 31,
            what: "crates-external".to_string(),
            target: Target::H,
            value: Cell::Gated(0),
            budget: Some(0),
            per: None,
            measured: true,
        };
        assert_eq!(size_over_budget(&size, 0), []);
        let findings = size_over_budget(&size, 1);
        assert_eq!(codes(&findings), ["BN002"]);
        assert_eq!(findings[0].location, "docs/resource-ledger.md:31");
        assert_eq!(
            size_over_budget(
                &SizeRow {
                    budget: None,
                    ..size
                },
                u64::MAX
            ),
            []
        );
    }

    // spec: plan:3.7:2 plan:6:68 plan:4:12 plan:4:52
    // Design plan, 3.7: "the gate ... fails on a regression of more than
    // 1 %"; section 4: "each tool is demonstrated on a deliberately failing
    // example (... a benchmark regression ...) and rejects it". Phase plan
    // E0, 4.9: "fixture bench with baseline 10,000 allocations: 10,101 ->
    // exit 1 `BN001`; 10,100 passes".
    #[test]
    fn gate_fails_on_allocation_count_regression() {
        let mut measured = report();
        assert_eq!(compare(&row(), &measured, None), []);
        measured.allocations = 10_100;
        assert_eq!(compare(&row(), &measured, None), []);
        measured.allocations = 10_101;
        let findings = compare(&row(), &measured, None);
        assert_eq!(codes(&findings), ["BN001"]);
        assert_eq!(findings[0].location, "docs/resource-ledger.md:12");
        assert_eq!(
            findings[0].text,
            "fixture: allocations is 10101, more than 1 % above the baseline 10000"
        );
        // Fewer allocations than the baseline are no regression.
        measured.allocations = 0;
        assert_eq!(compare(&row(), &measured, None), []);
    }

    // spec: plan:3.7:3
    // Design plan, 3.7, as above, for the peak of live heap bytes: 1 % of
    // 20,000 is 200.
    #[test]
    fn gate_fails_on_peak_bytes_regression() {
        let mut measured = report();
        measured.peak_live = 20_200;
        assert_eq!(compare(&row(), &measured, None), []);
        measured.peak_live = 20_201;
        let findings = compare(&row(), &measured, None);
        assert_eq!(codes(&findings), ["BN001"]);
        assert_eq!(
            findings[0].text,
            "fixture: peak live bytes is 20201, more than 1 % above the baseline 20000"
        );
    }

    // spec: plan:3.7:1
    // Design plan, 3.7, as above, for instructions: "Callgrind in the Linux
    // container; over budget, or more than 1 % over the baseline". 1 % of
    // 3,000,000 is 30,000. Without a count from Callgrind nothing is
    // compared, whatever the report itself read (on macOS a number that is
    // reported only).
    #[test]
    fn gate_fails_on_instruction_regression() {
        let mut measured = report();
        assert_eq!(compare(&row(), &measured, Some(3_030_000)), []);
        let findings = compare(&row(), &measured, Some(3_030_001));
        assert_eq!(codes(&findings), ["BN001"]);
        assert_eq!(
            findings[0].text,
            "fixture: instructions is 3030001, more than 1 % above the baseline 3000000"
        );
        assert_eq!(
            codes(&compare(&row(), &measured, Some(7_000_001))),
            ["BN002", "BN001"]
        );
        measured.instructions = Some(9_000_000);
        assert_eq!(compare(&row(), &measured, None), []);
    }

    // spec: plan:3.7:4
    // Design plan, 3.7, as above, for the binary size. Phase plan E0, 5.2:
    // "Stripped release `xtask` | 2 MiB". A baseline of 1,000,000 bytes
    // allows 1,010,000.
    #[test]
    fn gate_fails_on_binary_size_regression() {
        let row = SizeRow {
            line: 30,
            what: "xtask".to_string(),
            target: Target::H,
            value: Cell::Gated(1_000_000),
            budget: Some(2 << 20),
            per: None,
            measured: true,
        };
        assert_eq!(compare_size(&row, 1_000_000), []);
        assert_eq!(compare_size(&row, 1_010_000), []);
        let findings = compare_size(&row, 1_010_001);
        assert_eq!(codes(&findings), ["BN001"]);
        assert_eq!(findings[0].location, "docs/resource-ledger.md:30");
        assert_eq!(
            findings[0].text,
            "xtask is 1010001, more than 1 % above the baseline 1000000"
        );
        assert_eq!(codes(&compare_size(&row, 2_097_153)), ["BN002", "BN001"]);
    }

    // spec: plan:3.7:5
    // Design plan, 3.7, as above, for the crate count. Phase plan E0, 5.1:
    // "Crate count ... yes: 0 and 10": no external crate, at most ten in
    // all. With a baseline of 8 one more crate is more than 1 %; an
    // external crate is over the budget of 0.
    #[test]
    fn gate_fails_on_crate_count_regression() {
        let all = SizeRow {
            line: 31,
            what: "crates".to_string(),
            target: Target::H,
            value: Cell::Gated(8),
            budget: Some(10),
            per: None,
            measured: true,
        };
        assert_eq!(compare_size(&all, 8), []);
        assert_eq!(codes(&compare_size(&all, 9)), ["BN001"]);
        assert_eq!(codes(&compare_size(&all, 11)), ["BN002", "BN001"]);
        let external = SizeRow {
            what: "crates-external".to_string(),
            value: Cell::Gated(0),
            budget: Some(0),
            ..all
        };
        assert_eq!(compare_size(&external, 0), []);
        assert_eq!(codes(&compare_size(&external, 1)), ["BN002", "BN001"]);
    }

    // spec: rules:resources:2 plan:4:2
    // Rules, "Resource accounting": "the gate fails when a deterministic
    // counter ... exceeds its budget or its recorded baseline by more than
    // 1 %." Phase plan E0, 4.9: "over budget though under baseline + 1 % ->
    // `BN002`"; 5.2: "exceeding it fails `BN002` whatever the history". The
    // budget is the bound itself: at it passes, one above fails. A counter
    // without a baseline (reported, `~`) is held against its budget alone.
    #[test]
    fn ledger_gate_fails_on_counter_regression() {
        let mut stored = row();
        stored.budget.allocations = Some(10_050);
        let mut measured = report();
        measured.budget.allocations = Some(10_050);
        measured.allocations = 10_050;
        assert_eq!(compare(&stored, &measured, None), []);
        measured.allocations = 10_051;
        let findings = compare(&stored, &measured, None);
        assert_eq!(codes(&findings), ["BN002"]);
        assert_eq!(
            findings[0].text,
            "fixture: allocations is 10051, the budget is 10050"
        );
        // Each counter by itself: only the one that moved is named.
        let mut measured = report();
        measured.peak_live = 60_001;
        let findings = compare(&row(), &measured, None);
        assert_eq!(codes(&findings), ["BN002", "BN001"]);
        assert!(
            findings
                .iter()
                .all(|f| f.text.starts_with("fixture: peak live bytes is 60001"))
        );
        // Reported counters: no baseline, the budget stays.
        let mut reported = row();
        reported.allocations = Cell::Reported(10_000);
        reported.peak_live = Cell::Absent;
        reported.instructions = Cell::Reported(3_000_000);
        let mut measured = report();
        measured.allocations = 49_999;
        measured.peak_live = 59_999;
        assert_eq!(compare(&reported, &measured, Some(6_999_999)), []);
        measured.allocations = 50_001;
        assert_eq!(
            codes(&compare(&reported, &measured, Some(6_999_999))),
            ["BN002"]
        );
    }

    // spec: plan:3.7:9 plan:6:67
    // Design plan, 3.7: "Targets, measured by the gate on a fixed corpus";
    // section 6: "fixed benchmark set". The row pins the input by its
    // SHA-256; a benchmark that ran on another input is `BN004`, and its
    // counters are then not held against baselines measured on the pinned
    // one. An input that is the working tree (`tree`) pins nothing.
    #[test]
    fn bench_inputs_are_pinned_by_hash() {
        let mut measured = report();
        measured.input = B.to_string();
        measured.allocations = 20_000;
        let findings = compare(&row(), &measured, Some(6_000_000));
        assert_eq!(codes(&findings), ["BN004"]);
        assert_eq!(
            findings[0].text,
            format!("fixture ran on the input {B}, the row pins another")
        );
        // The budget holds on any input.
        measured.allocations = 50_001;
        assert_eq!(codes(&compare(&row(), &measured, None)), ["BN004", "BN002"]);
        let mut tree = row();
        tree.input = None;
        tree.allocations = Cell::Reported(10_000);
        measured.allocations = 20_000;
        assert_eq!(compare(&tree, &measured, None), []);
    }

    // spec: none - phase plan E0, 5.2: the budget is "set now" in the plan,
    // and the benchmark is built with it; a ledger row that states another
    // bound than the program was built with would let one of the two be
    // changed unseen.
    #[test]
    fn a_row_whose_budget_is_not_the_benchmarks_own_is_bn005() {
        for change in 0..3 {
            let mut measured = report();
            match change {
                0 => measured.budget.allocations = Some(50_001),
                1 => measured.budget.peak_live = None,
                _ => measured.budget.instructions = Some(1),
            }
            let findings = compare(&row(), &measured, None);
            assert_eq!(codes(&findings), ["BN005"], "{change}");
            assert_eq!(findings[0].location, "docs/resource-ledger.md:12");
        }
        let missing = no_row("fixture", Target::La);
        assert_eq!(missing.code, "BN005");
        // A row that does not exist has no line: the finding points at the
        // head of the ledger.
        assert_eq!(missing.location, "docs/resource-ledger.md:1");
        assert_eq!(missing.text, "no row for fixture on LA");
    }

    // spec: none - phase plan E0, 5.1: "`xtask bench` runs each benchmark
    // twice under Callgrind and fails with `BN003` when the two counts
    // differ ... Start-up cost is removed by running the workload N and 2N
    // times and taking the difference." 1,500,000 with N calls and
    // 2,300,000 with 2N: N calls cost 800,000 and the start 700,000.
    #[test]
    fn callgrind_counts_that_differ_between_two_runs_are_bn003() {
        let ok = callgrind_instructions("fixture", 12, [1_500_000; 2], [2_300_000; 2]);
        assert_eq!(ok, Ok(800_000));
        for (once, twice) in [
            ([1_500_000, 1_500_001], [2_300_000, 2_300_000]),
            ([1_500_000, 1_500_000], [2_300_001, 2_300_000]),
            ([1_500_000, 1_500_000], [1_499_999, 1_499_999]),
        ] {
            let finding = callgrind_instructions("fixture", 12, once, twice).unwrap_err();
            assert_eq!(finding.code, "BN003");
            assert_eq!(finding.location, "docs/resource-ledger.md:12");
        }
        assert_eq!(callgrind_instructions("fixture", 12, [5, 5], [5, 5]), Ok(0));
    }

    // spec: none - phase plan E0, 5.3: "Callgrind in `bench --compare` runs
    // only for a row that has an instruction baseline or an instruction
    // budget", and "A benchmark that runs more than one thread has no
    // instruction baseline ... Their rows on LA have `-` for instructions."
    // Design plan, 3.7, gates "deterministic counters" only: a row with
    // `-` and no instruction budget declares the count not deterministic,
    // and `--record` then does not count it either (decision U10-E1). A
    // benchmark without a row, or with a reported count, is counted by
    // `--record`, so that a new benchmark is held to `BN003` until a person
    // has written its row.
    #[test]
    fn callgrind_runs_only_where_an_instruction_count_is_wanted() {
        let gated = row();
        let mut threaded = row();
        threaded.instructions = Cell::Absent;
        threaded.budget.instructions = None;
        let mut budget_only = threaded.clone();
        budget_only.budget.instructions = Some(7_000_000);
        let mut baseline_only = row();
        baseline_only.budget.instructions = None;
        let mut reported = threaded.clone();
        reported.instructions = Cell::Reported(5);
        for record in [false, true] {
            assert!(under_callgrind(Some(&gated), record), "{record}");
            assert!(under_callgrind(Some(&budget_only), record), "{record}");
            assert!(under_callgrind(Some(&baseline_only), record), "{record}");
            assert!(!under_callgrind(Some(&threaded), record), "{record}");
        }
        assert!(under_callgrind(Some(&reported), true));
        assert!(!under_callgrind(Some(&reported), false));
        assert!(under_callgrind(None, true));
        assert!(!under_callgrind(None, false));
    }

    // spec: none - Valgrind's manual, "Callgrind Format Specification": the
    // header names the events ("events: Ir") and the file ends with
    // "totals:"; Callgrind itself also writes "summary:". Only a count of
    // `Ir` alone is an instruction count.
    #[test]
    fn the_instruction_count_is_read_from_the_callgrind_file() {
        let out = "# callgrind format\nversion: 1\ncreator: callgrind-3.24.0\npid: 7\ncmd: ./bench --repeat 1\n\nevents: Ir\nsummary: 147337445\n\nfn=(1) main\n1 5\ntotals: 147337445\n";
        assert_eq!(callgrind_total(out), Some(147_337_445));
        assert_eq!(
            callgrind_total(&out.replace("summary: 147337445\n", "")),
            Some(147_337_445)
        );
        assert_eq!(
            callgrind_total(&out.replace("summary: 147337445", "summary: 12")),
            Some(12)
        );
        assert_eq!(
            callgrind_total(&out.replace("events: Ir", "events: Ir Dr")),
            None
        );
        assert_eq!(callgrind_total(&out.replace("events: Ir\n", "")), None);
        assert_eq!(
            callgrind_total(&out.replace("summary: 147337445", "summary: many")),
            None
        );
        assert_eq!(
            callgrind_total(&out.replace("summary: 147337445", "summary:")),
            None
        );
        assert_eq!(
            callgrind_total(&out.replace("summary: 147337445", "summary: +12")),
            None
        );
        assert_eq!(callgrind_total("events: Ir\n"), None);
        assert_eq!(callgrind_total(""), None);
    }

    struct Fake {
        model: Result<&'static str, &'static str>,
        battery: Result<bool, &'static str>,
    }

    impl Probe for Fake {
        fn model(&self) -> Result<String, String> {
            self.model.map(str::to_string).map_err(str::to_string)
        }
        fn on_battery(&self) -> Result<bool, String> {
            self.battery.map_err(str::to_string)
        }
    }

    const REFERENCE: Fake = Fake {
        model: Ok("MacBookPro18,2"),
        battery: Ok(false),
    };

    fn refusal(report: &Report, probe: &Fake) -> String {
        let error = reference(report, probe).unwrap_err();
        assert_eq!(error.exit_code(), 2);
        error.to_string()
    }

    // spec: plan:3.7:6 plan:3.7:7 plan:3.7:19 plan:3.7:20
    // Design plan, 3.7: "Reference machine for absolute numbers:
    // MacBookPro18,2 (Apple M1 Max, 10 cores, 64 GB), release profile,
    // power connected, at least 10 runs, median". Phase plan E0, 4.1:
    // "`bench --reference` refused on battery, with 9 runs, and in a debug
    // build, each through a fake helper"; and on another model (row
    // plan:3.7:6).
    #[test]
    fn a_reference_figure_is_refused_unless_measured_as_the_plan_says() {
        let good = report();
        assert_eq!(
            reference(&good, &REFERENCE),
            Ok(ReferenceTime {
                benchmark: "fixture".to_string(),
                machine: "MacBookPro18,2".to_string(),
                runs: 11,
                median_ns: 1300,
            })
        );
        let battery = Fake {
            battery: Ok(true),
            ..REFERENCE
        };
        assert_eq!(
            refusal(&good, &battery),
            "environment: fixture is no reference figure: the machine runs on battery"
        );
        let mut nine = report();
        nine.runs = 9;
        assert_eq!(
            refusal(&nine, &REFERENCE),
            "environment: fixture is no reference figure: 9 runs, at least 10 are needed"
        );
        let mut ten = report();
        ten.runs = 10;
        assert_eq!(reference(&ten, &REFERENCE).map(|time| time.runs), Ok(10));
        let mut debug = report();
        debug.profile = "debug".to_string();
        assert_eq!(
            refusal(&debug, &REFERENCE),
            "environment: fixture is no reference figure: the build profile is debug, not release"
        );
        let other = Fake {
            model: Ok("MacBookPro18,1"),
            ..REFERENCE
        };
        assert_eq!(
            refusal(&good, &other),
            "environment: fixture is no reference figure: the machine is MacBookPro18,1, the reference machine is MacBookPro18,2"
        );
    }

    // spec: none - phase plan E0, section 2: "a gate never exits 0 when it
    // could not run": a machine that cannot say what it is or where its
    // power comes from gives no reference figure, and neither does a
    // report without a time.
    #[test]
    fn a_reference_figure_is_refused_when_the_machine_cannot_be_asked() {
        let unknown = Fake {
            model: Err("no sysctl"),
            ..REFERENCE
        };
        assert_eq!(
            refusal(&report(), &unknown),
            "environment: fixture is no reference figure: the machine's model is not known: no sysctl"
        );
        let silent = Fake {
            battery: Err("no pmset"),
            ..REFERENCE
        };
        assert_eq!(
            refusal(&report(), &silent),
            "environment: fixture is no reference figure: whether the power is connected is not known: no pmset"
        );
        let mut untimed = report();
        untimed.time_ns = None;
        assert_eq!(
            refusal(&untimed, &REFERENCE),
            "environment: fixture is no reference figure: no time was measured"
        );
    }

    // spec: none - the first line of what `pmset -g batt` prints on macOS
    // 27.2: "Now drawing from 'AC Power'" (read off this machine on
    // 2026-12-08); on battery the words are 'Battery Power' (pmset(1), not
    // seen here). Anything else is not understood, and then not guessed.
    #[test]
    fn the_power_source_is_read_from_pmsets_first_line() {
        let ac = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1)\t34%; charging; 2:57 remaining present: true\n";
        assert_eq!(drawing_from_battery(ac), Some(false));
        assert_eq!(
            drawing_from_battery(&ac.replace("AC Power", "Battery Power")),
            Some(true)
        );
        assert_eq!(
            drawing_from_battery(&ac.replace("AC Power", "UPS Power")),
            None
        );
        assert_eq!(drawing_from_battery("AC Power"), None);
        assert_eq!(drawing_from_battery("Now drawing from 'AC Power"), None);
        assert_eq!(drawing_from_battery(""), None);
        assert_eq!(
            drawing_from_battery("\nNow drawing from 'Battery Power'\n"),
            None
        );
    }

    // spec: none - The Cargo Book, "External tools", "JSON messages":
    // an artifact message has `"reason":"compiler-artifact"`, a `target`
    // with `name` and `kind`, and `executable`, which is null for what is
    // no program.
    #[test]
    fn the_benchmarks_program_is_found_among_cargos_messages() {
        let line = |name: &str, kind: &str, executable: &str| {
            format!(
                "{{\"reason\":\"compiler-artifact\",\"package_id\":\"p\",\"target\":{{\"kind\":[\"{kind}\"],\"name\":\"{name}\",\"src_path\":\"/x.rs\"}},\"filenames\":[],\"executable\":{executable},\"fresh\":true}}"
            )
        };
        let messages = [
            "warning: not JSON".to_string(),
            line("testkit", "lib", "null"),
            line("one", "bin", "\"/t/release/one\""),
            line("two", "bench", "\"/t/release/deps/two-1f\""),
            line("one", "bench", "\"/t/release/deps/one-2e\""),
            "{\"reason\":\"build-finished\",\"success\":true}".to_string(),
        ]
        .join("\n");
        assert_eq!(
            executable(&messages, "one").as_deref(),
            Some("/t/release/deps/one-2e")
        );
        assert_eq!(
            executable(&messages, "two").as_deref(),
            Some("/t/release/deps/two-1f")
        );
        assert_eq!(executable(&messages, "testkit"), None);
        assert_eq!(executable(&messages, "three"), None);
        let other = messages.replace("compiler-artifact", "compiler-message");
        assert_eq!(executable(&other, "one"), None);
        assert_eq!(executable(&line("one", "bench", "null"), "one"), None);
    }

    // spec: plan:6:11
    // Design plan, section 6: "results stored per commit in the resource
    // ledger". Phase plan E0, exit criterion 11: a row has "budget,
    // baseline, toolchain, commit". `bench --record` prints the row; what
    // the figures cannot say it takes from the row the ledger has.
    #[test]
    fn a_recorded_row_is_the_ledgers_row_with_the_new_figures() {
        let mut measured = report();
        measured.allocations = 9_000;
        measured.peak_live = 19_000;
        measured.instructions = Some(4_100_000);
        let with = Recorded {
            target: Target::La,
            machine: "container",
            toolchain: "1.100.1",
            commit: "0123abc",
            callgrind: Some(2_900_000),
        };
        let mut ledger = Ledger::default();
        // No row yet: counters as baselines, time reported, the rest open.
        assert_eq!(
            record_row(&measured, &with, &ledger),
            format!(
                "| fixture | LA | {A} | release | 11 | container | 1.100.1 | 0123abc | 9000 | 19000 | 2900000 | ~1300 | allocations 50000, peak 60000, instructions 7000000 | - | measured | - |"
            )
        );
        // Without Callgrind the instruction count is the report's own and
        // reported; a report without one has none.
        let host = Recorded {
            target: Target::H,
            callgrind: None,
            ..with.clone()
        };
        assert!(record_row(&measured, &host, &ledger).contains("| 19000 | ~4100000 | ~1300 |"));
        measured.instructions = None;
        measured.time_ns = None;
        measured.budget = Budget::default();
        assert!(
            record_row(&measured, &host, &ledger)
                .ends_with("| 19000 | - | - | - | - | measured | - |")
        );
        // With a row: its marks, its plan and its counterpart stay.
        let mut stored = row();
        stored.input = None;
        stored.peak_live = Cell::Reported(1);
        stored.instructions = Cell::Reported(1);
        ledger.rows.push(stored);
        assert_eq!(
            record_row(&measured, &with, &ledger),
            "| fixture | LA | tree | release | 11 | container | 1.100.1 | 0123abc | 9000 | ~19000 | ~2900000 | - | - | E0 5.2 | measured | none: no PDF functionality |"
        );
        // A row whose input is a file takes the input of the report.
        ledger.rows = vec![row()];
        assert!(
            record_row(&measured, &with, &ledger).starts_with(&format!("| fixture | LA | {A} |"))
        );
    }
    // spec: plan:6:11
    // Design plan, section 6, as above, for the table of sizes: what,
    // target, profile, machine, toolchain, commit, value, budget, per,
    // state.
    #[test]
    fn a_recorded_size_is_the_ledgers_row_with_the_new_value() {
        let with = Recorded {
            target: Target::H,
            machine: "MacBookPro18,2",
            toolchain: "1.100.1",
            commit: "0123abc",
            callgrind: None,
        };
        assert_eq!(
            record_size("crates", "-", &with, 7, None),
            "| crates | H | - | MacBookPro18,2 | 1.100.1 | 0123abc | 7 | - | - | measured |"
        );
        let was = SizeRow {
            line: 3,
            what: "xtask".to_string(),
            target: Target::H,
            value: Cell::Gated(1),
            budget: Some(2_097_152),
            per: Some(PlanRef {
                phase: "E0".to_string(),
                section: "5.2".to_string(),
            }),
            measured: false,
        };
        assert_eq!(
            record_size("xtask", "release", &with, 1_234_567, Some(&was)),
            "| xtask | H | release | MacBookPro18,2 | 1.100.1 | 0123abc | 1234567 | 2097152 | E0 5.2 | measured |"
        );
    }
}
