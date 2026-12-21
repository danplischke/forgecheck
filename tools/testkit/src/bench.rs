//! The benchmark harness. Phase plan E0, 2.2, 5.1 and 6.8: "one run for the
//! deterministic counters after a warm-up, eleven for time (median)"; "one
//! JSON line per benchmark".
//!
//! A benchmark is a workload, a function that is called again and again,
//! and a set of counters that somebody else keeps: the allocator of the
//! process, the instruction counter, a clock. This module reads the counters
//! around the workload and says what one call of it cost. It keeps no
//! counter itself and reads no clock: `testkit` touches nothing of the
//! system, so the counters come in through [`Counters`], and `testrt`
//! supplies the real ones.
//!
//! What is gated and what is only reported is decided by the caller of the
//! result (`cargo xtask bench`, phase plan E0, 5.1); the only verdict given
//! here is [`Report::over_budget`], on the two counters that are exact in
//! every process: the number of allocations and the peak of the live bytes.

use crate::json::{self, Document, Node, Number, Value};
use crate::sha256;
use std::fmt;

/// How often the workload is run for the time (phase plan E0, 5.1: "median
/// of 11 runs"; eleven because it is at least ten and odd).
pub const TIME_RUNS: u32 = 11;

/// What the counters of a process read at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Snapshot {
    /// Allocations made so far.
    pub allocations: u64,
    /// Blocks given back so far.
    pub frees: u64,
    /// Bytes asked for so far, over all allocations.
    pub bytes: u64,
    /// Bytes that are live now.
    pub live: u64,
    /// The most bytes that were live at once since the last
    /// [`Counters::reset_peak`].
    pub peak_live: u64,
    /// Instructions executed so far, where the system counts them.
    pub instructions: Option<u64>,
    /// Nanoseconds on a clock that only goes forward, where there is one.
    pub time_ns: Option<u64>,
}

/// The counters a benchmark is measured with.
pub trait Counters {
    /// What the counters read now.
    fn snapshot(&self) -> Snapshot;

    /// What the counters of the heap read now, without the clock and the
    /// instruction count (both `None`), whose reads cost a number of
    /// instructions that is not fixed.
    fn heap(&self) -> Snapshot;

    /// Makes the peak of the live bytes the bytes that are live now, so
    /// that the next snapshot's peak belongs to what ran in between.
    /// Counters that cannot do it leave the peak alone; the peak reported
    /// is then at least the true one.
    // mutant-equivalent: the default body is empty, so returning at once does the same;
    // counters that can reset override it
    fn reset_peak(&self) {}
}

/// The bounds set in advance for one call of the workload (phase plan E0,
/// 5.2). `None`: no bound is set for that counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Budget {
    /// The most allocations one call may make.
    pub allocations: Option<u64>,
    /// The most bytes that may be live at once above what was live before
    /// the call.
    pub peak_live: Option<u64>,
    /// The most instructions one call may execute. Held against the count
    /// of Callgrind by `cargo xtask bench`, never against the count this
    /// module reads (phase plan E0, 5.1: the macOS count is reported, not
    /// gated).
    pub instructions: Option<u64>,
}

/// What is run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// One call as a warm-up, one call for the counters, [`TIME_RUNS`]
    /// calls for the time.
    Full,
    /// The workload this many times and nothing else: no warm-up and no
    /// timed calls. For a counter that is read from outside the process
    /// (phase plan E0, 5.1: "Start-up cost is removed by running the
    /// workload N and 2N times and taking the difference").
    Repeat(u64),
}

/// A benchmark: its name, what it works on, its bounds, and how it is run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup<'a> {
    /// The name, the same as the file's under `benches/`.
    pub name: &'a str,
    /// The bytes that fix the input: the input itself, or the parameters
    /// it is generated from. Their SHA-256 is part of the report.
    pub input: &'a [u8],
    /// The bounds for one call.
    pub budget: Budget,
    /// What is run.
    pub mode: Mode,
    /// Whether the program was built with debug assertions (the `dev`
    /// profile) and not as a release.
    pub debug: bool,
}

/// What one benchmark cost: the figures of one call of the workload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The benchmark's name.
    pub name: String,
    /// The SHA-256 of [`Setup::input`], in hexadecimal.
    pub input: String,
    /// `debug` or `release`.
    pub profile: String,
    /// How many calls the counters below are the sum of: 1 in
    /// [`Mode::Full`].
    pub calls: u64,
    /// Allocations made.
    pub allocations: u64,
    /// Blocks given back.
    pub frees: u64,
    /// Bytes asked for.
    pub bytes: u64,
    /// The most bytes live at once, above what was live before.
    pub peak_live: u64,
    /// The fewest instructions one of the timed calls executed.
    pub instructions: Option<u64>,
    /// The median time of the timed calls, in nanoseconds.
    pub time_ns: Option<u64>,
    /// The number of timed calls: [`TIME_RUNS`], or 0.
    pub runs: u32,
    /// The bounds the benchmark was run with.
    pub budget: Budget,
}

/// A counter that went over its bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Over {
    /// `allocations` or `peak_live`.
    pub counter: &'static str,
    /// The bound, for the calls that were counted.
    pub budget: u64,
    /// What was counted.
    pub measured: u64,
}

impl fmt::Display for Over {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} is {}, the budget is {}",
            self.counter, self.measured, self.budget
        )
    }
}

/// Why a line is not a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineError(pub String);

impl fmt::Display for LineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LineError {}

/// Whether `new` is more than 1 % above `old` (phase plan E0, 4.1: "`new ×
/// 100 > old × 101`"), the threshold of a recorded baseline.
pub fn exceeds_baseline(old: u64, new: u64) -> bool {
    // In 128 bits neither product can overflow: both are below 2^71.
    u128::from(new) * 100 > u128::from(old) * 101
}

/// The median of `values`, in any order: the middle one of an odd number,
/// and of an even number the mean of the two in the middle, rounded down.
/// None of no values.
pub fn median(values: &[u64]) -> Option<u64> {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let upper = *sorted.get(sorted.len() / 2)?;
    if sorted.len() % 2 == 1 {
        return Some(upper);
    }
    let lower = *sorted.get(sorted.len() / 2 - 1)?;
    // Not `(lower + upper) / 2`, which can overflow.
    Some(lower + (upper - lower) / 2)
}

/// Runs `workload` as `setup` says and reports what one call cost.
///
/// The counters are read as differences of two snapshots, so whatever the
/// process did before does not count. The peak is what was live at most
/// during the counted calls, less what was live when they began.
pub fn bench(setup: &Setup<'_>, counters: &dyn Counters, workload: &mut dyn FnMut()) -> Report {
    let calls = match setup.mode {
        Mode::Full => {
            workload();
            1
        }
        Mode::Repeat(calls) => calls,
    };
    counters.reset_peak();
    // Only the heap is read around the counted calls: under Callgrind
    // (`--repeat`) the count of the whole run must not depend on how
    // often the clock's read had to retry.
    let before = counters.heap();
    for _ in 0..calls {
        workload();
    }
    let after = counters.heap();
    let mut times = Vec::new();
    let mut work = Vec::new();
    let runs = match setup.mode {
        Mode::Full => TIME_RUNS,
        Mode::Repeat(_) => 0,
    };
    for _ in 0..runs {
        let start = counters.snapshot();
        workload();
        let end = counters.snapshot();
        times.extend(elapsed(start.time_ns, end.time_ns));
        work.extend(elapsed(start.instructions, end.instructions));
    }
    Report {
        name: setup.name.to_string(),
        // A message that SHA-256 cannot hash is longer than 2^61 bytes;
        // no slice of this program's is, so the alternative is never
        // taken.
        input: sha256::digest(setup.input)
            .map(|digest| sha256::hex(&digest))
            .unwrap_or_default(),
        profile: if setup.debug { DEBUG } else { RELEASE }.to_string(),
        calls,
        allocations: after.allocations.saturating_sub(before.allocations),
        frees: after.frees.saturating_sub(before.frees),
        bytes: after.bytes.saturating_sub(before.bytes),
        peak_live: after.peak_live.saturating_sub(before.live),
        instructions: work.iter().copied().min(),
        time_ns: median(&times),
        runs,
        budget: setup.budget,
    }
}

const DEBUG: &str = "debug";
const RELEASE: &str = "release";

/// What a counter advanced by between two readings, when it was read.
fn elapsed(start: Option<u64>, end: Option<u64>) -> Option<u64> {
    Some(end?.saturating_sub(start?))
}

impl Report {
    /// The counters that are over their bound. A bound is for one call, so
    /// with several calls counted the bound on the allocations is held
    /// against their sum; the peak is no sum, and its bound stays.
    pub fn over_budget(&self) -> Vec<Over> {
        let bounds = [
            (
                "allocations",
                self.budget
                    .allocations
                    .map(|bound| bound.saturating_mul(self.calls)),
                self.allocations,
            ),
            ("peak_live", self.budget.peak_live, self.peak_live),
        ];
        bounds
            .into_iter()
            .filter_map(|(counter, budget, measured)| {
                let budget = budget?;
                (measured > budget).then_some(Over {
                    counter,
                    budget,
                    measured,
                })
            })
            .collect()
    }

    /// The report as one line of JSON, without the line feed.
    pub fn to_json_line(&self) -> String {
        let mut out = String::from("{\"benchmark\":");
        string(&mut out, &self.name);
        out.push_str(",\"input\":");
        string(&mut out, &self.input);
        out.push_str(",\"profile\":");
        string(&mut out, &self.profile);
        let figures = [
            ("calls", Some(self.calls)),
            ("allocations", Some(self.allocations)),
            ("frees", Some(self.frees)),
            ("bytes", Some(self.bytes)),
            ("peak_live", Some(self.peak_live)),
            ("instructions", self.instructions),
            ("time_ns", self.time_ns),
            ("runs", Some(u64::from(self.runs))),
        ];
        for (name, figure) in figures {
            out.push_str(",\"");
            out.push_str(name);
            out.push_str("\":");
            number(&mut out, figure);
        }
        out.push_str(",\"budget\":{\"allocations\":");
        number(&mut out, self.budget.allocations);
        out.push_str(",\"peak_live\":");
        number(&mut out, self.budget.peak_live);
        out.push_str(",\"instructions\":");
        number(&mut out, self.budget.instructions);
        out.push_str("}}");
        out
    }

    /// Reads a line that [`Report::to_json_line`] wrote. Every member must
    /// be there, a missing figure as `null`, and no other member.
    pub fn parse_line(line: &str) -> Result<Report, LineError> {
        let value = json::parse(line.as_bytes())
            .map_err(|error| LineError(format!("not JSON: {:?}", error.kind)))?;
        let document = Document::strict(value)
            .map_err(|error| LineError(format!("not JSON of one meaning: {:?}", error.kind)))?;
        let root = document.root();
        only(root, "the line", &MEMBERS)?;
        let budget = root
            .get("budget")
            .ok_or_else(|| LineError("no member `budget`".to_string()))?;
        only(budget, "budget", &BUDGET_MEMBERS)?;
        let profile = text(root, "profile")?;
        if profile != DEBUG && profile != RELEASE {
            return Err(LineError(format!(
                "profile is `{profile}`, neither `{DEBUG}` nor `{RELEASE}`"
            )));
        }
        Ok(Report {
            name: text(root, "benchmark")?,
            input: text(root, "input")?,
            profile,
            calls: figure(root, "calls")?,
            allocations: figure(root, "allocations")?,
            frees: figure(root, "frees")?,
            bytes: figure(root, "bytes")?,
            peak_live: figure(root, "peak_live")?,
            instructions: optional(root, "instructions")?,
            time_ns: optional(root, "time_ns")?,
            runs: u32::try_from(figure(root, "runs")?)
                .map_err(|_| LineError("runs is too large".to_string()))?,
            budget: Budget {
                allocations: within(optional(budget, "allocations"))?,
                peak_live: within(optional(budget, "peak_live"))?,
                instructions: within(optional(budget, "instructions"))?,
            },
        })
    }
}

/// The members of a line, and those of its budget.
const MEMBERS: [&str; 12] = [
    "benchmark",
    "input",
    "profile",
    "calls",
    "allocations",
    "frees",
    "bytes",
    "peak_live",
    "instructions",
    "time_ns",
    "runs",
    "budget",
];
const BUDGET_MEMBERS: [&str; 3] = ["allocations", "peak_live", "instructions"];

/// Appends `text` as a JSON string (RFC 8259, section 7: the quotation
/// mark, the reverse solidus and the characters below U+0020 are escaped).
fn string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Appends a figure, or `null` for one that was not read.
fn number(out: &mut String, figure: Option<u64>) {
    match figure {
        Some(figure) => out.push_str(&figure.to_string()),
        None => out.push_str("null"),
    }
}

/// Refuses a value that is no object or has a member not in `names`.
fn only(node: Node<'_, '_>, what: &str, names: &[&str]) -> Result<(), LineError> {
    let members = node
        .value()
        .members()
        .ok_or_else(|| LineError(format!("{what} is not an object")))?;
    match members
        .iter()
        .find(|member| !names.contains(&member.name.as_ref()))
    {
        Some(member) => Err(LineError(format!(
            "{what} has an unknown member `{}`",
            member.name
        ))),
        None => Ok(()),
    }
}

/// The member `name`, which must be a string.
fn text(node: Node<'_, '_>, name: &str) -> Result<String, LineError> {
    match node.get(name).map(|member| member.value()) {
        Some(Value::String(text)) => Ok(text.to_string()),
        Some(_) => Err(LineError(format!("{name} is not a string"))),
        None => Err(LineError(format!("no member `{name}`"))),
    }
}

/// The member `name`, which must be a whole number that is not negative,
/// or `null`.
fn optional(node: Node<'_, '_>, name: &str) -> Result<Option<u64>, LineError> {
    match node.get(name).map(|member| member.value()) {
        Some(Value::Null) => Ok(None),
        Some(Value::Number(Number::Int(figure))) => u64::try_from(*figure)
            .map(Some)
            .map_err(|_| LineError(format!("{name} is negative"))),
        Some(_) => Err(LineError(format!("{name} is not a whole number"))),
        None => Err(LineError(format!("no member `{name}`"))),
    }
}

/// The member `name`, which must be a whole number that is not negative.
fn figure(node: Node<'_, '_>, name: &str) -> Result<u64, LineError> {
    optional(node, name)?.ok_or_else(|| LineError(format!("{name} is null")))
}

/// Says of an error that it is one of the budget.
fn within(member: Result<Option<u64>, LineError>) -> Result<Option<u64>, LineError> {
    member.map_err(|error| LineError(format!("budget: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Counters that a test moves by hand.
    #[derive(Default)]
    struct Fake {
        now: Cell<Snapshot>,
        resets: Cell<u32>,
        clock_reads: Cell<u32>,
    }

    impl Fake {
        fn change(&self, change: impl FnOnce(&mut Snapshot)) {
            let mut now = self.now.get();
            change(&mut now);
            self.now.set(now);
        }

        /// A block of `bytes` is allocated.
        fn allocate(&self, bytes: u64) {
            self.change(|now| {
                now.allocations += 1;
                now.bytes += bytes;
                now.live += bytes;
                now.peak_live = now.peak_live.max(now.live);
            });
        }

        /// A block of `bytes` is given back.
        fn free(&self, bytes: u64) {
            self.change(|now| {
                now.frees += 1;
                now.live -= bytes;
            });
        }
    }

    impl Counters for Fake {
        fn snapshot(&self) -> Snapshot {
            self.clock_reads.set(self.clock_reads.get() + 1);
            self.now.get()
        }

        fn heap(&self) -> Snapshot {
            Snapshot {
                instructions: None,
                time_ns: None,
                ..self.now.get()
            }
        }

        fn reset_peak(&self) {
            self.resets.set(self.resets.get() + 1);
            self.change(|now| now.peak_live = now.live);
        }
    }

    fn setup(mode: Mode) -> Setup<'static> {
        Setup {
            name: "fake",
            input: b"abc",
            budget: Budget::default(),
            mode,
            debug: false,
        }
    }

    // spec: rules:tdd:22
    // CLAUDE.md, "Test-driven development", table of kinds: "Benchmark |
    // Time, peak memory and allocation count stay inside the budget".
    // Phase plan E0, 6.8: "one run for the deterministic counters after a
    // warm-up". The first call (the warm-up) allocates five blocks that
    // stay, every later call three blocks of 10, 20 and 30 bytes of which
    // it frees the first two. One call therefore costs 3 allocations, 2
    // frees, 60 bytes, and holds 60 bytes at once above what was live
    // before it. Before the benchmark 1,000 bytes were live and the peak
    // had been 5,000: neither is the workload's.
    #[test]
    fn the_counters_are_those_of_one_call_after_the_warm_up() {
        let fake = Fake::default();
        fake.change(|now| {
            now.live = 1_000;
            now.peak_live = 5_000;
            now.allocations = 77;
        });
        let calls = Cell::new(0u32);
        let report = bench(&setup(Mode::Full), &fake, &mut || {
            if calls.get() == 0 {
                for _ in 0..5 {
                    fake.allocate(7);
                }
            }
            calls.set(calls.get() + 1);
            fake.allocate(10);
            fake.allocate(20);
            fake.allocate(30);
            fake.free(10);
            fake.free(20);
        });
        assert_eq!((report.allocations, report.frees, report.bytes), (3, 2, 60));
        assert_eq!(report.peak_live, 60);
        assert_eq!(report.calls, 1);
        // One warm-up, one counted call, eleven timed calls.
        assert_eq!(calls.get(), 13);
        assert_eq!(report.name, "fake");
        assert_eq!(report.profile, "release");
    }

    // spec: rules:resources:1
    // CLAUDE.md, "Resource accounting": "Every hot path has a benchmark
    // that records time, peak memory and allocation count on fixed input."
    // Phase plan E0, 5.1: wall time is the "median of 11 runs", the macOS
    // instruction count the "minimum of 11". The thirteen calls take 1,000,
    // 900, then 50, 40, 30, 20, 10, 60, 70, 80, 90, 100, 110 nanoseconds:
    // the median of the last eleven is 60, and neither the warm-up nor the
    // counted call is among them. They execute 9, 8, then 107, 106, 105,
    // 104, 103, 102, 101, 108, 109, 110, 111 instructions: the minimum of
    // the last eleven is 101.
    #[test]
    fn the_time_is_the_median_and_the_instructions_the_minimum_of_eleven_calls() {
        let fake = Fake::default();
        fake.change(|now| {
            now.time_ns = Some(5);
            now.instructions = Some(1);
        });
        let times = [1_000, 900, 50, 40, 30, 20, 10, 60, 70, 80, 90, 100, 110];
        let work = [9, 8, 107, 106, 105, 104, 103, 102, 101, 108, 109, 110, 111];
        let call = Cell::new(0usize);
        let report = bench(&setup(Mode::Full), &fake, &mut || {
            let index = call.get();
            call.set(index + 1);
            fake.change(|now| {
                now.time_ns = now.time_ns.map(|t| t + times[index]);
                now.instructions = now.instructions.map(|i| i + work[index]);
            });
        });
        assert_eq!(report.time_ns, Some(60));
        assert_eq!(report.instructions, Some(101));
        assert_eq!(report.runs, 11);
        assert_eq!(TIME_RUNS, 11);
    }

    // spec: none - phase plan E0, 2.3: `instructions()` is `None` on Linux,
    // where "Callgrind measures from outside"; a clock may be missing as
    // well. Counters that do not read one of the two report nothing for it,
    // never 0.
    #[test]
    fn a_counter_that_is_not_read_is_reported_as_missing() {
        let fake = Fake::default();
        let report = bench(&setup(Mode::Full), &fake, &mut || fake.allocate(1));
        assert_eq!((report.time_ns, report.instructions), (None, None));
        assert_eq!(report.runs, 11);
        assert_eq!(report.allocations, 1);
    }

    // spec: none - phase plan E0, 5.1: Callgrind counts the runs with N and
    // 2N calls and the two runs of each must agree (`BN003`). Reading the
    // clock is not a fixed number of instructions: on Linux the read
    // retries when it meets an update of the kernel's time, which happens
    // more often under load (seen 2026-12-09: 6858332 and 6858330 for
    // `prop_256_cases --repeat 2` during a gate). So in that mode the
    // clock is never read, only the counters of the heap.
    #[test]
    fn repeat_mode_never_reads_the_clock() {
        let fake = Fake::default();
        let report = bench(&setup(Mode::Repeat(3)), &fake, &mut || fake.allocate(4));
        assert_eq!(fake.clock_reads.get(), 0);
        assert_eq!((report.allocations, report.peak_live), (3, 12));
        assert_eq!((report.time_ns, report.instructions), (None, None));
    }

    // spec: none - phase plan E0, 5.1: "Start-up cost is removed by running
    // the workload N and 2N times and taking the difference." In that mode
    // the workload is called exactly N times, with no warm-up and no timed
    // call, and the counters are the sum over the N calls.
    #[test]
    fn repeat_mode_calls_the_workload_exactly_n_times() {
        for n in [1u64, 2, 5] {
            let fake = Fake::default();
            fake.change(|now| now.time_ns = Some(0));
            let calls = Cell::new(0u64);
            let report = bench(&setup(Mode::Repeat(n)), &fake, &mut || {
                calls.set(calls.get() + 1);
                fake.allocate(8);
            });
            assert_eq!(calls.get(), n);
            assert_eq!(report.calls, n);
            assert_eq!(report.allocations, n);
            assert_eq!(report.peak_live, 8 * n);
            assert_eq!((report.runs, report.time_ns), (0, None));
        }
    }

    // spec: none - phase plan E0, 5.1: peak live heap bytes are a gated
    // counter of the benchmark, so the peak must be the workload's: it is
    // reset before the counted call and not again before the figure is
    // read.
    #[test]
    fn the_peak_is_reset_once_before_the_counted_call() {
        let fake = Fake::default();
        let report = bench(&setup(Mode::Full), &fake, &mut || {
            fake.allocate(100);
            fake.free(100);
        });
        assert_eq!(report.peak_live, 100);
        assert_eq!(fake.resets.get(), 1);
    }

    // spec: rules:resources:7
    // CLAUDE.md, "Resource accounting": "State measurements honestly:
    // machine, build profile, input, and number of runs." The report names
    // the profile, the number of timed runs, and the input by the SHA-256
    // of the bytes that fix it; the digest of "abc" is the first example of
    // FIPS 180-4's example document (row `SHA256-examples:1:..`), written
    // out here.
    #[test]
    fn the_report_names_profile_runs_and_the_input_by_its_hash() {
        let fake = Fake::default();
        let mut debug = setup(Mode::Full);
        debug.debug = true;
        let report = bench(&debug, &fake, &mut || {});
        assert_eq!(report.profile, "debug");
        assert_eq!(
            report.input,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(report.runs, 11);
    }

    fn report(allocations: u64, peak_live: u64, budget: Budget) -> Report {
        Report {
            name: "x".to_string(),
            input: "00".to_string(),
            profile: "release".to_string(),
            calls: 1,
            allocations,
            frees: 0,
            bytes: 0,
            peak_live,
            instructions: None,
            time_ns: None,
            runs: 0,
            budget,
        }
    }

    // spec: plan:4:2
    // docs/plan.md, section 4, phase exit: "every benchmark is inside its
    // budget, or has an entry in" the ledger. Phase plan E0, 4.1: "budget
    // violation fails"; 5.2: "exceeding it fails `BN002` whatever the
    // history". A counter at its bound is inside, one above is not; a
    // counter without a bound is never over.
    #[test]
    fn a_counter_above_its_budget_is_over_and_one_at_it_is_not() {
        let both = Budget {
            allocations: Some(8),
            peak_live: Some(512),
            instructions: None,
        };
        assert_eq!(report(8, 512, both).over_budget(), []);
        assert_eq!(
            report(9, 512, both).over_budget(),
            [Over {
                counter: "allocations",
                budget: 8,
                measured: 9
            }]
        );
        assert_eq!(
            report(8, 513, both).over_budget(),
            [Over {
                counter: "peak_live",
                budget: 512,
                measured: 513
            }]
        );
        assert_eq!(report(9, 513, both).over_budget().len(), 2);
        assert_eq!(
            report(
                0,
                0,
                Budget {
                    allocations: Some(0),
                    ..Budget::default()
                }
            )
            .over_budget(),
            []
        );
        assert_eq!(
            report(
                1,
                0,
                Budget {
                    allocations: Some(0),
                    ..Budget::default()
                }
            )
            .over_budget()
            .len(),
            1
        );
        assert_eq!(
            report(u64::MAX, u64::MAX, Budget::default()).over_budget(),
            []
        );
        assert_eq!(
            Over {
                counter: "allocations",
                budget: 8,
                measured: 9
            }
            .to_string(),
            "allocations is 9, the budget is 8"
        );
    }

    // spec: none - phase plan E0, 5.1: a bound is for one call; in repeat
    // mode the counters are the sum of N calls, so the bound is N times
    // as large. The peak is not a sum: its bound stays.
    #[test]
    fn in_repeat_mode_the_allocation_budget_is_per_call() {
        let budget = Budget {
            allocations: Some(8),
            peak_live: Some(100),
            instructions: None,
        };
        let mut three = report(24, 100, budget);
        three.calls = 3;
        assert_eq!(three.over_budget(), []);
        three.allocations = 25;
        assert_eq!(
            three.over_budget(),
            [Over {
                counter: "allocations",
                budget: 24,
                measured: 25
            }]
        );
        three.allocations = 24;
        three.peak_live = 101;
        assert_eq!(three.over_budget().len(), 1);
    }

    // spec: plan:6:68
    // docs/plan.md, section 6: "a regression of a deterministic counter
    // beyond 1 % fails the gate". Phase plan E0, 4.1: "threshold
    // arithmetic: old 10,000 → new 10,100 passes, 10,101 fails (`new × 100
    // > old × 101`)". A baseline of 0 allows nothing; below 100 the
    // allowance is less than one unit, so every increase fails; the
    // products do not overflow.
    #[test]
    fn one_percent_above_the_baseline_passes_and_one_unit_more_fails() {
        assert!(!exceeds_baseline(10_000, 10_100));
        assert!(exceeds_baseline(10_000, 10_101));
        assert!(!exceeds_baseline(10_000, 10_000));
        assert!(!exceeds_baseline(10_000, 0));
        assert!(!exceeds_baseline(0, 0));
        assert!(exceeds_baseline(0, 1));
        assert!(!exceeds_baseline(99, 99));
        assert!(exceeds_baseline(99, 100));
        assert!(!exceeds_baseline(100, 101));
        assert!(exceeds_baseline(100, 102));
        assert!(!exceeds_baseline(u64::MAX, u64::MAX));
        assert!(!exceeds_baseline(u64::MAX - 1, u64::MAX));
        assert!(exceeds_baseline(u64::MAX / 2, u64::MAX));
    }

    const LINE: &str = "{\"benchmark\":\"sim_store_1000_steps\",\"input\":\"ab12\",\
        \"profile\":\"release\",\"calls\":1,\"allocations\":7000,\"frees\":6990,\
        \"bytes\":123456,\"peak_live\":4096,\"instructions\":null,\"time_ns\":250000,\
        \"runs\":11,\"budget\":{\"allocations\":8000,\"peak_live\":null,\
        \"instructions\":600}}";

    fn line_report() -> Report {
        Report {
            name: "sim_store_1000_steps".to_string(),
            input: "ab12".to_string(),
            profile: "release".to_string(),
            calls: 1,
            allocations: 7_000,
            frees: 6_990,
            bytes: 123_456,
            peak_live: 4_096,
            instructions: None,
            time_ns: Some(250_000),
            runs: 11,
            budget: Budget {
                allocations: Some(8_000),
                peak_live: None,
                instructions: Some(600),
            },
        }
    }

    // spec: none - phase plan E0, 2.2: `bench` gives "one JSON line per
    // benchmark"; section 2: output is "without timestamps or absolute
    // paths". The line is written out by hand: the members in this order,
    // a missing figure as `null`, no space, no line feed.
    #[test]
    fn the_report_is_one_line_of_json_with_its_members_in_a_fixed_order() {
        assert_eq!(line_report().to_json_line(), LINE);
        assert!(!LINE.contains('\n'));
    }

    // spec: none - phase plan E0, 2.2: "one JSON line per benchmark", read
    // back by `cargo xtask bench`. The hand-written line gives the
    // hand-written report, also with its members in another order.
    #[test]
    fn a_line_is_read_back_whatever_the_order_of_its_members() {
        assert_eq!(Report::parse_line(LINE), Ok(line_report()));
        let other = "{\"runs\":0,\"calls\":2,\"allocations\":1,\"frees\":2,\"bytes\":3,\
            \"peak_live\":4,\"instructions\":5,\"time_ns\":null,\"benchmark\":\"b\",\
            \"input\":\"\",\"profile\":\"debug\",\"budget\":{\"instructions\":null,\
            \"peak_live\":9,\"allocations\":null}}";
        let read = Report::parse_line(other).unwrap();
        assert_eq!(read.name, "b");
        assert_eq!((read.calls, read.allocations, read.frees), (2, 1, 2));
        assert_eq!((read.bytes, read.peak_live, read.runs), (3, 4, 0));
        assert_eq!((read.instructions, read.time_ns), (Some(5), None));
        assert_eq!(read.profile, "debug");
        assert_eq!(
            read.budget,
            Budget {
                allocations: None,
                peak_live: Some(9),
                instructions: None
            }
        );
    }

    // spec: none - phase plan E0, section 2: "a gate never exits 0 when it
    // could not run". A line that is not a whole report is an error that
    // names what is wrong, never a report with a figure made up: each case
    // is the good line with one change.
    #[test]
    fn a_line_that_is_not_a_whole_report_is_an_error() {
        let cases = [
            ("", "not JSON"),
            ("[1]", "not an object"),
            (&LINE.replace("\"calls\":1,", ""), "calls"),
            (&LINE.replace("\"calls\":1", "\"calls\":-1"), "calls"),
            (&LINE.replace("\"calls\":1", "\"calls\":1.5"), "calls"),
            (&LINE.replace("\"calls\":1", "\"calls\":null"), "calls"),
            (&LINE.replace("7000", "\"7000\""), "allocations"),
            (&LINE.replace("\"runs\":11", "\"runs\":4294967296"), "runs"),
            (&LINE.replace("\"time_ns\":250000,", ""), "time_ns"),
            (
                &LINE.replace("\"time_ns\":250000", "\"time_ns\":\"x\""),
                "time_ns",
            ),
            (&LINE.replace("\"sim_store_1000_steps\"", "5"), "benchmark"),
            (
                &LINE.replace("\"profile\":\"release\"", "\"profile\":\"fast\""),
                "profile",
            ),
            (&LINE.replace("\"peak_live\":null,", ""), "budget"),
            (
                &LINE.replace(
                    "{\"allocations\":8000,\"peak_live\":null,\"instructions\":600}",
                    "7",
                ),
                "budget",
            ),
            (
                &LINE.replace("\"runs\":11,", "\"runs\":11,\"more\":1,"),
                "more",
            ),
            (
                &LINE.replace("\"instructions\":600", "\"instructions\":600,\"x\":1"),
                "x",
            ),
            (
                &LINE.replace("\"runs\":11,", "\"runs\":11,\"runs\":11,"),
                "runs",
            ),
        ];
        for (line, named) in cases {
            let error = Report::parse_line(line).expect_err(line);
            assert!(error.0.contains(named), "{line}: {error}");
        }
    }

    // spec: none - RFC 8259, section 7: a quotation mark, a reverse solidus
    // and the control characters must be escaped in a string. The harness
    // writes whatever name it is given so that the line stays JSON.
    #[test]
    fn a_name_with_a_quotation_mark_is_escaped_and_read_back() {
        let mut report = line_report();
        report.name = "a\"b\\c\n".to_string();
        let line = report.to_json_line();
        assert!(
            line.starts_with("{\"benchmark\":\"a\\\"b\\\\c\\n\","),
            "{line}"
        );
        assert_eq!(Report::parse_line(&line), Ok(report));
    }

    // spec: none - RFC 8259, section 7: the characters that must be escaped
    // are "the control characters (U+0000 through U+001F)". U+001F is the
    // last of them and is written \u001f; the space, U+0020, is the first
    // character that stands for itself.
    #[test]
    fn the_last_control_character_is_escaped_and_the_space_is_not() {
        let mut report = line_report();
        report.name = "a b\u{1f}c".to_string();
        let line = report.to_json_line();
        assert!(
            line.starts_with("{\"benchmark\":\"a b\\u001fc\","),
            "{line}"
        );
    }
    // spec: plan:3.7:21
    // Design plan, 3.7: "at least 10 runs, median". By hand: of 7, 1, 9
    // the middle one is 7; of 8, 2, 4, 10 the two in the middle are 4 and
    // 8, whose mean is 6; of 1 and 4 the mean 2.5 is rounded down.
    #[test]
    fn the_median_of_an_odd_and_of_an_even_number_of_runs() {
        assert_eq!(median(&[7, 1, 9]), Some(7));
        assert_eq!(median(&[8, 2, 4, 10]), Some(6));
        assert_eq!(median(&[1, 4]), Some(2));
        assert_eq!(median(&[5]), Some(5));
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[u64::MAX, u64::MAX]), Some(u64::MAX));
        assert_eq!(median(&[u64::MAX, u64::MAX - 3]), Some(u64::MAX - 2));
        // Eleven runs, the number `bench` times: the sixth in order.
        assert_eq!(median(&[11, 3, 9, 1, 7, 5, 2, 10, 4, 8, 6]), Some(6));
    }
}
