//! The switch of the mutant schemata, phase plan E0, 6.10, "The switch".
//! This file is not a module of `xtask`: the rewriter appends its text,
//! as the module `__mutants`, to every crate root of the rewritten copy,
//! and `xtask` compiles it only for its own tests. So every path in it is
//! absolute and names `::core` or `::std`, which a `#![no_std]` root has
//! in the copy through `extern crate std;`, and nothing in it is `unsafe`.

/// The variable that names the mutant that is on:
/// `<file key in hexadecimal>:<local number in decimal>`.
pub const MUTANT: &str = "FORGECHECK_MUTANT";

/// The variable that names the file to which each mutant asked about is
/// appended, once per process: the coverage record.
pub const TRACE: &str = "FORGECHECK_MUTANT_TRACE";

/// The start of the names of the other variables of a run, such as
/// `FORGECHECK_MUTANT_TOKEN`.
pub const PREFIX: &str = "FORGECHECK_MUTANT_";

/// The variables besides the run's own that a child started with a
/// cleared environment keeps: those that keep `git` out of the real
/// repository and away from the user's configuration (plan 6.10, "The
/// environment of a test").
pub const FORWARDED: [&str; 3] = [
    "GIT_CEILING_DIRECTORIES",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
];

struct State {
    active: ::core::option::Option<(u64, u32)>,
    trace: ::core::option::Option<::std::fs::File>,
}

static STATE: ::std::sync::OnceLock<State> = ::std::sync::OnceLock::new();

/// The state, made on the first question; none while this thread makes
/// it. Making it allocates (it reads the environment and opens the
/// trace), and in a global allocator that allocation asks again: the
/// nested question is answered "off" instead of waiting for the one it
/// interrupts, which would hang the program. Once made, the state is read
/// without the thread's local, which costs more than the question itself.
fn state() -> ::core::option::Option<&'static State> {
    if let Some(state) = STATE.get() {
        return Some(state);
    }
    // A thread whose local is gone is ending: it is answered "off" too.
    if !BUSY.try_with(|busy| !busy.replace(true)).unwrap_or(false) {
        return None;
    }
    let state = STATE.get_or_init(|| State {
        active: active(::std::env::var_os(MUTANT).as_deref()),
        trace: ::std::env::var_os(TRACE).map(|path| open(&path)),
    });
    let _ = BUSY.try_with(|busy| busy.set(false));
    Some(state)
}

::std::thread_local! {
    /// Whether this thread is making the state.
    static BUSY: ::core::cell::Cell<bool> = const { ::core::cell::Cell::new(false) };
}

/// Opens the trace in append mode, so that the processes of one test
/// write to the same file.
fn open(path: &::std::ffi::OsStr) -> ::std::fs::File {
    match ::std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        Ok(file) => file,
        Err(error) => ::core::panic!("{TRACE} names {path:?}, which cannot be opened: {error}"),
    }
}

/// Whether mutant `local` of the file with the key `file` is on. With a
/// trace, the mutant is recorded there the first time this process asks;
/// `seen` is the file's bitset of mutants asked about. A question asked
/// while the state is made is answered "off" and not recorded (`state`).
// No let chain: the copy of an edition 2021 crate compiles this too.
#[allow(clippy::collapsible_if)]
pub fn on(file: u64, local: u32, seen: &[::core::sync::atomic::AtomicU64]) -> bool {
    let Some(state) = state() else {
        return false;
    };
    if let Some(trace) = &state.trace {
        if first(seen, local) {
            record(trace, file, local);
        }
    }
    state.active == Some((file, local))
}

/// Appends the line of a mutant to the trace without allocating: the
/// program may count its allocations (testrt's), and a record that
/// allocated would change the count.
fn record(mut trace: &::std::fs::File, file: u64, local: u32) {
    let mut buffer = [0u8; LINE];
    let length = write_line(&mut buffer, file, local);
    // One write of one short line, without a lock: with `O_APPEND` the
    // lines of several threads and processes do not interleave.
    let line = buffer.get(..length).unwrap_or_default();
    if let Err(error) = ::std::io::Write::write_all(&mut trace, line) {
        ::core::panic!("the trace of {TRACE} cannot be written: {error}");
    }
}

/// The longest line of the trace: 16 hexadecimal digits, `:`, the ten
/// digits of the largest `u32` and the newline.
const LINE: usize = 28;

/// Writes the line of the trace for one mutant, the value of [`MUTANT`]
/// that turns it on and a newline, to the start of `buffer`; its length.
pub fn write_line(buffer: &mut [u8; LINE], file: u64, local: u32) -> usize {
    let mut rest: &mut [u8] = buffer;
    // Cannot fail: `LINE` holds the longest line. Formatting into a slice
    // does not allocate.
    let _ = ::std::io::Write::write_fmt(&mut rest, ::core::format_args!("{file:016x}:{local}\n"));
    LINE - rest.len()
}

/// Sets the bit of `local` in `seen`; whether it was clear before. A
/// number beyond the bitset is never first.
pub fn first(seen: &[::core::sync::atomic::AtomicU64], local: u32) -> bool {
    let bit = 1u64 << (local % 64);
    let word = usize::try_from(local / 64)
        .ok()
        .and_then(|word| seen.get(word));
    // A bit already set is only read: most questions are asked again, and
    // a read leaves the word's cache line shared between the threads.
    match word {
        Some(word) if word.load(::core::sync::atomic::Ordering::Relaxed) & bit != 0 => false,
        Some(word) => word.fetch_or(bit, ::core::sync::atomic::Ordering::Relaxed) & bit == 0,
        None => false,
    }
}

/// The mutant that the value of [`MUTANT`] names; none when it is unset.
///
/// # Panics
///
/// The value is not `<hexadecimal>:<decimal>`: a run that sets it wrongly
/// must not pass as one without a mutant.
pub fn active(
    value: ::core::option::Option<&::std::ffi::OsStr>,
) -> ::core::option::Option<(u64, u32)> {
    let value = value?;
    let digits =
        |text: &str, radix: u32| !text.is_empty() && text.chars().all(|c| c.is_digit(radix));
    let parsed = value
        .to_str()
        .and_then(|text| text.split_once(':'))
        .filter(|(file, local)| digits(file, 16) && digits(local, 10))
        .and_then(|(file, local)| {
            Some((
                u64::from_str_radix(file, 16).ok()?,
                local.parse::<u32>().ok()?,
            ))
        });
    Some(parsed.unwrap_or_else(|| {
        ::core::panic!("{MUTANT} is {value:?}, not <file key in hexadecimal>:<number>")
    }))
}

/// The variables of this process that a child started with
/// `env_clear()` keeps: the rewriter turns every `.env_clear()` of the
/// copy into `.env_clear().envs(crate::__mutants::forward())`.
pub fn forward() -> ::std::vec::Vec<(::std::ffi::OsString, ::std::ffi::OsString)> {
    forwarded(::std::env::vars_os())
}

pub fn forwarded(
    vars: impl ::core::iter::Iterator<Item = (::std::ffi::OsString, ::std::ffi::OsString)>,
) -> ::std::vec::Vec<(::std::ffi::OsString, ::std::ffi::OsString)> {
    vars.filter(|(name, _)| {
        name.to_str().is_some_and(|name| {
            name == MUTANT || name.starts_with(PREFIX) || FORWARDED.contains(&name)
        })
    })
    .collect()
}
