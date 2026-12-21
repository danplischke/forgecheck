//! Which test of which mutant a free worker runs next. Phase plan E0,
//! 6.10, "Mutant runs" and "Concurrency and memory" (*Programs*, *Locks*,
//! *Scheduling*), and "Effects outside the test" (the unmutated check
//! after each program block). Nothing here runs a program: the pool asks
//! [`Pool::job`] for a job and reports each end back.

use super::outcome::{End, Retry, Settled, Verdict, settle};

/// A test program of the build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Program {
    /// Its package, numbered from 0.
    pub package: usize,
    /// Whether cargo gives it the package's `CARGO_TARGET_TMPDIR`
    /// (integration-test and benchmark programs): then no other such
    /// program of its package runs while it does.
    pub shared: bool,
}

/// A test the pool may run: one test, or a batch of tests of one program
/// run in one process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Test {
    /// Its program, an index into the programs.
    pub program: usize,
    /// Its CPU time in the coverage pass, in µs: the faster first.
    pub cost_us: u64,
    /// Its `serial:<group>` of `mutants-tests.tsv`, numbered from 0.
    pub serial: Option<usize>,
    /// The tests of a batch, numbered apart from the pool's tests: no two
    /// batches of a shared program that share one run at once. Empty for a
    /// single test.
    pub members: Vec<usize>,
}

/// Work for a free worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    /// Run `test` under `mutant`, with the time limits doubled when
    /// `doubled`.
    Run {
        /// The mutant.
        mutant: usize,
        /// The test.
        test: usize,
        /// Whether the time limits are doubled (a timeout to confirm).
        doubled: bool,
    },
    /// Run the tests of `program` once without a mutant, after the
    /// directory was emptied: the end of a program block.
    Check {
        /// The program.
        program: usize,
    },
}

/// What became of a mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// No test reaches it: survived without a run.
    Unreached,
    /// Every covering test passed.
    Survived,
    /// A test failed.
    Killed,
    /// A test timed out.
    TimedOut,
    /// Twice the machine (`MU009`).
    Undecided,
}

/// One mutant in the pool.
#[derive(Debug, Clone)]
struct Mutant {
    /// Its covering tests, fastest first.
    covering: Vec<usize>,
    /// The covering tests not yet started, fastest first.
    untried: Vec<usize>,
    /// A test to run again: the test, its first end and how.
    retry: Option<(usize, End, Retry)>,
    /// Whether one of its tests runs.
    busy: bool,
    /// Its fate, once decided.
    fate: Option<Fate>,
    /// Whether a failed check already reset it.
    reset: bool,
}

/// The check of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    /// It is to start before any other job.
    Due,
    /// It runs.
    Running,
}

/// A shared program's current block.
#[derive(Debug, Clone, Default)]
struct Block {
    /// How many of its tests (or its check) run.
    running: usize,
    /// Whether the block ran a mutated test.
    ran: bool,
    /// The mutants the block counted killed.
    kills: Vec<usize>,
    /// Its check, once the block has ended.
    check: Option<Check>,
}

/// The state of the pool: which tests run, which program holds each
/// package, and what is left of each mutant.
#[derive(Debug)]
pub struct Pool {
    programs: Vec<Program>,
    tests: Vec<Test>,
    mutants: Vec<Mutant>,
    /// Whether each test of a shared program runs.
    running: Vec<bool>,
    /// The block of each program.
    blocks: Vec<Block>,
    /// The serial groups with a test running.
    serial: Vec<usize>,
    /// The members of the batches of shared programs that run.
    members: Vec<usize>,
    /// The shared program that holds each package.
    held: Vec<Option<usize>>,
    /// The mutants run again after a failed check.
    rerun: Vec<usize>,
}

impl Pool {
    /// A pool for `mutants`, each given by its covering tests (indices
    /// into `tests`, whose programs index `programs`). A test or program
    /// index out of range is never run.
    pub fn new(programs: Vec<Program>, tests: Vec<Test>, mutants: Vec<Vec<usize>>) -> Pool {
        let packages = programs
            .iter()
            // mutant-equivalent: (1 -> 2) a package past the last is held by
            // no program, so its slot stays `None`.
            .map(|program| program.package + 1)
            .max()
            // mutant-equivalent: (0 -> 1) without programs no test runs.
            .unwrap_or(0);
        let known = |test: &usize| {
            tests
                .get(*test)
                .is_some_and(|test| test.program < programs.len())
        };
        let cost = |test: &usize| tests.get(*test).map_or(u64::MAX, |test| test.cost_us);
        let mutants = mutants
            .into_iter()
            .map(|mut covering| {
                covering.retain(known);
                covering.sort_by_key(|test| (cost(test), *test));
                // mutant-equivalent: (delete) a test listed twice leaves
                // `untried` at its first start, as `retain` takes every copy.
                covering.dedup();
                Mutant {
                    untried: covering.clone(),
                    fate: covering.is_empty().then_some(Fate::Unreached),
                    covering,
                    retry: None,
                    busy: false,
                    reset: false,
                }
            })
            .collect();
        Pool {
            running: vec![false; tests.len()],
            blocks: vec![Block::default(); programs.len()],
            serial: Vec::new(),
            members: Vec::new(),
            held: vec![None; packages],
            rerun: Vec::new(),
            programs,
            tests,
            mutants,
        }
    }

    /// Starts the next job a free worker may run now, or gives `None` when
    /// there is none until a running job ends (or the pool is
    /// [`Pool::done`]).
    pub fn job(&mut self) -> Option<Job> {
        if let Some((program, block)) = self
            .blocks
            .iter_mut()
            .enumerate()
            .find(|(_, block)| block.check == Some(Check::Due))
        {
            block.check = Some(Check::Running);
            // mutant-equivalent: (1 -> 2) only whether a job runs is read,
            // and `checked` resets the count.
            block.running += 1;
            return Some(Job::Check { program });
        }
        for alone in [false, true] {
            if alone && self.busy() {
                return None;
            }
            let found = self.mutants.iter().enumerate().find_map(|(mutant, state)| {
                if state.fate.is_some() || state.busy {
                    return None;
                }
                let (candidates, doubled): (&[usize], bool) = match &state.retry {
                    Some((_, _, Retry::Alone)) if !alone => return None,
                    Some((test, _, retry)) => {
                        (std::slice::from_ref(test), *retry == Retry::Doubled)
                    }
                    // mutant-equivalent: (guard -> false) the first pass found
                    // no untried test that may run, and nothing changed since.
                    None if alone => return None,
                    None => (&state.untried, false),
                };
                let test = candidates
                    .iter()
                    .copied()
                    .find(|&test| self.may_run(test))?;
                Some(Job::Run {
                    mutant,
                    test,
                    doubled,
                })
            });
            if let Some(Job::Run { mutant, test, .. }) = found {
                self.start(mutant, test);
                return found;
            }
        }
        None
    }

    /// Whether `test` may start now.
    fn may_run(&self, test: usize) -> bool {
        let Some(spec) = self.tests.get(test) else {
            return false;
        };
        let (Some(program), Some(block)) = (
            self.programs.get(spec.program),
            self.blocks.get(spec.program),
        ) else {
            return false;
        };
        let free = spec
            .serial
            .is_none_or(|group| !self.serial.contains(&group));
        free && (!program.shared
            || self.running.get(test) == Some(&false)
                && !spec
                    .members
                    .iter()
                    .any(|member| self.members.contains(member))
                && block.check.is_none()
                && self
                    .held
                    .get(program.package)
                    .is_some_and(|holder| holder.is_none_or(|holder| holder == spec.program)))
    }

    /// Marks `test` of `mutant` as running.
    fn start(&mut self, mutant: usize, test: usize) {
        let Some(spec) = self.tests.get(test).cloned() else {
            return;
        };
        self.serial.extend(spec.serial);
        if let Some(block) = self.blocks.get_mut(spec.program) {
            block.running += 1;
        }
        if let Some(program) = self
            .programs
            .get(spec.program)
            .filter(|program| program.shared)
        {
            set(&mut self.running, test, true);
            self.members.extend(&spec.members);
            set(&mut self.held, program.package, Some(spec.program));
        }
        if let Some(state) = self.mutants.get_mut(mutant) {
            state.busy = true;
            state.untried.retain(|&other| other != test);
        }
    }

    /// Reports how a [`Job::Run`] ended.
    pub fn ran(&mut self, mutant: usize, test: usize, end: End) {
        let Some(spec) = self.tests.get(test).cloned() else {
            return;
        };
        set(&mut self.running, test, false);
        self.serial.retain(|&group| Some(group) != spec.serial);
        self.members.retain(|member| !spec.members.contains(member));
        let shared = self
            .programs
            .get(spec.program)
            .is_some_and(|program| program.shared);
        let Some(block) = self.blocks.get_mut(spec.program) else {
            return;
        };
        block.running = block.running.saturating_sub(1);
        block.ran |= shared;
        let Some(state) = self.mutants.get_mut(mutant) else {
            return;
        };
        state.busy = false;
        let settled = match state.retry.take() {
            Some((_, first, _)) => settle(first, Some(end)),
            None => settle(end, None),
        };
        match settled {
            Settled::Retry(retry) => state.retry = Some((test, end, retry)),
            Settled::Done(Verdict::Passed) => {
                if state.untried.is_empty() {
                    state.fate = Some(Fate::Survived);
                }
            }
            Settled::Done(Verdict::Undecided) => state.fate = Some(Fate::Undecided),
            Settled::Done(verdict @ (Verdict::Killed | Verdict::TimedOut)) => {
                state.fate = Some(match verdict {
                    Verdict::TimedOut => Fate::TimedOut,
                    _ => Fate::Killed,
                });
                if shared {
                    block.kills.push(mutant);
                }
            }
        }
        self.end_blocks();
    }

    /// Reports whether a [`Job::Check`] passed.
    pub fn checked(&mut self, program: usize, passed: bool) {
        let Some(block) = self
            .blocks
            .get_mut(program)
            .filter(|block| block.check == Some(Check::Running))
        else {
            return;
        };
        let kills = std::mem::take(&mut block.kills);
        *block = Block::default();
        if let Some(spec) = self.programs.get(program) {
            set(&mut self.held, spec.package, None);
        }
        for mutant in kills {
            let Some(state) = self
                .mutants
                .get_mut(mutant)
                .filter(|state| !passed && !state.reset)
            else {
                continue;
            };
            state.reset = true;
            state.fate = None;
            // mutant-equivalent: (delete) a killed mutant's re-run was
            // taken when its last run ended, so `retry` is `None`.
            state.retry = None;
            state.untried = state.covering.clone();
            self.rerun.push(mutant);
        }
        // mutant-equivalent: (delete) a check frees its package and only
        // gives work back, so no other block can end through it.
        self.end_blocks();
    }

    /// Ends the block of each shared program that has nothing running and
    /// nothing left it could run: its check falls due, or, when it ran no
    /// mutated test, its package is free.
    fn end_blocks(&mut self) {
        for package in 0..self.held.len() {
            let Some(Some(program)) = self.held.get(package).copied() else {
                continue;
            };
            let work = self.has_work(program);
            let Some(block) = self.blocks.get_mut(program) else {
                continue;
            };
            if block.running > 0 || block.check.is_some() || work {
                continue;
            }
            if block.ran {
                block.check = Some(Check::Due);
            } else {
                // mutant-equivalent: (delete) a block holds its package
                // from its first test on, whose end sets `ran`, and
                // `checked` frees the package itself.
                set(&mut self.held, package, None);
            }
        }
    }

    /// Whether an undecided mutant has a test of `program` left to run,
    /// other than a run alone after the drain.
    fn has_work(&self, program: usize) -> bool {
        let of = |test: &usize| {
            self.tests
                .get(*test)
                .is_some_and(|test| test.program == program)
        };
        self.mutants
            .iter()
            .filter(|state| state.fate.is_none())
            .any(|state| match state.retry {
                Some((_, _, Retry::Alone)) => false,
                Some((test, _, _)) => of(&test),
                None => state.untried.iter().any(of),
            })
    }

    /// The fate of `mutant`, once decided.
    pub fn fate(&self, mutant: usize) -> Option<Fate> {
        self.mutants.get(mutant).and_then(|state| state.fate)
    }

    /// The mutants run again because the check after their block failed.
    pub fn rerun(&self) -> &[usize] {
        &self.rerun
    }

    /// Whether a job runs.
    fn busy(&self) -> bool {
        self.blocks.iter().any(|block| block.running > 0)
    }

    /// Whether every mutant is decided and nothing runs or waits.
    pub fn done(&self) -> bool {
        !self.busy()
            && self.blocks.iter().all(|block| block.check.is_none())
            && self.mutants.iter().all(|state| state.fate.is_some())
    }
}

/// Sets `slot` of `values` to `value`, if it exists.
fn set<T>(values: &mut [T], slot: usize, value: T) {
    if let Some(place) = values.get_mut(slot) {
        *place = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNIT: Program = Program {
        package: 0,
        shared: false,
    };

    /// An integration-test program: one test runs in one worker at a time.
    const SHARED: Program = Program {
        package: 0,
        shared: true,
    };

    fn test(program: usize, cost_us: u64) -> Test {
        Test {
            program,
            cost_us,
            serial: None,
            members: Vec::new(),
        }
    }

    /// Every job [`Pool::job`] gives now.
    fn take(pool: &mut Pool) -> Vec<Job> {
        std::iter::from_fn(|| pool.job()).collect()
    }

    fn run(mutant: usize, test: usize) -> Job {
        Job::Run {
            mutant,
            test,
            doubled: false,
        }
    }

    // spec: none - phase plan E0, 6.10, "Mutant runs": "A mutant that no
    // test reaches survives without a run (`unreached`)".
    #[test]
    fn a_mutant_without_a_covering_test_is_unreached() {
        let mut pool = Pool::new(vec![UNIT], vec![test(0, 1)], vec![vec![]]);
        assert_eq!(pool.fate(0), Some(Fate::Unreached));
        assert_eq!(pool.job(), None);
        assert!(pool.done());
    }

    // spec: none - phase plan E0, 6.10, "Mutant runs": "the covering tests
    // run one by one, fastest first, ... until one fails or all have passed
    // (`survived`)".
    #[test]
    fn covering_tests_run_fastest_first_until_one_fails() {
        let tests = vec![test(0, 30), test(0, 10), test(0, 20)];
        let mut pool = Pool::new(vec![UNIT], tests.clone(), vec![vec![0, 1, 2]]);
        let mut order = Vec::new();
        while let Some(Job::Run {
            mutant: 0, test, ..
        }) = pool.job()
        {
            order.push(test);
            assert_eq!(pool.job(), None, "one test of a mutant at a time");
            pool.ran(0, test, End::Passed);
            assert_eq!(pool.fate(0), (order.len() == 3).then_some(Fate::Survived));
        }
        assert_eq!(order, [1, 2, 0]);
        assert!(pool.done());
        let mut pool = Pool::new(vec![UNIT], tests, vec![vec![0, 1, 2]]);
        assert_eq!(take(&mut pool), [run(0, 1)]);
        pool.ran(0, 1, End::Killed);
        assert_eq!(pool.fate(0), Some(Fate::Killed));
        assert_eq!(pool.job(), None);
        assert!(pool.done());
    }

    // spec: none - phase plan E0, 6.10, *Locks*: "A test of an
    // integration-test program never runs in two workers at once", while
    // one of a unit-test program, which has its own `TMPDIR` in each run
    // and no `CARGO_TARGET_TMPDIR`, may.
    #[test]
    fn only_a_test_of_a_shared_program_never_runs_in_two_workers() {
        let mut pool = Pool::new(vec![SHARED], vec![test(0, 1)], vec![vec![0], vec![0]]);
        assert_eq!(take(&mut pool), [run(0, 0)]);
        pool.ran(0, 0, End::Passed);
        assert_eq!(take(&mut pool), [run(1, 0)]);
        let mut pool = Pool::new(vec![UNIT], vec![test(0, 1)], vec![vec![0], vec![0]]);
        assert_eq!(take(&mut pool), [run(0, 0), run(1, 0)]);
    }

    // spec: none - phase plan E0, 6.10, *Scheduling*: "A free worker takes,
    // in queue order, the first mutant that has an untried covering test it
    // may run now, and runs the fastest such test"; the test list: "5
    // workers stay busy on a fixture whose mutants all share their fastest
    // test".
    #[test]
    fn workers_stay_busy_when_mutants_share_their_fastest_test() {
        let tests = (0..5).map(|n| test(0, 10 + n)).collect();
        let all: Vec<usize> = (0..5).collect();
        let mut pool = Pool::new(vec![SHARED], tests, vec![all; 5]);
        let jobs = take(&mut pool);
        assert_eq!(
            jobs,
            [run(0, 0), run(1, 1), run(2, 2), run(3, 3), run(4, 4)]
        );
    }

    // spec: none - phase plan E0, 6.10, *Locks*: "puts its tests in one
    // `serial:<group>`", "never run beside another test of the same group".
    #[test]
    fn a_serial_group_never_runs_side_by_side() {
        let serial = |cost_us| Test {
            serial: Some(0),
            ..test(0, cost_us)
        };
        let tests = vec![serial(1), serial(2), test(0, 3)];
        let mut pool = Pool::new(vec![UNIT], tests, vec![vec![0], vec![1], vec![2]]);
        assert_eq!(take(&mut pool), [run(0, 0), run(2, 2)]);
        pool.ran(0, 0, End::Passed);
        assert_eq!(take(&mut pool), [run(1, 1)]);
    }

    // spec: none - phase plan E0, 6.10, *Programs*: "the running tests of
    // one package belong to one test program", which "applies only to
    // integration-test and benchmark programs ...; unit-test programs are
    // free of it"; the test list: "two integration-test programs of one
    // package never at once, two unit-test programs freely".
    #[test]
    fn two_shared_programs_of_a_package_never_run_at_once() {
        let unit = vec![UNIT, UNIT];
        let mut pool = Pool::new(unit, vec![test(0, 1), test(1, 1)], vec![vec![0], vec![1]]);
        assert_eq!(take(&mut pool), [run(0, 0), run(1, 1)]);
        let shared = Program {
            package: 0,
            shared: true,
        };
        let other = Program {
            package: 1,
            shared: true,
        };
        let programs = vec![shared, shared, other];
        let tests = vec![test(0, 1), test(1, 1), test(2, 1), test(0, 2)];
        let mutants = vec![vec![0], vec![1], vec![2], vec![3]];
        let mut pool = Pool::new(programs, tests, mutants);
        assert_eq!(take(&mut pool), [run(0, 0), run(2, 2), run(3, 3)]);
        pool.ran(0, 0, End::Passed);
        assert_eq!(take(&mut pool), []);
        pool.ran(3, 3, End::Passed);
        assert_eq!(take(&mut pool), [Job::Check { program: 0 }]);
        pool.checked(0, true);
        assert_eq!(take(&mut pool), [run(1, 1)]);
    }

    // spec: none - phase plan E0, 6.10, "Effects outside the test": "after
    // the last mutant of each program block it runs that program's tests
    // once unmutated: if one fails, ... every mutant that block counted
    // *killed* is run again (reported by number)". A second failure does
    // not reset the same mutant again, so the run ends.
    #[test]
    fn a_failed_check_runs_the_blocks_kills_again_once() {
        let shared = Program {
            package: 0,
            shared: true,
        };
        let tests = vec![test(0, 1), test(0, 2)];
        let mut pool = Pool::new(vec![shared], tests, vec![vec![0], vec![1]]);
        assert_eq!(take(&mut pool), [run(0, 0), run(1, 1)]);
        pool.ran(0, 0, End::Killed);
        pool.ran(1, 1, End::Passed);
        assert_eq!(take(&mut pool), [Job::Check { program: 0 }]);
        pool.checked(0, false);
        assert_eq!(pool.rerun(), [0]);
        assert_eq!(pool.fate(0), None);
        assert_eq!(pool.fate(1), Some(Fate::Survived));
        assert_eq!(take(&mut pool), [run(0, 0)]);
        pool.ran(0, 0, End::Killed);
        assert_eq!(take(&mut pool), [Job::Check { program: 0 }]);
        pool.checked(0, false);
        assert_eq!(pool.rerun(), [0]);
        assert_eq!(pool.fate(0), Some(Fate::Killed));
        assert_eq!(pool.job(), None);
        assert!(pool.done());
    }

    // spec: none - phase plan E0, 6.10, "Effects outside the test": a
    // block whose check passes keeps its kills; a block of a unit-test
    // program needs no check.
    #[test]
    fn a_passed_check_keeps_the_kills() {
        let shared = Program {
            package: 0,
            shared: true,
        };
        let mut pool = Pool::new(
            vec![shared, UNIT],
            vec![test(0, 1), test(1, 1)],
            vec![vec![0], vec![1]],
        );
        assert_eq!(take(&mut pool), [run(0, 0), run(1, 1)]);
        pool.ran(1, 1, End::Killed);
        assert_eq!(take(&mut pool), []);
        pool.ran(0, 0, End::Killed);
        assert!(!pool.done());
        assert_eq!(take(&mut pool), [Job::Check { program: 0 }]);
        pool.checked(0, true);
        assert!(pool.rerun().is_empty());
        assert_eq!(
            (pool.fate(0), pool.fate(1)),
            (Some(Fate::Killed), Some(Fate::Killed))
        );
        assert!(pool.done());
    }

    // spec: none - phase plan E0, 6.10, *timed out*: confirmed "by one
    // re-run with the limit doubled, queued in the pool like any run ...
    // and the re-run's result counts"; *killed*: an unexplained signal
    // counts "after one re-run in the pool gives the same end".
    #[test]
    fn a_timeout_and_an_outside_signal_are_run_again_in_the_pool() {
        let tests = vec![test(0, 1), test(0, 2)];
        let mut pool = Pool::new(vec![SHARED], tests, vec![vec![0, 1], vec![0, 1]]);
        assert_eq!(take(&mut pool), [run(0, 0), run(1, 1)]);
        pool.ran(0, 0, End::TimedOut { confirm: true });
        let doubled = Job::Run {
            mutant: 0,
            test: 0,
            doubled: true,
        };
        assert_eq!(take(&mut pool), [doubled]);
        pool.ran(0, 0, End::Passed);
        pool.ran(1, 1, End::Unexplained(15));
        assert_eq!(
            take(&mut pool),
            [run(0, 1)],
            "the re-run waits for its test"
        );
        pool.ran(0, 1, End::Passed);
        assert_eq!(pool.fate(0), Some(Fate::Survived));
        assert_eq!(take(&mut pool), [run(1, 1)]);
    }

    // spec: none - phase plan E0, 6.10, *timed out*, *killed*: the re-runs
    // decide (a doubled timeout that times out again is timed out; a signal
    // that recurs is killed).
    #[test]
    fn the_re_run_decides() {
        let mut pool = Pool::new(
            vec![UNIT],
            vec![test(0, 1), test(0, 2)],
            vec![vec![0], vec![1]],
        );
        assert_eq!(take(&mut pool), [run(0, 0), run(1, 1)]);
        pool.ran(0, 0, End::TimedOut { confirm: true });
        pool.ran(1, 1, End::Unexplained(15));
        let doubled = Job::Run {
            mutant: 0,
            test: 0,
            doubled: true,
        };
        assert_eq!(take(&mut pool), [doubled, run(1, 1)]);
        pool.ran(0, 0, End::TimedOut { confirm: true });
        pool.ran(1, 1, End::Unexplained(15));
        assert_eq!(
            (pool.fate(0), pool.fate(1)),
            (Some(Fate::TimedOut), Some(Fate::Killed))
        );
        assert!(pool.done());
    }

    // spec: none - phase plan E0, 6.10, *environment*: "Such a mutant is
    // run again after the pool has drained, alone; its second result
    // counts. A second *environment* does not stop the run: the mutant is
    // reported as `undecided`".
    #[test]
    fn an_environment_end_is_run_again_alone_after_the_drain() {
        let tests = vec![test(0, 1), test(0, 2), test(0, 3)];
        let mut pool = Pool::new(vec![UNIT], tests, vec![vec![0], vec![1], vec![2]]);
        assert_eq!(take(&mut pool), [run(0, 0), run(1, 1), run(2, 2)]);
        pool.ran(0, 0, End::Environment);
        pool.ran(1, 1, End::Environment);
        assert_eq!(take(&mut pool), [], "not before the pool has drained");
        pool.ran(2, 2, End::Passed);
        assert_eq!(take(&mut pool), [run(0, 0)], "alone");
        pool.ran(0, 0, End::Environment);
        assert_eq!(pool.fate(0), Some(Fate::Undecided));
        assert_eq!(take(&mut pool), [run(1, 1)]);
        pool.ran(1, 1, End::Killed);
        assert_eq!(pool.fate(1), Some(Fate::Killed));
        assert!(pool.done());
    }

    // spec: none - phase plan E0, 6.10, *environment* ("run again after the
    // pool has drained, alone") and "Effects outside the test" (the check
    // after each program block): a mutant waiting to run alone does not
    // keep its program's block open, the block's check runs first, and the
    // run alone is a block of its own with its own check.
    #[test]
    fn a_run_alone_waits_for_the_check_and_has_its_own() {
        let shared = Program {
            package: 0,
            shared: true,
        };
        let mut pool = Pool::new(
            vec![shared],
            vec![test(0, 1), test(0, 2)],
            vec![vec![0], vec![1]],
        );
        assert_eq!(take(&mut pool), [run(0, 0), run(1, 1)]);
        pool.ran(0, 0, End::Environment);
        pool.ran(1, 1, End::Killed);
        assert_eq!(take(&mut pool), [Job::Check { program: 0 }]);
        pool.checked(0, true);
        assert_eq!(take(&mut pool), [run(0, 0)]);
        pool.ran(0, 0, End::Killed);
        assert!(!pool.done());
        assert_eq!(take(&mut pool), [Job::Check { program: 0 }]);
        pool.checked(0, true);
        assert!(pool.done());
    }

    // spec: none - the pool's own contract (`Pool::new`): a covering test
    // or a program that does not exist is never run, so a mutant whose
    // covering tests are all unknown is unreached and the pool ends.
    #[test]
    fn an_unknown_covering_test_is_never_run() {
        let tests = vec![test(0, 1), test(7, 1)];
        let mut pool = Pool::new(vec![UNIT], tests, vec![vec![5], vec![1], vec![9, 0]]);
        assert_eq!(
            (pool.fate(0), pool.fate(1)),
            (Some(Fate::Unreached), Some(Fate::Unreached))
        );
        assert_eq!(take(&mut pool), [run(2, 0)]);
        pool.ran(2, 0, End::Passed);
        assert_eq!(pool.fate(2), Some(Fate::Survived));
        assert!(pool.done());
    }

    // spec: none - phase plan E0, 6.10, "Cost": a batch runs a mutant's
    // tests of one program in one process, and a test of an
    // integration-test program never runs twice at once, so two of its
    // batches that share a test wait for each other; those of a unit-test
    // program do not.
    #[test]
    fn batches_that_share_a_test_of_a_shared_program_never_run_at_once() {
        let batch = |members: &[usize]| Test {
            members: members.to_vec(),
            ..test(0, 1)
        };
        let tests = vec![batch(&[5, 6]), batch(&[5]), batch(&[7])];
        let mutants = vec![vec![0], vec![1], vec![2]];
        let mut pool = Pool::new(vec![SHARED], tests.clone(), mutants.clone());
        assert_eq!(take(&mut pool), [run(0, 0), run(2, 2)]);
        pool.ran(2, 2, End::Passed);
        assert_eq!(take(&mut pool), []);
        pool.ran(0, 0, End::Passed);
        assert_eq!(take(&mut pool), [run(1, 1)]);
        let mut pool = Pool::new(vec![UNIT], tests, mutants);
        assert_eq!(take(&mut pool), [run(0, 0), run(1, 1), run(2, 2)]);
    }

    // spec: none - the pool's own contract (`Pool::new`): a test of the
    // program just past the last is unknown too, so its mutant is
    // unreached rather than left waiting for ever.
    #[test]
    fn a_test_of_the_program_past_the_last_is_unknown() {
        let pool = Pool::new(vec![UNIT], vec![test(1, 1)], vec![vec![0]]);
        assert_eq!(pool.fate(0), Some(Fate::Unreached));
        assert!(pool.done());
    }

    // spec: none - phase plan E0, 6.10, *environment*: the mutant "is run
    // again after the pool has drained, alone"; a running check is a job,
    // so the pool has not drained while one runs, whatever program the run
    // alone belongs to.
    #[test]
    fn a_run_alone_waits_for_a_running_check_of_another_program() {
        let mut pool = Pool::new(
            vec![SHARED, UNIT],
            vec![test(0, 1), test(1, 1)],
            vec![vec![0], vec![1]],
        );
        assert_eq!(take(&mut pool), [run(0, 0), run(1, 1)]);
        pool.ran(1, 1, End::Environment);
        pool.ran(0, 0, End::Killed);
        assert_eq!(take(&mut pool), [Job::Check { program: 0 }]);
        pool.checked(0, true);
        assert_eq!(take(&mut pool), [run(1, 1)]);
    }

    // spec: none - phase plan E0, 6.10, "Effects outside the test": the
    // check comes "after the last mutant of each program block", so it
    // ends the block: the package is free, and the next job in queue
    // order, of whichever program, takes it, also after a failed check.
    #[test]
    fn a_check_ends_its_block_and_frees_its_package() {
        let mut pool = Pool::new(
            vec![SHARED, SHARED],
            vec![test(0, 1), test(1, 2), test(0, 1)],
            vec![vec![2, 1], vec![0]],
        );
        assert_eq!(take(&mut pool), [run(0, 2), run(1, 0)]);
        pool.ran(0, 2, End::Passed);
        pool.ran(1, 0, End::Killed);
        assert_eq!(take(&mut pool), [Job::Check { program: 0 }]);
        pool.checked(0, false);
        assert_eq!(pool.rerun(), [1]);
        assert_eq!(take(&mut pool), [run(0, 1)]);
    }
}
