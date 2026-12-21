//! What the mutant runs read besides the limiter's reports, and when they
//! read it again: the memory guard's log, the machine's memory pressure,
//! the sweep's lines, the limits of a block's check, and the queue of
//! runs whose `SIGKILL` waits for the guard's interval. Phase plan E0,
//! 6.10, "Mutant runs" and "Concurrency and memory". Nothing here runs a
//! program or reads a clock: the runner hands in the texts and the time.

use super::coverage::Id;
use super::outcome::{Baseline, Kill, Limits, Report, kill_line, limits};
use testkit::json::{self, Document, Number, Value};

/// The guard's interval in microseconds: a `SIGKILL` that no line
/// explains yet is decided again after it (`testrt-memguard` scans every
/// 250 ms).
pub const GUARD_INTERVAL_US: u64 = 250_000;

/// How many mutant runs lie between two sweeps and guard checks.
pub const SWEEP_EVERY: usize = 1_000;

/// The value of `FORGECHECK_MUTANT` that turns `id` on (`runtime::write_line`
/// without the line break).
pub fn mutant_value(id: Id) -> String {
    format!("{:016x}:{}", id.0, id.1)
}

/// The guard's kills in the part of its log written since the run began;
/// every other line (its start, a pressure note) is no kill.
pub fn kills(log: &str) -> Vec<Kill> {
    log.lines().filter_map(kill_line).collect()
}

/// Whether the memory pressure that `sysctl -n
/// kern.memorystatus_vm_pressure_level` printed is above normal (1 is
/// normal, 2 warning, 4 critical).
///
/// # Errors
///
/// The text is not one number.
pub fn pressure(text: &str) -> Result<bool, String> {
    text.trim()
        .parse::<u32>()
        .map(|level| level > 1)
        .map_err(|_| format!("the memory pressure level is not a number: {text:?}"))
}

/// A process the sweep killed (`MU008`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Swept {
    /// Its process id.
    pub pid: i32,
    /// Its executable.
    pub executable: String,
    /// Its working directory.
    pub dir: String,
}

/// The processes `testrt-limit sweep` printed, one JSON object per line.
///
/// # Errors
///
/// A line that is not such an object stops the run.
pub fn swept(text: &str) -> Result<Vec<Swept>, String> {
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            let wrong = |why: &str| format!("line {} of the sweep: {why}: {line:?}", index + 1);
            let value = json::parse(line.as_bytes()).map_err(|_| wrong("not JSON"))?;
            if !matches!(value, Value::Object(_)) {
                return Err(wrong("not an object"));
            }
            let document = Document::strict(value).map_err(|_| wrong("not an object"))?;
            let root = document.root();
            let text = |name: &str| match root.get(name).map(|node| node.value()) {
                Some(Value::String(text)) => Ok(text.to_string()),
                _ => Err(wrong(&format!("`{name}` must be a string"))),
            };
            let pid = match root.get("pid").map(|node| node.value()) {
                Some(Value::Number(Number::Int(pid))) => i32::try_from(*pid).ok(),
                _ => None,
            }
            .filter(|pid| *pid > 0)
            .ok_or_else(|| wrong("`pid` must be a process id"))?;
            Ok(Swept {
                pid,
                executable: text("executable")?,
                dir: text("dir")?,
            })
        })
        .collect()
}

/// The limits of a block's check: the program's tests run together, as
/// under `cargo test`, so their times and peaks add up, and the limits are
/// those of a doubled run of that sum, without the blocked limit: a check
/// that waits is waited for.
pub fn check_limits<'a>(baselines: impl Iterator<Item = &'a Baseline>) -> Limits {
    let sum = baselines.fold(
        Baseline {
            cpu_us: 0,
            wall_us: 0,
            peak: 0,
        },
        |sum, one| Baseline {
            cpu_us: sum.cpu_us.saturating_add(one.cpu_us),
            wall_us: sum.wall_us.saturating_add(one.wall_us),
            peak: sum.peak.saturating_add(one.peak),
        },
    );
    Limits {
        block_ms: 0,
        block_ppm: 0,
        ..limits(&sum, true)
    }
}

/// Whether a block's check passed: every test passed, within the limits.
pub fn passed(report: &Report) -> bool {
    report.limit.is_none() && report.signal.is_none() && report.exit == Some(0)
}

/// Runs whose end waits for the guard's interval, each with the time at
/// which it is decided again.
#[derive(Debug)]
pub struct Later<T> {
    waiting: Vec<(u64, T)>,
}

impl<T> Default for Later<T> {
    fn default() -> Self {
        Later {
            waiting: Vec::new(),
        }
    }
}

impl<T> Later<T> {
    /// Queues `item`, seen at `now_us`, for the end of the guard's
    /// interval.
    pub fn push(&mut self, now_us: u64, item: T) {
        self.waiting
            .push((now_us.saturating_add(GUARD_INTERVAL_US), item));
    }

    /// The items due at `now_us`, in the order they were queued.
    pub fn due(&mut self, now_us: u64) -> Vec<T> {
        let (due, rest) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|(at, _)| *at <= now_us);
        self.waiting = rest;
        due.into_iter().map(|(_, item)| item).collect()
    }

    /// How long after `now_us` the first item is due; `None` when none
    /// waits.
    pub fn wait_us(&self, now_us: u64) -> Option<u64> {
        self.waiting
            .iter()
            .map(|(at, _)| at.saturating_sub(now_us))
            .min()
    }

    /// Whether no item waits.
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutants::outcome::{Context, End, Seen, end};

    const MIB: u64 = 1 << 20;

    const BASELINE: Baseline = Baseline {
        cpu_us: 10_000,
        wall_us: 20_000,
        peak: 100 * MIB,
    };

    // spec: none - phase plan E0, 6.10, "Mutant runs": each covering test
    // runs "with `FORGECHECK_MUTANT=<id>`"; the switch reads
    // `<file key in hexadecimal>:<local number in decimal>` (`runtime.rs`,
    // `active`), the form its trace line has.
    #[test]
    fn a_mutant_is_named_as_its_trace_line_names_it() {
        assert_eq!(mutant_value((0xab, 3)), "00000000000000ab:3");
        assert_eq!(mutant_value((u64::MAX, 0)), "ffffffffffffffff:0");
        assert_eq!(
            format!("{}\n", mutant_value((0x1234, 4_000_000_000))),
            "0000000000001234:4000000000\n"
        );
    }

    // spec: none - phase plan E0, 6.10, "Concurrency and memory": the
    // guard's lines are read from its log; only kill lines count (the line
    // as `testrt-memguard` writes it, tools/testrt/src/memguard.rs).
    #[test]
    fn the_guard_log_gives_its_kills_only() {
        let log = "testrt-memguard 61493 watching [\"/repo\"]: 8 GiB per process, 24 GiB in all\n\
                   1765450000 killed 4242 started 1765449999000123 /t/x at 9000 MiB (PerProcess)\n\
                   not a line of the guard\n";
        let found = kills(log);
        assert_eq!(found.len(), 1, "{found:?}");
        let kill = found.first().unwrap();
        assert_eq!((kill.pid, kill.start_us), (4242, 1_765_449_999_000_123));
        assert!(kills("").is_empty());
    }

    // spec: none - phase plan E0, 6.10, "Mutant runs": "while the memory
    // pressure ... (`kern.memorystatus_vm_pressure_level`) is above
    // normal"; the levels are those of `sysctl` on macOS: 1 normal,
    // 2 warning, 4 critical.
    #[test]
    fn pressure_above_normal_is_a_level_over_one() {
        assert_eq!(pressure("1\n"), Ok(false));
        assert_eq!(pressure("2\n"), Ok(true));
        assert_eq!(pressure("4"), Ok(true));
        assert_eq!(
            pressure("high\n"),
            Err("the memory pressure level is not a number: \"high\\n\"".to_string())
        );
        assert!(pressure("").is_err());
    }

    // spec: none - the lines of `testrt-limit sweep` (phase plan E0, 6.10,
    // as built in A19a sub-step 4c): one JSON object per killed process
    // with `pid`, `executable` and `dir`; `MU008` names each.
    #[test]
    fn the_sweep_names_each_process_it_killed() {
        let text = "{\"pid\":77,\"executable\":\"/r/target/mutants/build/debug/x\",\"dir\":\"/\"}\n\
                    {\"pid\":78,\"executable\":\"/bin/sleep\",\"dir\":\"/r/target/mutants/tree\"}\n";
        assert_eq!(
            swept(text),
            Ok(vec![
                Swept {
                    pid: 77,
                    executable: "/r/target/mutants/build/debug/x".to_string(),
                    dir: "/".to_string(),
                },
                Swept {
                    pid: 78,
                    executable: "/bin/sleep".to_string(),
                    dir: "/r/target/mutants/tree".to_string(),
                },
            ])
        );
        assert_eq!(
            swept("{\"pid\":1,\"executable\":\"x\",\"dir\":\"/\"}\n").map(|s| s[0].pid),
            Ok(1)
        );
        assert_eq!(swept(""), Ok(Vec::new()));
        for (line, why) in [
            ("killed 77", "not JSON"),
            ("[77]", "not an object"),
            (
                "{\"pid\":0,\"executable\":\"x\",\"dir\":\"/\"}",
                "`pid` must be a process id",
            ),
            (
                "{\"pid\":-3,\"executable\":\"x\",\"dir\":\"/\"}",
                "`pid` must be a process id",
            ),
            (
                "{\"pid\":\"7\",\"executable\":\"x\",\"dir\":\"/\"}",
                "`pid` must be a process id",
            ),
            ("{\"pid\":7,\"dir\":\"/\"}", "`executable` must be a string"),
            (
                "{\"pid\":7,\"executable\":\"x\",\"dir\":3}",
                "`dir` must be a string",
            ),
        ] {
            assert_eq!(
                swept(&format!("{line}\n")),
                Err(format!("line 1 of the sweep: {why}: {line:?}")),
                "{line}"
            );
        }
    }

    // spec: none - phase plan E0, 6.10, "Mutant runs" and as built in
    // sub-step 6b: after a program block the pool "runs that program's
    // tests once unmutated"; they run side by side in one process, so
    // their CPU and wall times and their peaks add up, under the doubled
    // limits of `outcome::limits` (CPU 6 ×, wall 20 ×, memory capped),
    // without the CPU rate floor: an unmutated check is never cut short.
    #[test]
    fn a_check_runs_under_the_doubled_limits_of_its_tests_together() {
        let one = Baseline {
            cpu_us: 100_000,
            wall_us: 200_000,
            peak: 30 * MIB,
        };
        let two = Baseline {
            cpu_us: 50_000,
            wall_us: 100_000,
            peak: 20 * MIB,
        };
        assert_eq!(
            check_limits([one, two].iter()),
            Limits {
                block_ms: 0,
                block_ppm: 0,
                ..limits(
                    &Baseline {
                        cpu_us: 150_000,
                        wall_us: 300_000,
                        peak: 50 * MIB,
                    },
                    true
                )
            }
        );
        assert_eq!(
            check_limits([one, two].iter()),
            Limits {
                cpu_ms: 900,
                wall_ms: 6_000,
                mem_mib: 256,
                block_ms: 0,
                block_ppm: 0,
            }
        );
        // The peaks add up from nothing: 100 MiB is 400 MiB, not more.
        let large = Baseline {
            cpu_us: 0,
            wall_us: 0,
            peak: 100 * MIB,
        };
        assert_eq!(check_limits([large].iter()).mem_mib, 400);
        assert_eq!(
            check_limits([].iter()),
            Limits {
                cpu_ms: 400,
                wall_ms: 2_000,
                mem_mib: 256,
                block_ms: 0,
                block_ppm: 0,
            }
        );
    }

    fn report(exit: Option<i32>, signal: Option<i32>) -> Report {
        Report {
            token: "k0".to_string(),
            exit,
            signal,
            limit: None,
            cpu_us: 1,
            tree_cpu_us: 1,
            wall_us: 1,
            peak: 0,
            processes: vec![Seen {
                pid: 4242,
                start_us: 1_765_449_999_000_123,
            }],
        }
    }

    // spec: none - phase plan E0, 6.10, as built in sub-step 6b: a check
    // that fails makes the block's kills undecided again; it passes only
    // when the program exits 0 within its limits.
    #[test]
    fn a_check_passes_only_with_exit_zero_and_no_limit() {
        assert!(passed(&report(Some(0), None)));
        assert!(!passed(&report(Some(101), None)));
        assert!(!passed(&report(None, Some(9))));
        let mut stopped = report(Some(0), None);
        stopped.limit = Some(crate::mutants::outcome::Limit::Memory);
        assert!(!passed(&stopped));
    }

    // spec: none - phase plan E0, 6.10, "Concurrency and memory": "When
    // the test or a descendant ended by a `SIGKILL` that the limiter did
    // not send and no line matches yet, the pool reads the log again after
    // the guard's interval of 250 ms ... (tested with an injected clock
    // and a late line)".
    #[test]
    fn a_kill_without_a_line_is_decided_again_after_the_interval_with_the_late_line() {
        let killed = report(None, Some(9));
        let late = kills(
            "1765450000 killed 4242 started 1765449999000123 /t/x at 9000 MiB (PerProcess)\n",
        );
        let context = |kills: &'static [Kill], read_again| Context {
            baseline: &BASELINE,
            limits: limits(&BASELINE, false),
            kills,
            pressure: false,
            read_again,
        };
        assert_eq!(end(&killed, &context(&[], false)), None);
        let mut later = Later::default();
        assert!(later.is_empty());
        assert_eq!(later.wait_us(1_000), None);
        later.push(1_000, "m3");
        later.push(2_000, "m4");
        assert_eq!(later.wait_us(1_000), Some(250_000));
        assert_eq!(later.due(250_999), Vec::<&str>::new());
        assert_eq!(later.wait_us(250_999), Some(1));
        assert_eq!(later.due(251_000), vec!["m3"]);
        assert_eq!(later.wait_us(251_000), Some(1_000));
        assert!(!later.is_empty());
        assert_eq!(later.due(u64::MAX), vec!["m4"]);
        assert!(later.is_empty());
        let late: &'static [Kill] = Box::leak(late.into_boxed_slice());
        assert_eq!(end(&killed, &context(late, true)), Some(End::Killed));
        assert_eq!(end(&killed, &context(&[], true)), Some(End::Unexplained(9)));
    }

    // spec: none - the queue keeps every item: two runs due at the same
    // time are both decided, in their order.
    #[test]
    fn runs_due_together_are_all_decided_in_order() {
        let mut later = Later::default();
        later.push(0, 1);
        later.push(0, 2);
        later.push(u64::MAX, 3);
        assert_eq!(later.wait_us(0), Some(GUARD_INTERVAL_US));
        assert_eq!(later.due(GUARD_INTERVAL_US), vec![1, 2]);
        assert_eq!(later.wait_us(u64::MAX - 1), Some(1));
        assert_eq!(later.due(u64::MAX), vec![3]);
    }
}
