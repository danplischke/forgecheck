//! What the coverage pass learns from one test: whether it passes without
//! a mutant (`MU003` when not), whether it is cheap enough to be run under
//! mutants (`MU007` when not), its baseline, and the mutants whose switch
//! it reached. Phase plan E0, 6.10, "Coverage pass" and "Tests and
//! `mutants-tests.tsv`". Nothing here runs a program.

use super::outcome::{Baseline, Limit, Limits, Report, too_large};
use std::collections::BTreeSet;

/// A mutant as the switch names it: the key of its file and its local
/// number.
pub type Id = (u64, u32);

/// The limits of a test in the coverage pass: the 5 s of CPU time above
/// which a test is `MU007`, a wall time of twelve times that for a test
/// that waits, and a footprint above the 448 MiB of `MU007` that stays
/// within the guard's pressure floor of 1 GiB.
pub const LIMITS: Limits = Limits {
    cpu_ms: 5_000,
    wall_ms: 60_000,
    mem_mib: 1_024,
    block_ms: 0,
    block_ppm: 0,
};

/// What one test came to in the coverage pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cover {
    /// It passed within the limits: its baseline.
    Ran(Baseline),
    /// It failed without a mutant (`MU003`): why.
    Failed(String),
    /// It passed or was stopped, but costs too much to run under
    /// mutants (`MU007`): why.
    Costly(String),
}

/// What the test of `report` came to, run under `limits`.
pub fn judge(report: &Report, limits: &Limits) -> Cover {
    let cpu = || format!("uses more than {} ms of CPU time", limits.cpu_ms);
    match report.limit {
        Some(Limit::Cpu) => return Cover::Costly(cpu()),
        Some(Limit::Memory) => {
            return Cover::Costly(format!("needs more than {} MiB", limits.mem_mib));
        }
        Some(Limit::Wall) => {
            return Cover::Failed(format!(
                "takes more than {} ms of wall time",
                limits.wall_ms
            ));
        }
        Some(Limit::Processes) => {
            return Cover::Failed("has more than 256 processes at once".to_string());
        }
        Some(Limit::Blocked) => {
            return Cover::Failed("waits: its CPU rate fell below its floor".to_string());
        }
        None => {}
    }
    match (report.signal, report.exit) {
        (Some(signal), _) => return Cover::Failed(format!("ends by signal {signal}")),
        (None, Some(0)) => {}
        (None, code) => {
            return Cover::Failed(format!("exits with {}", code.unwrap_or_default()));
        }
    }
    let baseline = Baseline {
        cpu_us: report.cpu_us.max(report.tree_cpu_us),
        wall_us: report.wall_us,
        peak: report.peak,
    };
    if baseline.cpu_us > limits.cpu_ms.saturating_mul(1000) {
        Cover::Costly(cpu())
    } else if too_large(&baseline) {
        Cover::Costly(format!(
            "needs {} MiB, more than 448 MiB",
            baseline.peak.div_ceil(1 << 20)
        ))
    } else {
        Cover::Ran(baseline)
    }
}

/// The mutants a trace file names, each once.
///
/// # Errors
///
/// A line that is not `<file key in hexadecimal>:<number>`, with its
/// 1-based number.
pub fn trace(text: &str) -> Result<BTreeSet<Id>, String> {
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(format!(
            "line {}: the trace does not end with a line break",
            text.lines().count()
        ));
    }
    let digits =
        |text: &str, radix: u32| !text.is_empty() && text.chars().all(|c| c.is_digit(radix));
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            line.split_once(':')
                // mutant-equivalent: (replace 16 with 17, replace 10 with 11)
                // a key with `g` or a number with `a` passes the filter, but
                // neither parses in radix 16 or 10 below: the same error.
                .filter(|(file, local)| digits(file, 16) && digits(local, 10))
                .and_then(|(file, local)| {
                    Some((u64::from_str_radix(file, 16).ok()?, local.parse().ok()?))
                })
                .ok_or_else(|| format!("line {}: not `<file key>:<number>`: {line:?}", index + 1))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    fn report(exit: Option<i32>, signal: Option<i32>, limit: Option<Limit>) -> Report {
        Report {
            token: "c1".to_string(),
            exit,
            signal,
            limit,
            cpu_us: 30_000,
            tree_cpu_us: 40_000,
            wall_us: 90_000,
            peak: 20 * MIB,
            processes: Vec::new(),
        }
    }

    // spec: none - phase plan E0, 6.10, "Coverage pass": the pass gives,
    // per test, "whether it passes without a mutant ..., its CPU and wall
    // time"; the CPU time is that of the test's tree, the larger of what
    // `wait4` gave and the sampled total (the samples miss the last 20 ms,
    // `wait4` misses the descendants).
    #[test]
    fn a_test_that_passes_gives_its_baseline() {
        assert_eq!(
            judge(&report(Some(0), None, None), &LIMITS),
            Cover::Ran(Baseline {
                cpu_us: 40_000,
                wall_us: 90_000,
                peak: 20 * MIB,
            })
        );
        let mut alone = report(Some(0), None, None);
        alone.cpu_us = 50_000;
        assert_eq!(
            judge(&alone, &LIMITS),
            Cover::Ran(Baseline {
                cpu_us: 50_000,
                wall_us: 90_000,
                peak: 20 * MIB,
            })
        );
    }

    // spec: none - phase plan E0, 6.10, "Coverage pass": a test "that
    // fails is `MU003`: mutation results over a red suite say nothing";
    // a test that waits past the wall limit, or that starts processes
    // without bound, fails too.
    #[test]
    fn a_test_that_fails_without_a_mutant_is_mu003() {
        for (report, why) in [
            (report(Some(101), None, None), "exits with 101"),
            (report(Some(1), None, None), "exits with 1"),
            (report(None, Some(6), None), "ends by signal 6"),
            (report(None, Some(9), None), "ends by signal 9"),
            (
                report(None, Some(9), Some(Limit::Wall)),
                "takes more than 60000 ms of wall time",
            ),
            (
                report(None, Some(9), Some(Limit::Processes)),
                "has more than 256 processes at once",
            ),
        ] {
            assert_eq!(
                judge(&report, &LIMITS),
                Cover::Failed(why.to_string()),
                "{why}"
            );
        }
    }

    // spec: none - phase plan E0, 6.10, "Tests and `mutants-tests.tsv`": "A
    // test not on that list that uses more than 5 s of CPU time in the
    // coverage pass is `MU007`"; "Mutant runs": "a test whose coverage peak
    // is above 448 MiB ... is `MU007`". The limits of the pass stop such a
    // test, and one the limiter's samples let through is judged by its
    // numbers; the limit decides before the exit code, since a stopped
    // test ends by a signal.
    #[test]
    fn a_test_that_costs_too_much_is_mu007() {
        let cpu = "uses more than 5000 ms of CPU time";
        for (report, why) in [
            (report(None, Some(9), Some(Limit::Cpu)), cpu.to_string()),
            (
                report(None, Some(9), Some(Limit::Memory)),
                "needs more than 1024 MiB".to_string(),
            ),
            (
                Report {
                    tree_cpu_us: 5_000_001,
                    ..report(Some(0), None, None)
                },
                cpu.to_string(),
            ),
            (
                Report {
                    cpu_us: 5_000_001,
                    ..report(Some(0), None, None)
                },
                cpu.to_string(),
            ),
            (
                Report {
                    peak: 448 * MIB + 1,
                    ..report(Some(0), None, None)
                },
                "needs 449 MiB, more than 448 MiB".to_string(),
            ),
        ] {
            assert_eq!(judge(&report, &LIMITS), Cover::Costly(why.clone()), "{why}");
        }
        for fits in [
            Report {
                tree_cpu_us: 5_000_000,
                ..report(Some(0), None, None)
            },
            Report {
                peak: 448 * MIB,
                ..report(Some(0), None, None)
            },
        ] {
            assert!(matches!(judge(&fits, &LIMITS), Cover::Ran(_)), "{fits:?}");
        }
        let lower = Limits {
            cpu_ms: 300,
            wall_ms: 2_000,
            mem_mib: 256,
            block_ms: 0,
            block_ppm: 0,
        };
        assert_eq!(
            judge(&report(None, Some(9), Some(Limit::Cpu)), &lower),
            Cover::Costly("uses more than 300 ms of CPU time".to_string())
        );
        assert_eq!(
            judge(
                &Report {
                    tree_cpu_us: 300_001,
                    ..report(Some(0), None, None)
                },
                &lower
            ),
            Cover::Costly("uses more than 300 ms of CPU time".to_string())
        );
        // The pass sets no CPU rate floor; a limiter that stopped a test
        // for one anyway leaves it without a baseline.
        assert_eq!(
            judge(&report(None, Some(9), Some(Limit::Blocked)), &LIMITS),
            Cover::Failed("waits: its CPU rate fell below its floor".to_string())
        );
    }

    // spec: none - phase plan E0, 6.10, "Coverage pass": the trace gives
    // "the set of mutants whose switch it reaches"; the processes of one
    // test append to one file, each once (`runtime::write_line`), so a mutant
    // can stand there more than once.
    #[test]
    fn a_trace_gives_each_mutant_once() {
        let text = "00000000000000ab:3\n00000000000000ab:3\nffffffffffffffff:7\n00000000000000ab:0\n1:19\n";
        assert_eq!(
            trace(text).unwrap(),
            BTreeSet::from([(1, 19), (0xab, 0), (0xab, 3), (u64::MAX, 7)])
        );
        assert_eq!(trace("").unwrap(), BTreeSet::new());
    }

    // spec: none - a trace line the run does not understand must stop it,
    // not drop a mutant from the coverage silently (phase plan E0, 6.10).
    #[test]
    fn a_trace_line_that_names_no_mutant_is_an_error() {
        for (text, line) in [
            ("ab:3\nab\n", "line 2: not `<file key>:<number>`: \"ab\""),
            ("ab:\n", "line 1: not `<file key>:<number>`: \"ab:\""),
            (":3\n", "line 1: not `<file key>:<number>`: \":3\""),
            ("xy:3\n", "line 1: not `<file key>:<number>`: \"xy:3\""),
            ("ab:-3\n", "line 1: not `<file key>:<number>`: \"ab:-3\""),
            ("ab:+3\n", "line 1: not `<file key>:<number>`: \"ab:+3\""),
            ("+ab:3\n", "line 1: not `<file key>:<number>`: \"+ab:3\""),
            (
                "10000000000000000:3\n",
                "line 1: not `<file key>:<number>`: \"10000000000000000:3\"",
            ),
            (
                "ab:4294967296\n",
                "line 1: not `<file key>:<number>`: \"ab:4294967296\"",
            ),
            ("ab:3", "line 1: the trace does not end with a line break"),
        ] {
            assert_eq!(trace(text), Err(line.to_string()), "{text:?}");
        }
    }
}
