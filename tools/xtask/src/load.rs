//! The load generator of the hand-off test (phase plan E0, 4.8): processes
//! that keep every core busy while the simulator runs, so that a result
//! which depended on timing would show.
//!
//! Each process is this program started as `xtask load-child`. It does a
//! fixed amount of arithmetic, says `done` and ends; a supervisor thread
//! per core starts the next one for as long as the runs last. No process
//! can outlive `xtask`: each holds the reading end of a pipe whose writing
//! end only `xtask` holds, and ends when that pipe ends, which the
//! operating system sees to whichever way `xtask` goes. There is no timer
//! and no signal.
//!
//! A test under a load that is not there proves nothing, so the load is
//! accounted for ([`Carried`]). A process told to stop says `stopped`. A
//! core's slot carried no load when one of its processes ended without
//! `done` or `stopped` as the first line of its standard output, or with
//! another exit code than 0, or could not be started; such a slot is not
//! filled again, and `xtask handoff` then fails. Whether a process kept
//! its core busy is thus read from what it says, not from how long it ran.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

/// The command that makes `xtask` one process of the load generator.
pub const CHILD_COMMAND: &str = "load-child";

/// What a process says on standard error when its pipe ended without the
/// byte that [`Load::stop`] sends: its parent has gone.
pub const GONE: &str = "load-child: the parent is gone";

/// The steps of arithmetic one process does before it ends: about a
/// second of one core in an unoptimised build on the 2026 host
/// (estimated from one run; nothing depends on the duration).
// mutant-equivalent: (400_000_000 -> 399999999, 400000001) a step more or
// less of a work whose length is an estimate.
pub const WORK: u64 = 400_000_000;

/// The byte that tells a process to end.
const STOP: u8 = b'q';

/// What a process says on standard output when it has done its work.
const DONE: &str = "done";

/// What a process says on standard output when it was told to stop.
const STOPPED: &str = "stopped";

/// Runs one process of the load generator and gives its exit code.
///
/// A second thread waits on standard input and ends the process when a
/// byte arrives or the input ends.
pub fn child() -> u8 {
    std::thread::spawn(|| {
        // mutant-equivalent: (0u8 -> 1u8) `read` overwrites the byte it
        // reports, and one it does not report is not looked at.
        let mut byte = [0u8; 1];
        if matches!(std::io::stdin().read(&mut byte), Ok(1)) {
            say(STOPPED);
        } else {
            // One write for the line and its end: standard error is not
            // buffered, and the processes of a load share one pipe, on
            // which two writes of one process may be parted by another's.
            let _ = std::io::stderr().write_all(format!("{GONE}\n").as_bytes());
        }
        std::process::exit(0);
    });
    // A linear congruential step (Knuth, TAOCP 2, 3.3.4, the MMIX
    // multiplier); the value is of no interest, only the work.
    // mutant-equivalent: (1u64 -> 0u64, 1u64 -> 2u64) the value is of no
    // interest.
    let mut value = 1u64;
    // mutant-equivalent: (0 -> 1) a step less.
    for step in 0..WORK {
        // mutant-equivalent: not equivalent, but out of reach: without the
        // step the process does no work, which only its duration would
        // show, and no test reads the clock.
        value = std::hint::black_box(
            value
                // mutant-equivalent: (6_364_136_223_846_793_005 -> 0,
                // 6364136223846793004, 6364136223846793006) the product is
                // still computed; only its value differs.
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(step),
        );
    }
    say(DONE);
    0
}

/// One line on standard output, in one write. That nobody reads it any
/// more is no error.
fn say(word: &str) {
    let mut out = std::io::stdout();
    let _ = out.write_all(format!("{word}\n").as_bytes());
    let _ = out.flush();
}

/// How a load was carried: what [`Load::stop`] found wanting.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Carried {
    /// Processes that ended before their work: without `done` or
    /// `stopped` as their first line, or with another exit code than 0.
    pub early: u64,
    /// Processes that could not be started.
    pub unstartable: u64,
    /// The first of either, in words.
    pub first: Option<String>,
}

impl Carried {
    /// Whether every slot carried load for as long as the load lasted.
    pub fn whole(&self) -> bool {
        self.early == 0 && self.unstartable == 0
    }

    fn note(&mut self, text: String) {
        self.first.get_or_insert(text);
    }
}

/// What the supervisors share: the writing end of the pipe of each
/// running process, for as long as the load lasts, and the account.
struct Shared {
    /// `None` when the load is over.
    pipes: Option<Vec<Option<ChildStdin>>>,
    carried: Carried,
}

/// A running load generator. Dropping it stops it.
pub struct Load {
    shared: Arc<Mutex<Shared>>,
    supervisors: Vec<JoinHandle<()>>,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts a process for `slot`, unless the load is over. The pipe is
/// stored under the same lock that `stop` takes, so a process started
/// late is either not started or told to stop.
fn start_child(
    program: &Path,
    shared: &Mutex<Shared>,
    slot: usize,
) -> std::io::Result<Option<Child>> {
    let mut shared = lock(shared);
    let Some(pipe) = shared.pipes.as_mut().and_then(|pipes| pipes.get_mut(slot)) else {
        return Ok(None);
    };
    // Asked first, because not every system says that a program could
    // not be started: in the amd64 container, which the host runs through
    // an emulator, `spawn` of a file that is not there returned a process
    // that ended with 127 (seen in step A12's follow-up, twice of twice).
    // That would still count, as a process that ended before its work;
    // with this question a missing program is named as what it is on
    // every target. A program that is there and cannot be run is not
    // told apart by it.
    std::fs::metadata(program)?;
    let mut child = std::process::Command::new(program)
        .arg(CHILD_COMMAND)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    *pipe = child.stdin.take();
    Ok(Some(child))
}

/// Waits for `child` and gives whether it carried its load: its first
/// line is `done` or `stopped` and its exit code 0. Otherwise, why not.
fn carried(mut child: Child) -> Result<(), String> {
    let mut said = String::new();
    if let Some(mut out) = child.stdout.take() {
        // What cannot be read counts as not said.
        let _ = out.read_to_string(&mut said);
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let word = said.lines().next().unwrap_or("");
    if status.code() == Some(0) && (word == DONE || word == STOPPED) {
        Ok(())
    } else {
        Err(format!("{status}, having said {word:?}"))
    }
}

/// Keeps `slot` filled: waits for its process and starts the next, until
/// the load is over or the slot carries none.
fn supervise(program: &Path, shared: &Mutex<Shared>, slot: usize, mut child: Child) {
    loop {
        if let Err(why) = carried(child) {
            let account = &mut lock(shared).carried;
            account.early += 1;
            account.note(format!(
                "a process of slot {slot} ended before its work: {why}"
            ));
            return;
        }
        match start_child(program, shared, slot) {
            Ok(Some(next)) => child = next,
            Ok(None) => return,
            Err(error) => {
                let account = &mut lock(shared).carried;
                account.unstartable += 1;
                account.note(format!(
                    "a process of slot {slot} could not be started: {}: {error}",
                    program.display()
                ));
                return;
            }
        }
    }
}

impl Load {
    /// Starts `count` processes of `program` and a supervisor for each.
    pub fn start(program: &Path, count: usize) -> Result<Load, String> {
        let shared = Arc::new(Mutex::new(Shared {
            pipes: Some((0..count).map(|_| None).collect()),
            carried: Carried::default(),
        }));
        let mut load = Load {
            shared,
            supervisors: Vec::new(),
        };
        for slot in 0..count {
            let failed = |e: std::io::Error| format!("{}: {e}", program.display());
            let Some(child) = start_child(program, &load.shared, slot).map_err(failed)? else {
                break;
            };
            let (program, shared): (PathBuf, _) = (program.to_path_buf(), load.shared.clone());
            let supervisor = move || supervise(&program, &shared, slot, child);
            load.supervisors.push(std::thread::spawn(supervisor));
        }
        Ok(load)
    }

    /// Tells every process to end, waits until all have, and gives how the
    /// load was carried.
    pub fn stop(mut self) -> Carried {
        self.end();
        lock(&self.shared).carried.clone()
    }

    /// Waits until every slot has ended by itself, which it does when it
    /// carries no load any more, and gives how the load was carried. A
    /// load that is carried whole lasts until it is stopped: this is for
    /// one that is known not to be.
    pub fn wait(mut self) -> Carried {
        for supervisor in self.supervisors.drain(..) {
            let _ = supervisor.join();
        }
        self.stop()
    }

    fn end(&mut self) {
        // Taking the pipes is what ends the load: no process is started
        // without a place for its pipe.
        let pipes = lock(&self.shared).pipes.take();
        for mut pipe in pipes.into_iter().flatten().flatten() {
            let _ = pipe.write_all(&[STOP]);
        }
        for supervisor in self.supervisors.drain(..) {
            let _ = supervisor.join();
        }
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        self.end();
    }
}
