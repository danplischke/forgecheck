//! What one test process under a mutant came to, and what a mutant's test
//! came to after its re-runs. Phase plan E0, 6.10, "Mutant runs" (the
//! outcome table) and "Concurrency and memory". Nothing here runs a
//! program: the pool hands in the limiter's report lines and the memory
//! guard's log lines.

use testkit::json::{self, Document, Node, Number, Value};

/// `SIGHUP`, `SIGINT`, `SIGKILL` and `SIGTERM` (the same numbers on macOS
/// and Linux): the signals a test receives only from outside its own code,
/// or from itself. Every other signal is one of its own.
const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
pub(super) const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;

/// One MiB.
const MIB: u64 = 1 << 20;

/// Which limit of `testrt-limit` stopped a test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// The CPU time of the test's tree.
    Cpu,
    /// The wall time.
    Wall,
    /// The footprint of the test's tree.
    Memory,
    /// The number of its live descendants.
    Processes,
    /// The CPU rate of its tree, which fell below its floor: it waits
    /// instead of working.
    Blocked,
}

/// A process the limiter saw during a test, named as the guard names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// Its identifier.
    pub pid: i32,
    /// When it started, in µs since 1970.
    pub start_us: u64,
}

/// One report line of `testrt-limit serve`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The token of the request.
    pub token: String,
    /// The exit code, when the test exited.
    pub exit: Option<i32>,
    /// The signal, when a signal ended it.
    pub signal: Option<i32>,
    /// The limit that stopped it, if one did.
    pub limit: Option<Limit>,
    /// The CPU time of the test's own process from `wait4`, in µs.
    pub cpu_us: u64,
    /// The CPU time of the tree as sampled, in µs.
    pub tree_cpu_us: u64,
    /// Its wall time, in µs.
    pub wall_us: u64,
    /// The largest footprint of the tree, in bytes.
    pub peak: u64,
    /// Every process of the tree the limiter saw, the test first.
    pub processes: Vec<Seen>,
}

/// What the limiter answered to one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The test ran.
    Report(Report),
    /// The test could not be started: a fault of the tools, which stops
    /// the run.
    Fault {
        /// The token of the request; empty when the request was not read.
        token: String,
        /// The limiter's message.
        message: String,
    },
}

/// Reads one answer line of the limiter.
///
/// # Errors
///
/// A line that is not a report or a fault as `testrt-limit` writes them:
/// the run stops (plan 6.10: "a report that does not parse ... stops the
/// run with exit 2 naming the test").
pub fn answer(line: &[u8]) -> Result<Answer, String> {
    let value = json::parse(line).map_err(|error| format!("not JSON: {error:?}"))?;
    let document = Document::strict(value).map_err(|error| format!("not an answer: {error:?}"))?;
    let root = document.root();
    let token = text(&root, "token")?;
    if root.get("fault").is_some() {
        let message = text(&root, "fault")?;
        return Ok(Answer::Fault { token, message });
    }
    let (exit, signal) = match (optional(&root, "exit")?, optional(&root, "signal")?) {
        (Some(code), None) => (Some(small(code, "exit")?), None),
        (None, Some(signal)) => (None, Some(small(signal, "signal")?)),
        _ => return Err("exactly one of `exit` and `signal` must be a number".to_string()),
    };
    let limit = match root.get("limit").map(|node| node.value()) {
        Some(Value::Null) => None,
        Some(Value::String(word)) => Some(match word.as_ref() {
            "cpu" => Limit::Cpu,
            "wall" => Limit::Wall,
            "memory" => Limit::Memory,
            "processes" => Limit::Processes,
            "blocked" => Limit::Blocked,
            other => return Err(format!("`limit` names no limit: {other}")),
        }),
        _ => return Err("`limit` must be null or a word".to_string()),
    };
    let processes = root
        .get("processes")
        .and_then(|node| node.elements())
        .ok_or("`processes` must be an array")?
        .map(|process| {
            Ok(Seen {
                pid: small(whole(&process, "pid")?, "pid")?,
                start_us: whole(&process, "start_us")?,
            })
        })
        .collect::<Result<Vec<Seen>, String>>()?;
    Ok(Answer::Report(Report {
        token,
        exit,
        signal,
        limit,
        cpu_us: whole(&root, "cpu_us")?,
        tree_cpu_us: whole(&root, "tree_cpu_us")?,
        wall_us: whole(&root, "wall_us")?,
        peak: whole(&root, "peak")?,
        processes,
    }))
}

/// The string member `name` of `node`.
fn text(node: &Node<'_, '_>, name: &str) -> Result<String, String> {
    match node.get(name).map(|member| member.value()) {
        Some(Value::String(text)) => Ok(text.to_string()),
        _ => Err(format!("`{name}` must be a string")),
    }
}

/// The member `name` of `node`, a whole number of 0 or more.
fn whole(node: &Node<'_, '_>, name: &str) -> Result<u64, String> {
    match node.get(name).map(|member| member.value()) {
        Some(Value::Number(Number::Int(value))) => {
            u64::try_from(*value).map_err(|_| format!("`{name}` must be 0 or more"))
        }
        _ => Err(format!("`{name}` must be a whole number")),
    }
}

/// The member `name` of `node`, null or a whole number of 0 or more.
fn optional(node: &Node<'_, '_>, name: &str) -> Result<Option<u64>, String> {
    match node.get(name).map(|member| member.value()) {
        Some(Value::Null) => Ok(None),
        _ => whole(node, name).map(Some),
    }
}

/// `value` as an `i32`.
fn small(value: u64, name: &str) -> Result<i32, String> {
    i32::try_from(value).map_err(|_| format!("`{name}` is too large"))
}

/// The rule under which the memory guard killed a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// Over 8 GiB on its own.
    PerProcess,
    /// The largest while all together held over 24 GiB.
    Total,
    /// The largest over 1 GiB under memory pressure.
    Pressure,
}

/// One kill of the memory guard, from its log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kill {
    /// The process.
    pub pid: i32,
    /// When it started, in µs since 1970.
    pub start_us: u64,
    /// Its footprint when it was killed, in bytes (whole MiB).
    pub footprint: u64,
    /// Why.
    pub rule: Rule,
}

/// Reads one line of the guard's log: `<seconds> killed <pid> started
/// <µs> <executable> at <MiB> MiB (<rule>)`. Any other line (the guard's
/// start, a line cut short) is `None`.
pub fn kill_line(line: &str) -> Option<Kill> {
    let (head, rule) = line.strip_suffix(')')?.rsplit_once(" (")?;
    let rule = match rule {
        "PerProcess" => Rule::PerProcess,
        "Total" => Rule::Total,
        "Pressure" => Rule::Pressure,
        _ => return None,
    };
    let (head, mib) = head.strip_suffix(" MiB")?.rsplit_once(" at ")?;
    let mut words = head.splitn(6, ' ');
    let _seconds: u64 = words.next()?.parse().ok()?;
    (words.next()? == "killed").then_some(())?;
    let pid = words.next()?.parse().ok()?;
    (words.next()? == "started").then_some(())?;
    let start_us = words.next()?.parse().ok()?;
    words.next().filter(|path| !path.is_empty())?;
    Some(Kill {
        pid,
        start_us,
        footprint: mib.parse::<u64>().ok()?.checked_mul(MIB)?,
        rule,
    })
}

/// What a test did in the coverage pass, without a mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Baseline {
    /// The CPU time of its tree, in µs.
    pub cpu_us: u64,
    /// Its wall time, in µs.
    pub wall_us: u64,
    /// The largest footprint of its tree, in bytes.
    pub peak: u64,
}

/// The limits of one test run, as the limiter takes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// CPU time of the tree, in ms.
    pub cpu_ms: u64,
    /// Wall time, in ms.
    pub wall_ms: u64,
    /// Footprint of the tree, in MiB.
    pub mem_mib: u64,
    /// Wall time after which a tree below its CPU rate floor is blocked,
    /// in ms; 0 with `block_ppm` 0 checks nothing.
    pub block_ms: u64,
    /// The floor of the tree's CPU rate, in CPU time per million of wall
    /// time.
    pub block_ppm: u64,
}

/// The limits of a test with `baseline`: CPU the larger of 0.2 s and
/// three times its CPU time, wall the larger of 1 s and ten times its wall
/// time, both doubled for a confirming re-run; memory the larger of
/// 256 MiB and four times its peak, at most 896 MiB. After the larger of
/// 0.25 s and three times its wall time (doubled likewise), a tree whose
/// CPU rate is below a tenth of the baseline's is blocked.
pub fn limits(baseline: &Baseline, doubled: bool) -> Limits {
    let factor = if doubled { 2 } else { 1 };
    let ms = |us: u64| us.div_ceil(1000);
    Limits {
        cpu_ms: ms(baseline.cpu_us.saturating_mul(3)).max(200) * factor,
        wall_ms: ms(baseline.wall_us.saturating_mul(10)).max(1000) * factor,
        mem_mib: baseline
            .peak
            .saturating_mul(4)
            .div_ceil(MIB)
            .clamp(256, 896),
        block_ms: ms(baseline.wall_us.saturating_mul(3)).max(250) * factor,
        block_ppm: match baseline.wall_us {
            0 => 0,
            wall => u64::try_from(u128::from(baseline.cpu_us) * 100_000 / u128::from(wall))
                .unwrap_or(u64::MAX),
        },
    }
}

/// Whether a test is too large to run under the memory limit with twice
/// its peak to spare (`MU007`): a peak above 448 MiB.
pub fn too_large(baseline: &Baseline) -> bool {
    baseline.peak > 448 * MIB
}

/// What one run of a test came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// It passed.
    Passed,
    /// It failed: the mutant is detected.
    Killed,
    /// A time limit stopped it; `confirm` asks for a re-run with the limit
    /// doubled.
    TimedOut {
        /// Whether a re-run decides.
        confirm: bool,
    },
    /// The machine, not the mutant, ended it.
    Environment,
    /// A `SIGKILL`, `SIGTERM`, `SIGINT` or `SIGHUP` that neither the
    /// limiter nor the guard explains.
    Unexplained(i32),
}

/// What [`end`] decides by besides the report.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// The test in the coverage pass.
    pub baseline: &'a Baseline,
    /// The limits the test ran under.
    pub limits: Limits,
    /// The guard's kills logged since the run began.
    pub kills: &'a [Kill],
    /// Whether the machine's memory pressure was above normal.
    pub pressure: bool,
    /// Whether the log has been read again after the guard's interval.
    pub read_again: bool,
}

/// The end of the test `report` describes; `None` when it ended by a
/// `SIGKILL` that nothing explains yet and the guard's log is to be read
/// again after its interval.
pub fn end(report: &Report, context: &Context<'_>) -> Option<End> {
    let matched = context.kills.iter().filter(|kill| {
        report
            .processes
            .iter()
            .any(|seen| seen.pid == kill.pid && seen.start_us == kill.start_us)
    });
    let mut machine = false;
    for kill in matched {
        let below = kill.footprint < context.baseline.peak.saturating_mul(4);
        if kill.rule == Rule::PerProcess || !below {
            return Some(End::Killed);
        }
        machine = true;
    }
    if machine {
        return Some(End::Environment);
    }
    match report.limit {
        Some(Limit::Memory | Limit::Processes) => return Some(End::Killed),
        Some(Limit::Blocked) => return Some(End::TimedOut { confirm: false }),
        Some(Limit::Cpu) => {
            let limit_us = context.limits.cpu_ms.saturating_mul(1000);
            let confirm = limit_us < context.baseline.cpu_us.saturating_mul(5);
            return Some(End::TimedOut { confirm });
        }
        Some(Limit::Wall) => {
            // Blocked: the tree's CPU rate fell below a tenth of the
            // coverage pass's: `tree / wall < cpu₀ / (10 × wall₀)`.
            let rate = u128::from(report.tree_cpu_us) * u128::from(context.baseline.wall_us) * 10;
            let blocked = rate < u128::from(context.baseline.cpu_us) * u128::from(report.wall_us);
            return Some(End::TimedOut { confirm: !blocked });
        }
        None => {}
    }
    let Some(signal) = report.signal else {
        return Some(if report.exit == Some(0) {
            End::Passed
        } else {
            End::Killed
        });
    };
    if signal == SIGKILL && !context.read_again {
        return None;
    }
    let within = report.peak <= context.limits.mem_mib.saturating_mul(MIB);
    if signal == SIGKILL && context.pressure && within {
        return Some(End::Environment);
    }
    if [SIGHUP, SIGINT, SIGKILL, SIGTERM].contains(&signal) {
        return Some(End::Unexplained(signal));
    }
    Some(End::Killed)
}

/// What the result of one test under a mutant is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// It passed: the next covering test runs.
    Passed,
    /// It detected the mutant.
    Killed,
    /// It timed out: detected.
    TimedOut,
    /// Twice the machine: `undecided`, `MU009`.
    Undecided,
}

/// How a test is run again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    /// Alone, after the pool has drained (an *environment* end).
    Alone,
    /// In the pool, with the time limits doubled (a timeout to confirm).
    Doubled,
    /// In the pool, as before (an unexplained signal).
    Again,
}

/// A test's result, or how to run it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    /// The result.
    Done(Verdict),
    /// It is run once more.
    Retry(Retry),
}

/// The result of a test from its first end and, after a re-run, its
/// second; a second run is never followed by a third.
pub fn settle(first: End, again: Option<End>) -> Settled {
    let Some(second) = again else {
        return match first {
            End::Passed => Settled::Done(Verdict::Passed),
            End::Killed => Settled::Done(Verdict::Killed),
            End::TimedOut { confirm: false } => Settled::Done(Verdict::TimedOut),
            End::TimedOut { confirm: true } => Settled::Retry(Retry::Doubled),
            End::Environment => Settled::Retry(Retry::Alone),
            End::Unexplained(_) => Settled::Retry(Retry::Again),
        };
    };
    Settled::Done(match second {
        End::Passed => Verdict::Passed,
        End::Killed | End::Unexplained(_) => Verdict::Killed,
        End::TimedOut { .. } => Verdict::TimedOut,
        End::Environment => Verdict::Undecided,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEAK: u64 = 100 * MIB;

    fn baseline() -> Baseline {
        Baseline {
            cpu_us: 100_000,
            wall_us: 150_000,
            peak: PEAK,
        }
    }

    /// A report of a test (pid 10, started at 1000) whose grandchild is
    /// 12 (started at 1200).
    fn report(exit: Option<i32>, signal: Option<i32>, limit: Option<Limit>) -> Report {
        Report {
            token: "t".to_string(),
            exit,
            signal,
            limit,
            cpu_us: 1,
            tree_cpu_us: 1,
            wall_us: 2,
            peak: PEAK,
            processes: vec![
                Seen {
                    pid: 10,
                    start_us: 1000,
                },
                Seen {
                    pid: 11,
                    start_us: 1100,
                },
                Seen {
                    pid: 12,
                    start_us: 1200,
                },
            ],
        }
    }

    fn kill(pid: i32, start_us: u64, mib: u64, rule: Rule) -> Kill {
        Kill {
            pid,
            start_us,
            footprint: mib * MIB,
            rule,
        }
    }

    fn decide(report: &Report, kills: &[Kill], pressure: bool, read_again: bool) -> Option<End> {
        decide_with(&baseline(), report, kills, pressure, read_again)
    }

    /// [`end`] for a test with `base` under its first limits.
    fn decide_with(
        base: &Baseline,
        report: &Report,
        kills: &[Kill],
        pressure: bool,
        read_again: bool,
    ) -> Option<End> {
        end(
            report,
            &Context {
                baseline: base,
                limits: limits(base, false),
                kills,
                pressure,
                read_again,
            },
        )
    }

    // spec: none - phase plan E0, 6.10, the outcome table, *killed*: "it
    // exits with a non-zero code (a failed assertion is 101)"; a test that
    // exits 0 passed.
    #[test]
    fn an_exit_code_decides_without_a_signal() {
        assert_eq!(
            decide(&report(Some(101), None, None), &[], false, false),
            Some(End::Killed)
        );
        assert_eq!(
            decide(&report(Some(1), None, None), &[], false, false),
            Some(End::Killed)
        );
        assert_eq!(
            decide(&report(Some(0), None, None), &[], false, false),
            Some(End::Passed)
        );
    }

    // spec: none - phase plan E0, 6.10, *killed*: "it ends by one of its
    // own signals: SIGABRT ..., SIGSEGV or SIGBUS ..., SIGILL, SIGTRAP,
    // SIGFPE, and every other signal (SIGPIPE, SIGALRM, SIGXCPU, SIGUSR1,
    // SIGUSR2, SIGSYS and the rest)". The numbers are macOS's
    // (<sys/signal.h>).
    #[test]
    fn every_own_signal_is_killed() {
        for signal in [6, 11, 10, 4, 5, 8, 13, 14, 24, 30, 31, 12, 3, 7] {
            let end = decide(&report(None, Some(signal), None), &[], false, true);
            assert_eq!(end, Some(End::Killed), "signal {signal}");
        }
    }

    // spec: none - phase plan E0, 6.10, *killed*: "the memory guard killed
    // it or one of its descendants under its per-process rule (8 GiB)"; the
    // guard's lines "decide before the exit code".
    #[test]
    fn a_per_process_kill_of_the_test_or_a_grandchild_is_killed() {
        let test = [kill(10, 1000, 9000, Rule::PerProcess)];
        let grandchild = [kill(12, 1200, 9000, Rule::PerProcess)];
        assert_eq!(
            decide(&report(None, Some(9), None), &test, false, false),
            Some(End::Killed)
        );
        assert_eq!(
            decide(&report(Some(0), None, None), &grandchild, false, false),
            Some(End::Killed)
        );
    }

    // spec: none - phase plan E0, 6.10, *environment*: "the guard killed
    // the test or a descendant under its total or pressure rule at a
    // footprint below four times that process tree's peak in the coverage
    // pass"; *killed*: "under its total or pressure rule at four times its
    // coverage peak or more". The grandchild's kill decides before the
    // test's exit 101.
    #[test]
    fn a_total_or_pressure_kill_is_the_machine_below_four_times_the_peak() {
        for rule in [Rule::Total, Rule::Pressure] {
            let below = [kill(10, 1000, 399, rule)];
            let at = [kill(10, 1000, 400, rule)];
            let test = report(None, Some(9), None);
            assert_eq!(decide(&test, &below, false, false), Some(End::Environment));
            assert_eq!(decide(&test, &at, false, false), Some(End::Killed));
            let failed = report(Some(101), None, None);
            let below = [kill(12, 1200, 399, rule)];
            let at = [kill(12, 1200, 400, rule)];
            assert_eq!(
                decide(&failed, &below, false, false),
                Some(End::Environment)
            );
            assert_eq!(decide(&failed, &at, false, false), Some(End::Killed));
        }
    }

    // spec: none - phase plan E0, 6.10: "a reused process id therefore
    // never matches". A line for pid 10 with another start says nothing
    // about this test; its SIGKILL is still unexplained, so the log is to
    // be read again.
    #[test]
    fn a_line_for_a_reused_pid_does_not_match() {
        let other = [kill(10, 999, 9000, Rule::PerProcess)];
        assert_eq!(
            decide(&report(Some(0), None, None), &other, false, false),
            Some(End::Passed)
        );
        assert_eq!(
            decide(&report(None, Some(9), None), &other, false, false),
            None
        );
    }

    // spec: none - phase plan E0, 6.10: "When the test or a descendant
    // ended by a SIGKILL that the limiter did not send and no line matches
    // yet, the pool reads the log again after the guard's interval"; the
    // line found at the second read decides.
    #[test]
    fn a_sigkill_without_a_line_reads_the_log_again() {
        let killed = report(None, Some(9), None);
        assert_eq!(decide(&killed, &[], false, false), None);
        let late = [kill(11, 1100, 9000, Rule::PerProcess)];
        assert_eq!(decide(&killed, &late, false, true), Some(End::Killed));
        assert_eq!(decide(&killed, &[], false, true), Some(End::Unexplained(9)));
    }

    // spec: none - phase plan E0, 6.10, *environment*: "A SIGKILL that
    // neither the limiter nor the guard sent, at a footprint within the
    // limiter's limit, while the memory pressure the limiter samples ... is
    // above normal" (the kernel's own pressure kill). Above the limit it
    // is not the kernel's.
    #[test]
    fn an_unexplained_sigkill_under_pressure_is_the_machine() {
        let killed = report(None, Some(9), None);
        assert_eq!(decide(&killed, &[], true, true), Some(End::Environment));
        let large = Report {
            peak: 401 * MIB,
            ..report(None, Some(9), None)
        };
        assert_eq!(decide(&large, &[], true, true), Some(End::Unexplained(9)));
        let at_limit = Report {
            peak: 400 * MIB,
            ..report(None, Some(9), None)
        };
        assert_eq!(decide(&at_limit, &[], true, true), Some(End::Environment));
        let terminated = report(None, Some(15), None);
        assert_eq!(
            decide(&terminated, &[], true, true),
            Some(End::Unexplained(15))
        );
    }

    // spec: none - phase plan E0, 6.10, *killed*: "SIGKILL, SIGTERM, SIGINT
    // and SIGHUP that neither the limiter nor a guard line explains are
    // counted here too, after one re-run in the pool gives the same end".
    #[test]
    fn an_outside_signal_is_unexplained_and_killed_when_it_recurs() {
        for signal in [9, 15, 2, 1] {
            let end = decide(&report(None, Some(signal), None), &[], false, true);
            assert_eq!(end, Some(End::Unexplained(signal)));
            let first = End::Unexplained(signal);
            assert_eq!(settle(first, None), Settled::Retry(Retry::Again));
            assert_eq!(settle(first, Some(first)), Settled::Done(Verdict::Killed));
            assert_eq!(
                settle(first, Some(End::Passed)),
                Settled::Done(Verdict::Passed)
            );
        }
    }

    // spec: none - phase plan E0, 6.10, *killed*: "the limiter's memory
    // limit fired"; and the process limit ("reports `processes`, counted
    // killed").
    #[test]
    fn the_memory_and_process_limits_are_killed() {
        for limit in [Limit::Memory, Limit::Processes] {
            let end = decide(&report(None, Some(9), Some(limit)), &[], true, false);
            assert_eq!(end, Some(End::Killed));
        }
    }

    // spec: none - phase plan E0, 6.10, *timed out*: the CPU limit "the
    // larger of 0.2 s and three times its CPU time"; the wall limit "the
    // larger of 1 s and ten times its wall time"; the memory limit "the
    // larger of 256 MiB and four times the tree's peak in the coverage
    // pass, capped at 896 MiB"; the re-run "with the limit doubled".
    #[test]
    fn the_limits_follow_the_coverage_pass() {
        let small = Baseline {
            cpu_us: 10_000,
            wall_us: 20_000,
            peak: 10 * MIB,
        };
        let expected = Limits {
            cpu_ms: 200,
            wall_ms: 1000,
            mem_mib: 256,
            block_ms: 250,
            block_ppm: 50_000,
        };
        assert_eq!(limits(&small, false), expected);
        let large = Baseline {
            cpu_us: 100_001,
            wall_us: 150_000,
            peak: 100 * MIB + 1,
        };
        let expected = Limits {
            cpu_ms: 301,
            wall_ms: 1500,
            mem_mib: 401,
            block_ms: 450,
            block_ppm: 66_667,
        };
        assert_eq!(limits(&large, false), expected);
        let doubled = Limits {
            cpu_ms: 602,
            wall_ms: 3000,
            mem_mib: 401,
            block_ms: 900,
            block_ppm: 66_667,
        };
        assert_eq!(limits(&large, true), doubled);
        // A test that took no wall time in the coverage pass has no rate.
        let instant = Baseline {
            wall_us: 0,
            ..large
        };
        assert_eq!(limits(&instant, false).block_ppm, 0);
        let huge = Baseline {
            peak: 300 * MIB,
            ..large
        };
        assert_eq!(limits(&huge, false).mem_mib, 896);
    }

    // spec: none - phase plan E0, 6.10: "a test whose coverage peak is
    // above 448 MiB, so that it would have less than twice its peak, is
    // MU007".
    #[test]
    fn a_peak_above_448_mib_is_too_large() {
        let at = Baseline {
            cpu_us: 0,
            wall_us: 0,
            peak: 448 * MIB,
        };
        assert!(!too_large(&at));
        assert!(too_large(&Baseline {
            peak: 448 * MIB + 1,
            ..at
        }));
    }

    /// The CPU timeout of a test whose coverage CPU time is `cpu_us`.
    fn cpu_timeout(cpu_us: u64) -> Option<End> {
        let base = Baseline {
            cpu_us,
            wall_us: 1,
            peak: PEAK,
        };
        decide_with(
            &base,
            &report(None, Some(9), Some(Limit::Cpu)),
            &[],
            false,
            false,
        )
    }

    // spec: none - phase plan E0, 6.10, *timed out*: "every wall-limit
    // timeout" and "every CPU timeout whose limit was under five times the
    // test's CPU time (the 3 × t case and floor timeouts of tests between
    // 40 and 67 ms)" are confirmed by a re-run with the limit doubled; "A
    // floor timeout with five or more times the test's time is not
    // re-run."
    #[test]
    fn a_timeout_is_confirmed_unless_the_floor_gave_five_times_the_time() {
        assert_eq!(cpu_timeout(100_000), Some(End::TimedOut { confirm: true }));
        assert_eq!(cpu_timeout(50_000), Some(End::TimedOut { confirm: true }));
        assert_eq!(cpu_timeout(40_001), Some(End::TimedOut { confirm: true }));
        assert_eq!(cpu_timeout(40_000), Some(End::TimedOut { confirm: false }));
        assert_eq!(cpu_timeout(1_000), Some(End::TimedOut { confirm: false }));
        let wall = decide(&report(None, Some(9), Some(Limit::Wall)), &[], false, false);
        assert_eq!(wall, Some(End::TimedOut { confirm: true }));
        let confirm = End::TimedOut { confirm: true };
        assert_eq!(settle(confirm, None), Settled::Retry(Retry::Doubled));
        assert_eq!(
            settle(confirm, Some(confirm)),
            Settled::Done(Verdict::TimedOut)
        );
        assert_eq!(
            settle(confirm, Some(End::Passed)),
            Settled::Done(Verdict::Passed)
        );
        let unconfirmed = End::TimedOut { confirm: false };
        assert_eq!(settle(unconfirmed, None), Settled::Done(Verdict::TimedOut));
    }

    // spec: none - phase plan E0, 6.10, *timed out*: a wall timeout whose
    // tree used CPU at less than a tenth of the rate of the coverage pass
    // waited instead of working: it is blocked, and a re-run would only
    // wait twice as long, so it is decided at once.
    #[test]
    fn a_wall_timeout_of_a_blocked_test_is_not_run_again() {
        let wall = |tree_cpu_us: u64, wall_us: u64| {
            let mut report = report(None, Some(9), Some(Limit::Wall));
            report.tree_cpu_us = tree_cpu_us;
            report.wall_us = wall_us;
            decide(&report, &[], false, false)
        };
        // The baseline: 100 ms of CPU in 150 ms; a tenth of that rate over
        // 1.5 s is 100 ms.
        assert_eq!(
            wall(9_000, 1_500_000),
            Some(End::TimedOut { confirm: false })
        );
        assert_eq!(
            wall(99_999, 1_500_000),
            Some(End::TimedOut { confirm: false })
        );
        assert_eq!(
            wall(100_000, 1_500_000),
            Some(End::TimedOut { confirm: true })
        );
        assert_eq!(
            wall(1_400_000, 1_500_000),
            Some(End::TimedOut { confirm: true })
        );
        // A test that used no CPU in the coverage pass has no rate to fall
        // below.
        let idle = Baseline {
            cpu_us: 0,
            ..baseline()
        };
        let mut report = report(None, Some(9), Some(Limit::Wall));
        report.tree_cpu_us = 0;
        report.wall_us = 1_500_000;
        assert_eq!(
            decide_with(&idle, &report, &[], false, false),
            Some(End::TimedOut { confirm: true })
        );
        // The limiter stopped it early for that reason.
        let blocked = decide(
            &self::report(None, Some(9), Some(Limit::Blocked)),
            &[],
            false,
            false,
        );
        assert_eq!(blocked, Some(End::TimedOut { confirm: false }));
    }

    // spec: none - phase plan E0, 6.10, *environment*: "Such a mutant is
    // run again after the pool has drained, alone; its second result
    // counts. ... A second environment does not stop the run: the mutant is
    // reported as `undecided`".
    #[test]
    fn an_environment_end_is_run_alone_and_a_second_is_undecided() {
        let machine = End::Environment;
        assert_eq!(settle(machine, None), Settled::Retry(Retry::Alone));
        assert_eq!(
            settle(machine, Some(machine)),
            Settled::Done(Verdict::Undecided)
        );
        assert_eq!(
            settle(machine, Some(End::Killed)),
            Settled::Done(Verdict::Killed)
        );
        assert_eq!(settle(End::Passed, None), Settled::Done(Verdict::Passed));
        assert_eq!(settle(End::Killed, None), Settled::Done(Verdict::Killed));
        let timeout = End::TimedOut { confirm: true };
        assert_eq!(
            settle(timeout, Some(machine)),
            Settled::Done(Verdict::Undecided)
        );
        assert_eq!(
            settle(End::Unexplained(9), Some(End::Unexplained(15))),
            Settled::Done(Verdict::Killed)
        );
    }

    // spec: none - the report line as `testrt-limit` writes it
    // (tools/testrt/src/limit.rs, `Report::line`), held by hand.
    #[test]
    fn a_report_line_is_read() {
        let line = br#"{"token":"t1","exit":101,"signal":null,"limit":null,"cpu_us":5,"tree_cpu_us":7,"wall_us":9,"peak":4096,"processes":[{"pid":10,"start_us":1000,"first_us":0,"last_us":20},{"pid":12,"start_us":1200,"first_us":20,"last_us":20}]}"#;
        let expected = Report {
            token: "t1".to_string(),
            exit: Some(101),
            signal: None,
            limit: None,
            cpu_us: 5,
            tree_cpu_us: 7,
            wall_us: 9,
            peak: 4096,
            processes: vec![
                Seen {
                    pid: 10,
                    start_us: 1000,
                },
                Seen {
                    pid: 12,
                    start_us: 1200,
                },
            ],
        };
        assert_eq!(answer(line), Ok(Answer::Report(expected)));
        let line = br#"{"token":"t2","exit":null,"signal":9,"limit":"wall","cpu_us":0,"tree_cpu_us":0,"wall_us":0,"peak":0,"processes":[]}"#;
        let Ok(Answer::Report(report)) = answer(line) else {
            panic!("{:?}", answer(line));
        };
        assert_eq!((report.signal, report.limit), (Some(9), Some(Limit::Wall)));
        for (word, limit) in [
            ("cpu", Limit::Cpu),
            ("memory", Limit::Memory),
            ("processes", Limit::Processes),
            ("blocked", Limit::Blocked),
        ] {
            let text = format!(
                r#"{{"token":"t","exit":null,"signal":9,"limit":"{word}","cpu_us":0,"tree_cpu_us":0,"wall_us":0,"peak":0,"processes":[]}}"#
            );
            let read = answer(text.as_bytes()).map(|answer| match answer {
                Answer::Report(report) => report.limit,
                Answer::Fault { .. } => None,
            });
            assert_eq!(read, Ok(Some(limit)));
        }
    }

    // spec: none - the fault line as `testrt-limit` writes it (`fault`).
    #[test]
    fn a_fault_line_is_read() {
        assert_eq!(
            answer(br#"{"token":"t3","fault":"cannot start /x: No such file"}"#),
            Ok(Answer::Fault {
                token: "t3".to_string(),
                message: "cannot start /x: No such file".to_string(),
            })
        );
    }

    // spec: none - phase plan E0, 6.10: "a report that does not parse ...
    // stops the run". Each line breaks one rule: not JSON, no token, both
    // or neither of exit and signal, an unknown limit, a negative or
    // missing number, a process without a start.
    #[test]
    fn a_broken_report_line_is_an_error() {
        let good = r#"{"token":"t","exit":0,"signal":null,"limit":null,"cpu_us":0,"tree_cpu_us":0,"wall_us":0,"peak":0,"processes":[]}"#;
        assert!(answer(good.as_bytes()).is_ok());
        for broken in [
            "not json".to_string(),
            good.replace(r#""token":"t","#, ""),
            good.replace(r#""signal":null"#, r#""signal":9"#),
            good.replace(r#""exit":0"#, r#""exit":null"#),
            good.replace(r#""limit":null"#, r#""limit":"disk""#),
            good.replace(r#""peak":0"#, r#""peak":-1"#),
            good.replace(r#""wall_us":0,"#, ""),
            good.replace(r#""cpu_us":0,"#, ""),
            good.replace(r#""processes":[]"#, r#""processes":[{"pid":3}]"#),
        ] {
            assert!(answer(broken.as_bytes()).is_err(), "{broken}");
        }
    }

    // spec: none - the kill line as `testrt-memguard` writes it
    // (tools/testrt/src/memguard.rs, `line`), held by hand; the executable
    // may hold spaces; the guard's start line and a cut line are not kills.
    #[test]
    fn a_kill_line_is_read() {
        let line = "1765400100 killed 30 started 1765400000123456 /repo/a at 9221 MiB (PerProcess)";
        assert_eq!(
            kill_line(line),
            Some(kill(30, 1_765_400_000_123_456, 9221, Rule::PerProcess))
        );
        let spaced = "1 killed 31 started 7 /Users/x/My Tests/b c at 12 MiB (Total)";
        assert_eq!(kill_line(spaced), Some(kill(31, 7, 12, Rule::Total)));
        let pressure = "1 killed 32 started 8 /p at 1025 MiB (Pressure)";
        assert_eq!(kill_line(pressure), Some(kill(32, 8, 1025, Rule::Pressure)));
        // The executable is the rest of the line after the start, even
        // when it begins with a space.
        let leading = "1 killed 33 started 9  x at 3 MiB (Total)";
        assert_eq!(kill_line(leading), Some(kill(33, 9, 3, Rule::Total)));
        for other in [
            "testrt-memguard 61493 watching [\"/repo\"]: 8 GiB per process, 24 GiB in all",
            "1765400100 killed 30 started 1765400000123456 /repo/a at 9221 MiB",
            "1 killed 30 /repo/a at 9221 MiB (PerProcess)",
            "1 killed 30 started 7 /p at 9 MiB (Hunger)",
            "1 killed x started 7 /p at 9 MiB (Total)",
            "",
        ] {
            assert_eq!(kill_line(other), None, "{other}");
        }
    }
}
