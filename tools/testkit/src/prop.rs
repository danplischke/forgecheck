//! Property testing: a property is checked on generated values, and a value
//! for which it fails is made as small as the harness can make it. Phase
//! plan E0, 2.2: "`check(name, cases, gen, prop)`; `Source` records bounded
//! integer choices; shrinking on the choice sequence; failure prints the
//! seed and the minimal sequence; regressions as committed text files", and
//! 6.2: "the property harness shrinks the recorded choice sequence, in the
//! manner of Hypothesis".
//!
//! The idea, from D. R. MacIver and A. F. Donaldson, "Test-Case Reduction
//! via Test-Case Generation: Insights from the Hypothesis Reducer" (ECOOP
//! 2020), written here from the paper's description and not from its code:
//! a generator is a function that asks a [`Source`] for integers, each with
//! an upper bound, and builds its value from the answers. The answers are
//! recorded. To shrink a failing value the harness does not touch the value:
//! it edits the recorded sequence, runs the generator again on the edited
//! sequence, and keeps the edit when the property still fails and the
//! sequence the generator then consumed is smaller. "Smaller" is shortlex:
//! shorter first, and among equally long sequences the one that is smaller
//! at the first place where they differ. Every generator therefore shrinks
//! without code of its own, towards few choices and small numbers, and a
//! generator should be written so that this is also the simple value: draw
//! 0 for the plain case.
//!
//! Everything is determined by the property's name: the cases of a property
//! are the same in every run and on every target (64-bit arithmetic only,
//! no clock, no environment, no hash-map order). `check` with more cases
//! runs the same cases first and then further ones.
//!
//! A property returns `Err(message)` for a value that violates it. A panic
//! in the generator or the property is not caught: it ends the test as any
//! panic does, after the harness has written to standard error the
//! regression line that replays the case (not shrunk).
//!
//! # Regression files
//!
//! A failure prints one line to add to the property's regression file. The
//! file is committed and handed to [`check_regressions`] as text (the
//! caller reads it with `include_str!`; nothing here touches the file
//! system). Its entries run before the generated cases, so a counterexample
//! found once is tried again in every run, whatever the cases are (rules,
//! "Test-driven development": a failing seed is committed as a regression
//! test). The file is tab-separated, read in strict mode with two fields:
//! the entry and a note (the date and what the entry found). An entry is
//! `seed=0x<1 to 16 hex digits>`, the seed of a case, or
//! `choices=<numbers in decimal, one space between>`, a choice sequence;
//! `choices=` is the empty sequence. A file per property, by convention
//! `tests/regressions/<property name>.tsv` in the crate of the test.
//!
//! # Limits
//!
//! The shrinker makes two kinds of edits, removing a run of choices and
//! lowering one choice, and stops at a sequence that none of them improves
//! or after [`MAX_SHRINK_RUNS`] runs. The result is a counterexample that
//! was seen to fail, and it is minimal only among those edits: of two
//! choices that must keep their sum, neither is lowered.

use crate::prng::Xoshiro256ss;
use crate::tsv;
use std::fmt;

/// The number of cases a property runs in the fast and commit tiers (phase
/// plan E0, 4.6).
pub const COMMIT_CASES: u32 = 256;

/// The number of cases a property runs in the nightly tier (phase plan E0,
/// 4.6). The first [`COMMIT_CASES`] of them are those of the commit tier.
pub const NIGHTLY_CASES: u32 = 20_000;

/// The environment variable through which a tier of the gate names the
/// number of cases: `commit` or `nightly`. `tools/xtask/tiers.tsv` says
/// which, per step.
pub const CASES_VARIABLE: &str = "TESTKIT_PROP_CASES";

/// The number of cases for the value of [`CASES_VARIABLE`]: [`COMMIT_CASES`]
/// when it is not set or is `commit`, [`NIGHTLY_CASES`] when it is
/// `nightly`. Any other value is an error that names it.
pub fn cases_for(value: Option<&str>) -> Result<u32, String> {
    match value {
        None | Some("commit") => Ok(COMMIT_CASES),
        Some("nightly") => Ok(NIGHTLY_CASES),
        Some(other) => Err(format!(
            "{CASES_VARIABLE} is {other:?}; it is `commit`, `nightly` or not set"
        )),
    }
}

/// The number of cases the running tier asks for, read from
/// [`CASES_VARIABLE`].
///
/// # Panics
///
/// When the variable holds anything but `commit` or `nightly`: a test run
/// with a count nobody named would pass for the wrong reason.
pub fn cases() -> u32 {
    let value = std::env::var_os(CASES_VARIABLE);
    let text = value.as_ref().map(|value| value.to_string_lossy());
    match cases_for(text.as_deref()) {
        Ok(cases) => cases,
        Err(error) => panic!("{error}"),
    }
}

/// The largest number of choices one value may be built from. Past it a
/// [`Source`] answers 0 and records nothing, so that a generator which
/// stops when it draws 0 ends.
// mutant-equivalent: not equivalent, but out of reach of the cap:
// `prop::tests::a_source_stops_at_the_limit` fails on `16` to `17`
// (checked by hand, 2026-12-13); the cheaper covering tests of
// `Source::choice` fill the 0.2 s of CPU a mutant may spend (user's
// decision of 2026-12-11).
pub const MAX_CHOICES: usize = 1 << 16;

/// The largest number of times the generator and the property are run to
/// shrink one counterexample.
// mutant-equivalent: not equivalent, but out of reach of the cap: only
// `run_shrinks_for_ten_thousand_runs_and_no_more` sees 10,000 shrink runs
// (56 ms in the copy), and the cheaper covering tests of `run` fill the
// 0.2 s of CPU a mutant may spend (user's decision of 2026-12-11).
pub const MAX_SHRINK_RUNS: u32 = 10_000;

/// The seed all properties share: a fixed value for reproducible runs, read as
/// a big-endian number. The stream of a property is
/// `Xoshiro256ss::from_seed(HARNESS_SEED).fork(name)`; its n-th output is
/// the seed of case n, and case n draws from `Xoshiro256ss::from_seed` of
/// that seed.
const HARNESS_SEED: u64 = 0x7064_6675_7369_6f6e;

/// Where the answers of a [`Source`] come from.
#[derive(Debug, Clone)]
enum Draw {
    /// From a generator.
    Random(Xoshiro256ss),
    /// From a sequence: the n-th choice is its n-th number, lowered to the
    /// bound where it exceeds it, and 0 after its end.
    Replay(Vec<u64>),
}

/// Hands a generator its choices and records them.
///
/// ```
/// use testkit::prop::Source;
/// let mut source = Source::replay(&[3, 9]);
/// assert_eq!(source.choice(5), 3);
/// assert_eq!(source.choice(5), 5); // lowered to the bound
/// assert_eq!(source.choice(5), 0); // past the end
/// assert_eq!(source.choices(), [3, 5, 0]);
/// ```
#[derive(Debug, Clone)]
pub struct Source {
    draw: Draw,
    recorded: Vec<u64>,
}

impl Source {
    /// A source whose choices are drawn from `Xoshiro256ss::from_seed(seed)`.
    pub fn from_seed(seed: u64) -> Source {
        Source {
            draw: Draw::Random(Xoshiro256ss::from_seed(seed)),
            recorded: Vec::new(),
        }
    }

    /// A source whose choices are those of `choices`, in order: a number
    /// above the bound asked for counts as the bound, and after the last
    /// one every choice is 0.
    pub fn replay(choices: &[u64]) -> Source {
        Source {
            draw: Draw::Replay(choices.to_vec()),
            recorded: Vec::new(),
        }
    }

    /// The source an entry of a regression file stands for.
    pub fn of(entry: &Entry) -> Source {
        match entry {
            Entry::Seed(seed) => Source::from_seed(*seed),
            Entry::Choices(choices) => Source::replay(choices),
        }
    }

    /// The choices made so far, as they were answered.
    pub fn choices(&self) -> &[u64] {
        &self.recorded
    }

    /// A number from 0 to `max`, both included. This is the one place
    /// where a value is drawn; everything else is built on it.
    ///
    /// A random source answers `below(max + 1)` of its generator (one draw
    /// of 64 bits when `max` is `u64::MAX`), so every number is equally
    /// likely. After [`MAX_CHOICES`] choices the answer is 0 and is not
    /// recorded.
    pub fn choice(&mut self, max: u64) -> u64 {
        // mutant-equivalent: (`>=` to `==` only) `recorded` grows by one push per call and the
        // call returns before the push once it holds MAX_CHOICES, so its length never passes
        // MAX_CHOICES
        if self.recorded.len() >= MAX_CHOICES {
            return 0;
        }
        let value = match &mut self.draw {
            Draw::Random(generator) => match max.checked_add(1) {
                // mutant-equivalent: `count` is `max + 1` after a checked add and so at least
                // 1, and `below` is `None` only for 0, so the default is never produced
                Some(count) => generator.below(count).unwrap_or(0),
                None => generator.next_u64(),
            },
            Draw::Replay(choices) => choices
                .get(self.recorded.len())
                .copied()
                .unwrap_or(0)
                .min(max),
        };
        self.recorded.push(value);
        value
    }

    /// `false` or `true`: one choice up to 1, and 0 is `false`.
    pub fn bool(&mut self) -> bool {
        self.choice(1) == 1
    }

    /// A byte: one choice up to 255.
    pub fn byte(&mut self) -> u8 {
        // The fallback is never taken: the choice is at most 255.
        u8::try_from(self.choice(255)).unwrap_or(u8::MAX)
    }

    /// A size from 0 to `max`, both included: one choice.
    pub fn size(&mut self, max: usize) -> usize {
        let bound = u64::try_from(max).unwrap_or(u64::MAX);
        // The fallback is never taken: the choice is at most `max`.
        usize::try_from(self.choice(bound)).unwrap_or(max)
    }

    /// At most `max_len` bytes: [`Source::size`] for the length, then
    /// [`Source::byte`] for each.
    pub fn bytes(&mut self, max_len: usize) -> Vec<u8> {
        let length = self.size(max_len);
        (0..length).map(|_| self.byte()).collect()
    }

    /// One of `items`, the first being the simplest: one choice up to the
    /// last index. `None`, and no choice, when there are no items.
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        let last = items.len().checked_sub(1)?;
        items.get(self.size(last))
    }

    /// A list of at most `max_len` items. Before each item one choice up
    /// to 7 is made, and 0 ends the list; so a list is 7 items long on
    /// average where `max_len` allows, and removing an item from the list
    /// is removing a run of choices, which is what the shrinker does.
    pub fn list<T>(&mut self, max_len: usize, mut item: impl FnMut(&mut Source) -> T) -> Vec<T> {
        let mut items = Vec::new();
        while items.len() < max_len && self.choice(7) != 0 {
            items.push(item(self));
        }
        items
    }
}

/// An entry of a regression file: what to run again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// The seed of a case, as a failure prints it.
    Seed(u64),
    /// A choice sequence, as a failure prints it after shrinking.
    Choices(Vec<u64>),
}

impl fmt::Display for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Entry::Seed(seed) => write!(f, "seed=0x{seed:016x}"),
            Entry::Choices(choices) => {
                f.write_str("choices=")?;
                for (index, choice) in choices.iter().enumerate() {
                    if index > 0 {
                        f.write_str(" ")?;
                    }
                    write!(f, "{choice}")?;
                }
                Ok(())
            }
        }
    }
}

/// How a counterexample was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// By the entry on this line of the regression file.
    Regression {
        /// The 1-based line.
        line: usize,
    },
    /// By a generated case.
    Case {
        /// The number of the case, from 0.
        index: u32,
        /// The seed of the case.
        seed: u64,
    },
}

/// A value for which the property fails, as small as the shrinker made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counterexample<T> {
    /// The name of the property.
    pub name: String,
    /// How the failure was found, before shrinking.
    pub origin: Origin,
    /// The choices the generator consumed for [`Counterexample::value`].
    pub choices: Vec<u64>,
    /// The value. The property was run on it and returned
    /// [`Counterexample::message`].
    pub value: T,
    /// What the property said about the value.
    pub message: String,
    /// How often the generator and the property were run to shrink.
    pub shrink_runs: u32,
}

/// Why a property did not pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure<T> {
    /// The regression file cannot be read; nothing was run.
    Regressions(RegressionError),
    /// The property fails for a value.
    Property(Box<Counterexample<T>>),
}

/// A line of a regression file that cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegressionError {
    /// The 1-based line.
    pub line: usize,
    /// What is wrong with it.
    pub kind: RegressionErrorKind,
}

/// What is wrong with a line of a regression file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegressionErrorKind {
    /// The file is not a table of two fields per line in strict mode.
    Table(tsv::TsvErrorKind),
    /// The first field is neither `seed=0x` with 1 to 16 hexadecimal
    /// digits nor `choices=` with decimal numbers below 2^64, one space
    /// between them.
    Entry,
}

/// The entries of a regression file with their lines, in order.
pub fn regressions(text: &str) -> Result<Vec<(usize, Entry)>, RegressionError> {
    let rows = tsv::rows_strict(text, 2).map_err(|error| RegressionError {
        line: error.line,
        kind: RegressionErrorKind::Table(error.kind),
    })?;
    rows.iter()
        .map(|row| {
            let entry = row.fields.first().and_then(|field| entry(field));
            let entry = entry.ok_or(RegressionError {
                line: row.line,
                kind: RegressionErrorKind::Entry,
            })?;
            Ok((row.line, entry))
        })
        .collect()
}

/// The entry `field` spells, in the form `Entry`'s `Display` writes.
fn entry(field: &str) -> Option<Entry> {
    // `from_str_radix` and `parse` also take a sign, which is no digit.
    if let Some(digits) = field.strip_prefix("seed=0x") {
        let hexadecimal = digits.bytes().all(|byte| byte.is_ascii_hexdigit());
        let seed = u64::from_str_radix(digits, 16).ok();
        return seed.filter(|_| hexadecimal).map(Entry::Seed);
    }
    let numbers = field.strip_prefix("choices=")?;
    if numbers.is_empty() {
        return Some(Entry::Choices(Vec::new()));
    }
    let choice = |number: &str| {
        let decimal = number.bytes().all(|byte| byte.is_ascii_digit());
        number.parse::<u64>().ok().filter(|_| decimal)
    };
    numbers
        .split(' ')
        .map(choice)
        .collect::<Option<Vec<u64>>>()
        .map(Entry::Choices)
}

/// Runs the property `name`: first every entry of `regressions` (the text
/// of the property's regression file, or `""`), then `cases` generated
/// cases. Returns the first failure, shrunk.
///
/// `generate` builds a value from choices; `property` returns
/// `Err(message)` for a value that violates it.
pub fn run<T>(
    name: &str,
    cases: u32,
    regressions: &str,
    generate: impl Fn(&mut Source) -> T,
    property: impl Fn(&T) -> Result<(), String>,
) -> Result<(), Failure<T>> {
    // Not under test: nothing in a test can read what was written to
    // standard error. `run_with` is tested with a report that collects.
    let report = |line: &str| eprintln!("{line}");
    run_with(
        name,
        cases,
        regressions,
        generate,
        property,
        MAX_SHRINK_RUNS,
        &report,
    )
}

/// Checks the property `name` on `cases` generated cases and panics with
/// the failure, which names the seed and the smallest choice sequence, when
/// it does not hold. See [`run`].
pub fn check<T: fmt::Debug>(
    name: &str,
    cases: u32,
    generate: impl Fn(&mut Source) -> T,
    property: impl Fn(&T) -> Result<(), String>,
) {
    check_regressions(name, cases, "", generate, property);
}

/// [`check`], after the entries of `regressions`, the text of the
/// property's regression file.
pub fn check_regressions<T: fmt::Debug>(
    name: &str,
    cases: u32,
    regressions: &str,
    generate: impl Fn(&mut Source) -> T,
    property: impl Fn(&T) -> Result<(), String>,
) {
    if let Err(failure) = run(name, cases, regressions, generate, property) {
        panic!("{failure}");
    }
}

/// What stands in a printed regression line where the note belongs.
const NOTE: &str = "<date, and what this found>";

impl fmt::Display for RegressionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("regression file: ")?;
        match self.kind {
            RegressionErrorKind::Table(kind) => {
                let line = self.line;
                write!(f, "{}", tsv::TsvError { line, kind })
            }
            RegressionErrorKind::Entry => write!(
                f,
                "line {}: the entry is neither `seed=0x<hex digits>` nor `choices=<numbers>`",
                self.line
            ),
        }
    }
}

impl std::error::Error for RegressionError {}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Origin::Regression { line } => write!(f, "line {line} of the regression file"),
            Origin::Case { index, seed } => write!(f, "case {index}, {}", Entry::Seed(*seed)),
        }
    }
}

impl<T: fmt::Debug> fmt::Display for Counterexample<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "property `{}` fails: {}", self.name, self.message)?;
        writeln!(f, "  value: {:?}", self.value)?;
        let (origin, runs) = (&self.origin, self.shrink_runs);
        writeln!(f, "  found by {origin}; shrunk in {runs} runs")?;
        writeln!(
            f,
            "  the line that replays it, for the property's regression file:"
        )?;
        write!(f, "{}\t{NOTE}", Entry::Choices(self.choices.clone()))
    }
}

impl<T: fmt::Debug> fmt::Display for Failure<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Regressions(error) => write!(f, "{error}"),
            Failure::Property(found) => write!(f, "{found}"),
        }
    }
}

/// Reports the line that replays a run when the run does not come to its
/// end, which is when the generator or the property panics.
struct Unfinished<'a> {
    name: &'a str,
    entry: &'a Entry,
    report: &'a dyn Fn(&str),
    finished: bool,
}

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if !self.finished {
            (self.report)(&format!(
                "property `{}` panicked; the line that replays it, for the property's \
                 regression file:\n{}\t{NOTE}",
                self.name, self.entry
            ));
        }
    }
}

/// What one run of the generator and the property found wrong.
struct Found<T> {
    choices: Vec<u64>,
    value: T,
    message: String,
}

/// Whether `a` comes before `b` in shortlex order: it is shorter, or as
/// long and smaller at the first place where they differ.
fn shortlex_less(a: &[u64], b: &[u64]) -> bool {
    (a.len(), a) < (b.len(), b)
}

/// The smallest counterexample found so far, and how to look for more.
struct Shrinker<'a, T> {
    best: Found<T>,
    runs: u32,
    max_runs: u32,
    execute: &'a dyn Fn(&Entry) -> Result<(), Found<T>>,
}

impl<T> Shrinker<'_, T> {
    /// Runs `candidate`. When the property fails and the choices that were
    /// consumed come before the best in shortlex order, they are the new
    /// best. Since every new best comes before the last, and no sequence
    /// has infinitely many before it, shrinking ends even without the
    /// limit on runs.
    fn attempt(&mut self, candidate: Vec<u64>) -> bool {
        // mutant-equivalent: (`>=` to `==` only) `runs` starts at 0, grows by one only below
        // this check and `max_runs` is fixed, so it reaches `max_runs` before it could pass it
        if self.runs >= self.max_runs {
            return false;
        }
        self.runs += 1;
        match (self.execute)(&Entry::Choices(candidate)) {
            Err(found) if shortlex_less(&found.choices, &self.best.choices) => {
                self.best = found;
                true
            }
            _ => false,
        }
    }

    /// The best sequence with `value` at `index`.
    fn with(&self, index: usize, value: u64) -> Vec<u64> {
        let mut candidate = self.best.choices.clone();
        if let Some(choice) = candidate.get_mut(index) {
            *choice = value;
        }
        candidate
    }

    /// Removes runs of 8, 4, 2 and 1 choices, from the end of the sequence
    /// towards its start. What follows a removed run moves up, and the
    /// generator reads zeros where the sequence has become too short.
    fn delete(&mut self) {
        for size in [8, 4, 2, 1] {
            let mut end = self.best.choices.len();
            while let Some(start) = end.checked_sub(size) {
                // Both parts exist: a new best is no shorter than what
                // stood before the removed run, since the generator read
                // that again. (The fallbacks are never taken.)
                let choices = &self.best.choices;
                let head = choices.get(..start).unwrap_or_default();
                let tail = choices.get(end..).unwrap_or_default();
                if self.attempt([head, tail].concat()) {
                    end = start;
                } else {
                    end -= 1;
                }
            }
        }
    }

    /// Lowers each choice in turn: to 0 if that fails too, otherwise by
    /// bisection between a number for which the property is not known to
    /// fail and the choice. Where the property fails from some number on
    /// and holds below it, that finds the number. The interval becomes
    /// smaller with every step, whatever a run says.
    fn minimize(&mut self) {
        let mut index = 0;
        while let Some(&choice) = self.best.choices.get(index) {
            index += 1;
            let at = index - 1;
            if choice == 0 || self.attempt(self.with(at, 0)) {
                continue;
            }
            let (mut low, mut high) = (0, choice);
            // `low < high` holds throughout: `middle` lies between them.
            while high - low > 1 {
                let middle = low + (high - low) / 2;
                if self.attempt(self.with(at, middle)) {
                    // The new best has the old one's choices before `at`,
                    // so the generator asked for the same bound there, and
                    // `middle` is below a choice that was within it: the
                    // choice at `at` is now `middle`.
                    high = middle;
                } else {
                    low = middle;
                }
            }
        }
    }

    /// Edits until a round of edits improves nothing. Once the runs are
    /// used up no edit is tried, so the round after that is the last.
    fn shrink(mut self) -> (Found<T>, u32) {
        loop {
            let before = self.best.choices.clone();
            self.delete();
            self.minimize();
            if self.best.choices == before {
                return (self.best, self.runs);
            }
        }
    }
}

/// [`run`], with the limit on shrinking runs and the place a panic's
/// replay line is written to.
fn run_with<T>(
    name: &str,
    cases: u32,
    regressions: &str,
    generate: impl Fn(&mut Source) -> T,
    property: impl Fn(&T) -> Result<(), String>,
    max_runs: u32,
    report: &dyn Fn(&str),
) -> Result<(), Failure<T>> {
    // One run: the value of the entry, and what the property says.
    let execute = |entry: &Entry| -> Result<(), Found<T>> {
        let mut run = Unfinished {
            name,
            entry,
            report,
            finished: false,
        };
        let mut source = Source::of(entry);
        let value = generate(&mut source);
        let outcome = property(&value);
        run.finished = true;
        match outcome {
            Ok(()) => Ok(()),
            Err(message) => Err(Found {
                choices: source.recorded,
                value,
                message,
            }),
        }
    };
    let examine = |entry: Entry, origin: Origin| -> Result<(), Failure<T>> {
        let Err(found) = execute(&entry) else {
            return Ok(());
        };
        let shrinker = Shrinker {
            best: found,
            runs: 0,
            max_runs,
            execute: &execute,
        };
        let (found, shrink_runs) = shrinker.shrink();
        Err(Failure::Property(Box::new(Counterexample {
            name: name.to_string(),
            origin,
            choices: found.choices,
            value: found.value,
            message: found.message,
            shrink_runs,
        })))
    };
    let entries = self::regressions(regressions).map_err(Failure::Regressions)?;
    for (line, entry) in entries {
        examine(entry, Origin::Regression { line })?;
    }
    let mut seeds = Xoshiro256ss::from_seed(HARNESS_SEED).fork(name);
    for index in 0..cases {
        let seed = seeds.next_u64();
        examine(Entry::Seed(seed), Origin::Case { index, seed })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: none - phase plan E0, 2.2: "`Source` records bounded integer
    // choices", and this module's rule for a random source: `choice(max)`
    // is `below(max + 1)` of `Xoshiro256ss::from_seed(seed)`. The first two
    // numbers are the first two outputs of the authors' reference C code
    // for seed 0 (`prng.rs`, `XOSHIRO_SEED_0`); for the other bounds the
    // expectation is drawn from the generator itself, which `prng.rs`
    // tests.
    #[test]
    fn a_random_source_draws_as_the_generator_does() {
        let mut source = Source::from_seed(0);
        assert_eq!(source.choice(u64::MAX), 0x99ec5f36cb75f2b4);
        assert_eq!(source.choice(u64::MAX), 0xbf6e1f784956452a);
        assert_eq!(source.choices(), [0x99ec5f36cb75f2b4, 0xbf6e1f784956452a]);
        let mut model = Xoshiro256ss::from_seed(7);
        let mut source = Source::from_seed(7);
        let mut answers = Vec::new();
        for max in [0, 1, 2, 9, 255, 1000, u64::MAX - 1] {
            let answer = source.choice(max);
            assert_eq!(Some(answer), model.below(max + 1), "{max}");
            assert!(answer <= max);
            answers.push(answer);
        }
        assert_eq!(source.choices(), answers);
        let mut same = Source::of(&Entry::Seed(0));
        assert_eq!(same.choice(u64::MAX), 0x99ec5f36cb75f2b4);
    }

    // spec: none - phase plan E0, 4.1: "same seed, same cases". Two sources
    // of one seed answer alike whatever is asked; two seeds differ.
    #[test]
    fn same_seed_same_choices() {
        let draw = |seed| {
            let mut source = Source::from_seed(seed);
            let value = (
                source.bool(),
                source.byte(),
                source.size(1000),
                source.bytes(20),
                source.list(5, |s| s.choice(u64::MAX)),
            );
            (value, source.choices().to_vec())
        };
        assert_eq!(draw(1), draw(1));
        assert_ne!(draw(1), draw(2));
    }

    // spec: none - phase plan E0, 6.2: "shrinks the recorded choice
    // sequence": a sequence is replayed as it stands, a number above the
    // bound counts as the bound, the end of the sequence reads as zeros,
    // and what is recorded is what was answered.
    #[test]
    fn a_replayed_source_answers_from_the_sequence() {
        let mut source = Source::replay(&[3, 9, u64::MAX]);
        assert_eq!(source.choice(5), 3);
        assert_eq!(source.choice(5), 5);
        assert_eq!(source.choice(u64::MAX), u64::MAX);
        assert_eq!(source.choice(5), 0);
        assert_eq!(source.choice(0), 0);
        assert_eq!(source.choices(), [3, 5, u64::MAX, 0, 0]);
        let mut same = Source::of(&Entry::Choices(vec![3, 9]));
        assert_eq!((same.choice(5), same.choice(9)), (3, 9));
    }

    // spec: none - this module's limit `MAX_CHOICES` = 65,536: the choice
    // after the 65,536th is 0 and is not recorded, from a sequence and from
    // a generator alike (a 64-bit draw that is 0 by chance has probability
    // 2^-64, and the seed is fixed).
    #[test]
    fn a_source_stops_at_the_limit() {
        assert_eq!(MAX_CHOICES, 65_536);
        let mut replayed = Source::replay(&vec![5; 65_537]);
        let mut random = Source::from_seed(3);
        for _ in 0..65_535 {
            replayed.choice(9);
            random.choice(u64::MAX);
        }
        assert_eq!(replayed.choice(9), 5);
        assert_ne!(random.choice(u64::MAX), 0);
        assert_eq!(replayed.choices().len(), 65_536);
        for _ in 0..2 {
            assert_eq!(replayed.choice(9), 0);
            assert_eq!(random.choice(u64::MAX), 0);
        }
        assert_eq!(replayed.choices().len(), 65_536);
        assert_eq!(random.choices().len(), 65_536);
    }

    // spec: none - the helpers of this module, each from its doc comment,
    // on sequences written by hand.
    #[test]
    fn the_helpers_are_built_from_choices() {
        let mut source = Source::replay(&[1, 0, 7]);
        assert_eq!(
            [source.bool(), source.bool(), source.bool()],
            [true, false, true]
        );
        assert_eq!(source.choices(), [1, 0, 1]);

        let mut source = Source::replay(&[65, 300]);
        assert_eq!((source.byte(), source.byte()), (65, 255));

        let mut source = Source::replay(&[4, 9]);
        assert_eq!((source.size(8), source.size(8)), (4, 8));

        // A length, then that many bytes; the 30 is not read.
        let mut source = Source::replay(&[2, 10, 20, 30]);
        assert_eq!(source.bytes(5), [10, 20]);
        assert_eq!(source.choices(), [2, 10, 20]);
        let mut source = Source::replay(&[9, 1, 2, 3, 4]);
        assert_eq!(source.bytes(3), [1, 2, 3]);

        let items = ["a", "b", "c"];
        let mut source = Source::replay(&[2, 0, 5]);
        assert_eq!(source.pick(&items), Some(&"c"));
        assert_eq!(source.pick(&items), Some(&"a"));
        assert_eq!(source.pick(&items), Some(&"c"));
        assert_eq!(source.pick::<u8>(&[]), None);
        assert_eq!(source.choices(), [2, 0, 2]);

        // Flag, item, flag, item, flag 0: two items.
        let mut source = Source::replay(&[1, 70, 5, 90, 0, 6]);
        assert_eq!(source.list(10, |s| s.choice(100)), [70, 90]);
        assert_eq!(source.choices(), [1, 70, 5, 90, 0]);
        // A flag above 7 counts as 7. The list is full after two items,
        // and no flag is drawn for a third.
        let mut source = Source::replay(&[8, 1, 1, 1, 1, 1]);
        assert_eq!(source.list(2, |s| s.choice(100)), [1, 1]);
        assert_eq!(source.choices(), [7, 1, 1, 1]);
        let mut source = Source::replay(&[1]);
        assert_eq!(source.list(0, |s| s.choice(100)), []);
        assert_eq!(source.choices(), []);
    }

    /// A number up to a million.
    fn number(source: &mut Source) -> u64 {
        source.choice(1_000_000)
    }

    /// A list of at most 20 numbers up to 1000.
    fn numbers(source: &mut Source) -> Vec<u64> {
        source.list(20, |s| s.choice(1000))
    }

    fn at_most(limit: u64) -> impl Fn(&u64) -> Result<(), String> {
        move |value| {
            if *value > limit {
                Err(format!("{value} is above {limit}"))
            } else {
                Ok(())
            }
        }
    }

    fn counterexample<T: std::fmt::Debug>(result: Result<(), Failure<T>>) -> Counterexample<T> {
        match result {
            Err(Failure::Property(found)) => *found,
            other => panic!("no counterexample: {other:?}"),
        }
    }

    /// The seed of case `index` of the property `name`, by the rule at
    /// `HARNESS_SEED`, from the generator and not from the harness.
    fn seed_of_case(name: &str, index: usize) -> u64 {
        assert_eq!(HARNESS_SEED, 8098710684552490862);
        let mut stream = Xoshiro256ss::from_seed(HARNESS_SEED).fork(name);
        (0..=index).map(|_| stream.next_u64()).last().unwrap()
    }

    // spec: rules:tdd:19
    // CLAUDE.md, "Test-driven development", L65: "| Property | Invariants
    // hold for generated input (parse → write → parse gives the same
    // document; decode ∘ encode is the identity) | `testkit::prop` (our own
    // harness) in the crate |"; phase plan E0, 4.1: "a property failing for
    // values > 1000 shrinks to exactly 1001". Of the numbers up to a
    // million, 1001 is the smallest above 1000, whichever case found the
    // failure; the one choice that makes it is 1001.
    #[test]
    fn property_harness_shrinks_to_minimal_counterexample() {
        let found = counterexample(run("above", 256, "", number, at_most(1000)));
        assert_eq!(found.value, 1001);
        assert_eq!(found.choices, [1001]);
        assert_eq!(found.message, "1001 is above 1000");
        assert_eq!(found.name, "above");
        // A property that holds passes, and so does one with no cases.
        assert_eq!(run("holds", 256, "", number, at_most(1_000_000)), Ok(()));
        assert_eq!(run("none", 0, "", number, at_most(0)), Ok(()));
    }

    // spec: none - phase plan E0, 4.1: "a failing list property shrinks to
    // length 1". The property "no element is above 10" fails for a list
    // exactly when one element does; the smallest such list has that one
    // element, and it is 11. Its choices: flag 1 (the smallest that is not
    // the end), 11, flag 0.
    #[test]
    fn a_failing_list_property_shrinks_to_length_one() {
        let small = |list: &Vec<u64>| match list.iter().find(|x| **x > 10) {
            Some(x) => Err(format!("{x} is above 10")),
            None => Ok(()),
        };
        let found = counterexample(run("list", 256, "", numbers, small));
        assert_eq!(found.value, [11]);
        assert_eq!(found.choices, [1, 11, 0]);
        // From a list written out: five elements, the third and the fifth
        // above 10.
        let start = "choices=7 3 7 4 7 500 7 2 7 900 0\t-\n";
        let found = counterexample(run("list", 0, start, numbers, small));
        assert_eq!(found.value, [11]);
        assert_eq!(found.choices, [1, 11, 0]);
        assert_eq!(found.origin, Origin::Regression { line: 1 });
    }

    // spec: none - phase plan E0, 4.1: "same seed, same cases", and the
    // rule at `HARNESS_SEED`. The values a property is run on are the same
    // in two runs; they are what the rule gives (case n draws from the
    // seed that is the n-th output of the name's stream); more cases begin
    // with the same cases; another name has other cases.
    #[test]
    fn same_name_same_cases() {
        let cases = |name: &str, count: u32| {
            let seen = std::cell::RefCell::new(Vec::new());
            let result = run(name, count, "", number, |value| {
                seen.borrow_mut().push(*value);
                Ok(())
            });
            assert_eq!(result, Ok(()));
            seen.into_inner()
        };
        let first = cases("p", 50);
        assert_eq!(first.len(), 50);
        assert_eq!(first, cases("p", 50));
        assert_eq!(first[..], cases("p", 70)[..50]);
        assert_ne!(first, cases("q", 50));
        for (index, value) in first.iter().enumerate() {
            let mut model = Xoshiro256ss::from_seed(seed_of_case("p", index));
            assert_eq!(Some(*value), model.below(1_000_001), "case {index}");
        }
        // The seed of the case that failed is reported, with its number.
        let found = counterexample(run("p", 50, "", number, at_most(0)));
        let failing = first.iter().position(|value| *value > 0).unwrap();
        assert_eq!(
            found.origin,
            Origin::Case {
                index: failing as u32,
                seed: seed_of_case("p", failing),
            }
        );
        assert_eq!(found.value, 1);
    }

    // spec: none - phase plan E0, 4.1: "regression file replayed first";
    // rules, "Test-driven development": "A failing seed is committed as a
    // regression test". The entries run in the order of the file and
    // before any case; an entry for which the property holds is passed
    // over; the first that fails is reported with its line, although every
    // generated case would fail too.
    #[test]
    fn regression_entries_are_replayed_first() {
        let seen = std::cell::RefCell::new(Vec::new());
        let file = "choices=5\t2026-12-07 a sequence\n\
                    seed=0x7\tthe seed of a case\n\
                    choices=\tthe empty sequence\n\
                    choices=3000000 9\tabove the bound, and one too many\n";
        let result = run("p", 2, file, number, |value| {
            seen.borrow_mut().push(*value);
            Ok(())
        });
        assert_eq!(result, Ok(()));
        let from_seed_7 = Xoshiro256ss::from_seed(7).below(1_000_001).unwrap();
        let case = |index| {
            Xoshiro256ss::from_seed(seed_of_case("p", index))
                .below(1_000_001)
                .unwrap()
        };
        assert_eq!(
            seen.into_inner(),
            [5, from_seed_7, 0, 1_000_000, case(0), case(1)]
        );

        let file = "choices=1000\tholds\nchoices=1500\tfails\nchoices=2000\tnot reached\n";
        let found = counterexample(run("p", 256, file, number, at_most(1000)));
        assert_eq!(found.origin, Origin::Regression { line: 2 });
        assert_eq!(found.value, 1001);
    }

    // spec: none - the format of a regression file as this module's
    // documentation gives it: strict tab-separated text of two fields, the
    // first `seed=0x<hex>` or `choices=<decimal> ...`. A file that cannot
    // be read fails the property before anything runs.
    #[test]
    fn a_malformed_regression_file_is_an_error() {
        use RegressionErrorKind::{Entry as BadEntry, Table};
        use tsv::TsvErrorKind;
        let error = |line, kind| Err(RegressionError { line, kind });
        assert_eq!(regressions(""), Ok(vec![]));
        assert_eq!(
            regressions(
                "seed=0x0\t-\nseed=0xFFFFffffFFFFffff\t-\nchoices=0 18446744073709551615\t-\n"
            ),
            Ok(vec![
                (1, Entry::Seed(0)),
                (2, Entry::Seed(u64::MAX)),
                (3, Entry::Choices(vec![0, u64::MAX])),
            ])
        );
        assert_eq!(
            regressions("choices=1\t-\nchoices=1\n"),
            error(
                2,
                Table(TsvErrorKind::FieldCount {
                    expected: 2,
                    found: 1
                })
            )
        );
        assert_eq!(
            regressions("choices=1\t-"),
            error(1, Table(TsvErrorKind::NoFinalNewline))
        );
        for entry in [
            "",
            "1",
            "seed=7",
            "seed=0x",
            "seed=0x+7",
            "seed=0x12345678123456781",
            "seed=0xg",
            "Seed=0x7",
            "choices",
            "choices= 1",
            "choices=1 ",
            "choices=1  2",
            "choices=+1",
            "choices=-1",
            "choices=0x1",
            "choices=18446744073709551616",
            "choices=1,2",
        ] {
            let file = format!("choices=1\tfine\n{entry}\tnote\n");
            assert_eq!(regressions(&file), error(2, BadEntry), "{entry:?}");
        }
        // Nothing runs when the file is malformed.
        let result = run("p", 256, "choices=1500\t-\nx\t-\n", number, |_| {
            panic!("the property was run")
        });
        assert_eq!(
            result,
            Err(Failure::Regressions(RegressionError {
                line: 2,
                kind: BadEntry
            }))
        );
    }

    // spec: none - phase plan E0, 2.2: "failure prints the seed and the
    // minimal sequence". The text of a failure, in full: the property and
    // what it said, the value, the case and its seed (or the line of the
    // regression file), and last the line to add to the regression file,
    // entry and note with a tab between.
    #[test]
    fn a_failure_prints_the_seed_and_the_minimal_sequence() {
        let failure: Failure<u64> = Failure::Property(Box::new(Counterexample {
            name: "above".to_string(),
            origin: Origin::Case {
                index: 3,
                seed: 0xabc,
            },
            choices: vec![1001],
            value: 1001,
            message: "1001 is above 1000".to_string(),
            shrink_runs: 12,
        }));
        assert_eq!(
            failure.to_string(),
            "property `above` fails: 1001 is above 1000\n\
             \x20 value: 1001\n\
             \x20 found by case 3, seed=0x0000000000000abc; shrunk in 12 runs\n\
             \x20 the line that replays it, for the property's regression file:\n\
             choices=1001\t<date, and what this found>"
        );
        let failure: Failure<Vec<u64>> = Failure::Property(Box::new(Counterexample {
            name: "list".to_string(),
            origin: Origin::Regression { line: 2 },
            choices: vec![1, 11, 0],
            value: vec![11],
            message: "m".to_string(),
            shrink_runs: 0,
        }));
        assert_eq!(
            failure.to_string(),
            "property `list` fails: m\n\
             \x20 value: [11]\n\
             \x20 found by line 2 of the regression file; shrunk in 0 runs\n\
             \x20 the line that replays it, for the property's regression file:\n\
             choices=1 11 0\t<date, and what this found>"
        );
        // What a run reports is printed the same way, with the seed the
        // rule gives.
        let failure = run("p", 50, "", number, at_most(0)).unwrap_err();
        let Failure::Property(found) = &failure else {
            panic!("{failure:?}")
        };
        let Origin::Case { index, seed } = found.origin else {
            panic!("{failure:?}")
        };
        assert_eq!(seed, seed_of_case("p", index as usize));
        assert_eq!(
            failure.to_string(),
            format!(
                "property `p` fails: 1 is above 0\n\
                 \x20 value: 1\n\
                 \x20 found by case {index}, seed=0x{seed:016x}; shrunk in {} runs\n\
                 \x20 the line that replays it, for the property's regression file:\n\
                 choices=1\t<date, and what this found>",
                found.shrink_runs
            )
        );
        // The printed line is an entry the reader takes.
        assert_eq!(
            regressions("choices=1\t<date, and what this found>\n"),
            Ok(vec![(1, Entry::Choices(vec![1]))])
        );
        assert_eq!(Entry::Seed(0xabc).to_string(), "seed=0x0000000000000abc");
        assert_eq!(Entry::Choices(vec![]).to_string(), "choices=");

        let unreadable =
            |line, kind| -> Failure<u64> { Failure::Regressions(RegressionError { line, kind }) };
        assert_eq!(
            unreadable(
                2,
                RegressionErrorKind::Table(tsv::TsvErrorKind::FieldCount {
                    expected: 2,
                    found: 1
                })
            )
            .to_string(),
            "regression file: line 2: 1 fields, expected 2"
        );
        assert_eq!(
            unreadable(7, RegressionErrorKind::Entry).to_string(),
            "regression file: line 7: the entry is neither `seed=0x<hex digits>` \
             nor `choices=<numbers>`"
        );
    }

    // spec: none - phase plan E0, 2.2: "`check(name, cases, gen, prop)`".
    // A property that holds passes without a word.
    #[test]
    fn check_passes_a_property_that_holds() {
        check("holds", 256, number, at_most(1_000_000));
        check_regressions("holds", 256, "choices=7\t-\n", number, at_most(1_000_000));
    }

    // spec: none - phase plan E0, 2.2: "`check(name, cases, gen, prop)`;
    // ... failure prints the seed and the minimal sequence". The panic
    // carries the failure's text; its last line is the minimal sequence.
    #[test]
    #[should_panic(expected = "regression file:\nchoices=1001\t<date, and what this found>")]
    fn check_panics_with_the_failure() {
        check("above", 256, number, at_most(1000));
    }

    // spec: none - as above, for the first line of the panic.
    #[test]
    #[should_panic(expected = "property `above` fails: 1001 is above 1000\n  value: 1001\n")]
    fn check_names_the_property_and_the_value() {
        check("above", 256, number, at_most(1000));
    }

    // spec: none - phase plan E0, 4.1: "regression file replayed first",
    // through `check_regressions`: no case is generated (0 cases), so the
    // failure can only come from the file.
    #[test]
    #[should_panic(expected = "found by line 1 of the regression file")]
    fn check_regressions_replays_the_file() {
        check_regressions("above", 0, "choices=1500\t-\n", number, at_most(1000));
    }

    // spec: none - as above: a file that cannot be read fails the test.
    #[test]
    #[should_panic(expected = "regression file: line 1: the last line does not end")]
    fn check_regressions_rejects_a_malformed_file() {
        check_regressions("above", 0, "choices=1500\t-", number, at_most(1_000_000));
    }

    // spec: none - this module's documentation: a panic in the property is
    // not caught, and the line that replays the case is reported first. The
    // expected seed is the one the rule at `HARNESS_SEED` gives for case 0.
    #[test]
    fn a_panic_leaves_the_line_that_replays_it() {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        let lines = std::cell::RefCell::new(Vec::new());
        let report = |line: &str| lines.borrow_mut().push(line.to_string());
        let on_77 = |value: &u64| {
            assert_ne!(*value, 77, "the property panics");
            Ok(())
        };
        let file = "choices=5\t-\nchoices=77\t-\n";
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            run_with("p", 9, file, number, on_77, 10, &report)
        }));
        assert!(outcome.is_err());
        assert_eq!(
            *lines.borrow(),
            [
                "property `p` panicked; the line that replays it, for the property's \
             regression file:\nchoices=77\t<date, and what this found>"
            ]
        );

        lines.borrow_mut().clear();
        let always = |_: &u64| -> Result<(), String> { panic!("the property panics") };
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            run_with("p", 9, "", number, always, 10, &report)
        }));
        assert!(outcome.is_err());
        assert_eq!(
            *lines.borrow(),
            [format!(
                "property `p` panicked; the line that replays it, for the property's \
             regression file:\nseed=0x{:016x}\t<date, and what this found>",
                seed_of_case("p", 0)
            )]
        );

        // A panic while shrinking: the sequence being tried is reported.
        // From 1500 the first edit removes the choice, and the value is 0.
        lines.borrow_mut().clear();
        let fragile = |value: &u64| {
            assert_ne!(*value, 0, "the property panics");
            at_most(1000)(value)
        };
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            run_with("p", 0, "choices=1500\t-\n", number, fragile, 10, &report)
        }));
        assert!(outcome.is_err());
        assert_eq!(
            *lines.borrow(),
            [
                "property `p` panicked; the line that replays it, for the property's \
             regression file:\nchoices=\t<date, and what this found>"
            ]
        );

        // Nothing is reported when nothing panics, pass or fail.
        lines.borrow_mut().clear();
        let passed = run_with("p", 9, file, number, at_most(1_000_000), 10, &report);
        assert_eq!(passed, Ok(()));
        let failed = run_with("p", 9, file, number, at_most(0), 10, &report);
        assert!(failed.is_err());
        assert_eq!(*lines.borrow(), [] as [String; 0]);
    }

    // spec: none - the task's rule for this harness: "the shrinker never
    // returns a passing value", here for properties that do not fail from
    // some number on. Each expected value is worked out by hand from the
    // two edits in the module's "Limits": remove the choice (the value is
    // then 0), and lower it by bisection.
    #[test]
    fn the_shrinker_never_returns_a_passing_value() {
        // Fails for 1200 and 1500 only. From 1500: 0 holds, and the
        // bisection between 0 and 1500 tries 750, 1125, 1312, 1406, 1453,
        // 1476, 1488, 1494, 1497, 1498, 1499, which all hold. 1200 is not
        // found, and 1500 stays.
        let two = |value: &u64| match *value {
            1200 | 1500 => Err("one of the two".to_string()),
            _ => Ok(()),
        };
        let found = counterexample(run("two", 0, "choices=1500\t-\n", number, two));
        assert_eq!(found.value, 1500);
        assert_eq!(found.choices, [1500]);
        assert_eq!(found.shrink_runs, 13);
        assert!(two(&found.value).is_err());

        // Fails for the even numbers from 100 on. From 1000 the bisection
        // goes 500, 250, (125 holds), (187 holds), 218, 202, 194, 190, 188
        // and stops next to 187; the next rounds end at 144, 106 and 100,
        // and a last round finds nothing below 100.
        let even = |value: &u64| {
            if *value >= 100 && value.is_multiple_of(2) {
                Err("even".to_string())
            } else {
                Ok(())
            }
        };
        let found = counterexample(run("even", 0, "choices=1000\t-\n", number, even));
        assert_eq!(found.value, 100);
        assert!(even(&found.value).is_err());

        // Whatever the cases find, what is returned fails the property,
        // with the message the property gives for it, and replaying the
        // choices gives the value.
        for name in ["a", "b", "c", "d"] {
            let odd_sum = |list: &Vec<u64>| {
                let sum: u64 = list.iter().sum();
                if sum % 2 == 1 && sum > 300 {
                    Err(format!("sum {sum}"))
                } else {
                    Ok(())
                }
            };
            let found = counterexample(run(name, 256, "", numbers, odd_sum));
            assert_eq!(odd_sum(&found.value), Err(found.message.clone()));
            assert_eq!(numbers(&mut Source::replay(&found.choices)), found.value);
            let mut replayed = Source::replay(&found.choices);
            numbers(&mut replayed);
            assert_eq!(replayed.choices(), found.choices);
        }
    }

    // spec: none - this module's limit on shrinking through `run`:
    // `MAX_SHRINK_RUNS`, 10,000 runs. 200 choices of 2^64 - 1 under the
    // property "some choice is 0": removing choices replays zeros, which
    // hold, and so does lowering a choice to 0; each choice is lowered by
    // bisection to 1, 63 or 64 runs each, more than 12,000 in all. The
    // shrinking therefore stops after exactly 10,000 runs.
    #[test]
    fn run_shrinks_for_ten_thousand_runs_and_no_more() {
        let start = format!("choices={}\t-\n", vec![u64::MAX.to_string(); 200].join(" "));
        let generate = |source: &mut Source| -> Vec<u64> {
            (0..200).map(|_| source.choice(u64::MAX)).collect()
        };
        let property = |values: &Vec<u64>| {
            if values.contains(&0) {
                Ok(())
            } else {
                Err("no zero".to_string())
            }
        };
        let found = counterexample(run("p", 0, &start, generate, property));
        assert_eq!(found.shrink_runs, 10_000);
    }

    // spec: none - this module's shrinking, "Lowers each choice in turn:
    // to 0 if that fails too". From 5 5 with the property "the second
    // number is 0", the first choice fails at 0 and becomes 0; removing
    // either choice replays a 0 second, which holds; bisection lowers the
    // second from 5 by 2 and 1. By hand: 0 1.
    #[test]
    fn a_choice_is_lowered_to_0_where_the_property_still_fails() {
        let generate = |source: &mut Source| (source.choice(10), source.choice(10));
        let property = |pair: &(u64, u64)| {
            if pair.1 == 0 {
                Ok(())
            } else {
                Err("second above 0".to_string())
            }
        };
        let found = counterexample(run("p", 0, "choices=5 5\t-\n", generate, property));
        assert_eq!((found.value, found.choices), ((0, 1), vec![0, 1]));
    }

    // spec: none - doc of `Source::byte`: "A byte: one choice up to 255".
    // A replayed choice above that is recorded as 255.
    #[test]
    fn a_byte_records_a_choice_of_at_most_255() {
        let mut source = Source::replay(&[300]);
        assert_eq!(source.byte(), 255);
        assert_eq!(source.choices(), [255]);
    }

    // spec: none - phase plan E0, 4.6: a property runs `COMMIT_CASES`
    // (256) cases in the fast and commit tiers and `NIGHTLY_CASES`
    // (20,000) in the nightly tier; `cases` gives one of the two.
    #[test]
    fn cases_is_one_of_the_tiers_counts() {
        assert!([256, 20_000].contains(&cases()), "{}", cases());
    }

    // spec: none - this module's limit on shrinking: at most `max_runs`
    // runs (`MAX_SHRINK_RUNS` = 10,000 through `run`), and the best value
    // seen by then is returned. From 900000 with the property "at most
    // 1000": the empty sequence and 0 hold (two runs), then the bisection
    // finds 450000, 225000 and 112500 failing, and the limit of 5 is
    // reached.
    #[test]
    fn shrinking_stops_at_the_limit_on_runs() {
        assert_eq!(MAX_SHRINK_RUNS, 10_000);
        let limited = |max_runs| {
            let runs = std::cell::Cell::new(0_u32);
            let property = |value: &u64| {
                runs.set(runs.get() + 1);
                at_most(1000)(value)
            };
            let start = "choices=900000\t-\n";
            let result = run_with("p", 0, start, number, property, max_runs, &|_| {});
            let found = counterexample(result);
            (found.value, found.shrink_runs, runs.get())
        };
        assert_eq!(limited(0), (900_000, 0, 1));
        assert_eq!(limited(1), (900_000, 1, 2));
        assert_eq!(limited(2), (900_000, 2, 3));
        assert_eq!(limited(3), (450_000, 3, 4));
        assert_eq!(limited(5), (112_500, 5, 6));
        // Without a limit that bites: the empty sequence and 0 (2 runs);
        // 19 steps of bisection: 450000, 225000, 112500, 56250, 28125,
        // 14062, 7031, 3515 and 1757 fail, 878 holds, 1317 and 1097 fail,
        // 987 holds, 1042 and 1014 fail, 1000 holds, 1007, 1003 and 1001
        // fail; then a second round that finds nothing: the empty sequence
        // and 0 (2 runs), and 500, 750, 875, 938, 969, 985, 993, 997, 999
        // and 1000, which hold (10 runs). 2 + 19 + 2 + 10 = 33.
        assert_eq!(limited(10_000), (1001, 33, 34));
    }

    // spec: none - the order this module's documentation defines, after
    // MacIver and Donaldson 2020, section 2: shorter first, then the
    // smaller at the first difference; nothing is before itself.
    #[test]
    fn shortlex_puts_short_before_small() {
        assert!(shortlex_less(&[], &[0]));
        assert!(shortlex_less(&[9, 9], &[0, 0, 0]));
        assert!(!shortlex_less(&[0, 0, 0], &[9, 9]));
        assert!(shortlex_less(&[1, 5], &[2, 0]));
        assert!(!shortlex_less(&[2, 0], &[1, 5]));
        assert!(shortlex_less(&[1, 5], &[1, 6]));
        assert!(!shortlex_less(&[1, 5], &[1, 5]));
        assert!(!shortlex_less(&[], &[]));
    }

    // spec: none - this module's documentation: an edit is kept only when
    // "the sequence the generator then consumed is smaller", in shortlex
    // order. This generator reads one number after a first choice of 1 and
    // three after a first choice of 0, so the empty sequence, which reads
    // as zeros, makes it consume four choices where it had two. The
    // property fails for every value. From [1, 5]: without the 5 the
    // sequence [1, 0] is consumed, which is smaller; every edit of the
    // first choice gives [0, 0, 0, 0], which is longer and is refused.
    #[test]
    fn an_edit_that_makes_the_sequence_longer_is_refused() {
        let generate = |source: &mut Source| {
            let count = if source.choice(1) == 1 { 1 } else { 3 };
            (0..count).map(|_| source.choice(10)).collect::<Vec<u64>>()
        };
        let never = |_: &Vec<u64>| Err("fails".to_string());
        let found = counterexample(run("p", 0, "choices=1 5\t-\n", generate, never));
        assert_eq!(found.choices, [1, 0]);
        assert_eq!(found.value, [0]);
    }

    // spec: none - this module's "Limits": the shrinker removes runs of
    // choices, and a list item is a run of two (flag, number). From the
    // list [3, 500] with the property "no element is above 10", removing
    // any one choice gives a list that holds (the flags and numbers change
    // places), so the lowering comes first and gives [1 0 1 11 0], the
    // list [0, 11]; removing the run "0 1" then gives [1 11 0].
    #[test]
    fn a_list_item_is_removed_as_a_run_of_two() {
        let small = |list: &Vec<u64>| match list.iter().find(|x| **x > 10) {
            Some(x) => Err(format!("{x} is above 10")),
            None => Ok(()),
        };
        let found = counterexample(run("p", 0, "choices=7 3 7 500 0\t-\n", numbers, small));
        assert_eq!(found.value, [11]);
        assert_eq!(found.choices, [1, 11, 0]);
    }

    // spec: none - the removal of runs as this module's `delete` documents
    // it: runs of 8, 4, 2 and 1, from the end towards the start, and after
    // a removal the search goes on before the removed run; a choice that
    // is 0 is not lowered. The generator reads six choices whatever they
    // are, the property fails for every value, and the runs are counted by
    // hand from [1 1 1 1 1 1]:
    //   runs of 4: without the last four, [1 1 0 0 0 0] is consumed: kept
    //     (1 run); two choices are left before the run, fewer than 4.
    //   runs of 2: ending at 6, 5 and 4 the same sequence comes back (3
    //     runs); ending at 3, [1 0 0 0 0 0]: kept (1 run).
    //   runs of 1: ending at 6, 5, 4, 3 and 2 the same sequence comes back
    //     (5 runs); the first choice removed gives zeros: kept (1 run).
    //   lowering: every choice is 0, no run.
    //   second round, nothing kept: 3 runs of 4, 5 of 2, 6 of 1.
    // 1 + 4 + 6 + 14 = 25.
    #[test]
    fn each_run_of_choices_is_tried_once_in_a_round() {
        let six = |source: &mut Source| (0..6).map(|_| source.choice(9)).collect::<Vec<u64>>();
        let never = |_: &Vec<u64>| Err("fails".to_string());
        let start = "choices=1 1 1 1 1 1\t-\n";
        let found = counterexample(run("p", 0, start, six, never));
        assert_eq!(found.choices, [0; 6]);
        assert_eq!(found.shrink_runs, 25);
        // Eight choices: the run of 8 is all of them, and zeros come back:
        // kept (1 run). Then nothing is kept: 5 runs of 4 (ending at 8 to
        // 4), 7 of 2, 8 of 1. Second round: 1 run of 8, and 5, 7, 8 again.
        // 1 + 20 + 21 = 42.
        let eight = |source: &mut Source| (0..8).map(|_| source.choice(9)).collect::<Vec<u64>>();
        let start = "choices=1 1 1 1 1 1 1 1\t-\n";
        let found = counterexample(run("p", 0, start, eight, never));
        assert_eq!(found.choices, [0; 8]);
        assert_eq!(found.shrink_runs, 42);
    }

    // spec: none - phase plan E0, 4.6: "Property tests (256 cases in
    // `commit`, 20,000 in `nightly`)".
    #[test]
    fn the_case_counts_are_those_of_the_plan() {
        assert_eq!(COMMIT_CASES, 256);
        assert_eq!(NIGHTLY_CASES, 20_000);
    }

    // spec: none - this module's `delete`: "What follows a removed run
    // moves up", no more and no less than the run is removed, and (module
    // "Limits") the result is minimal among the edits only. The generator
    // reads four choices; the property fails when the second or the third
    // is 5 or more. From [3 0 7 0], by hand: no run of 4 or 2 can go (the
    // 7 leaves, or lands in the first place); of the single choices, the
    // fourth gives the same sequence, the third and second give a value
    // that holds or a sequence that is not smaller ([3 7 0 0]), and
    // without the first the 7 moves up: [0 7 0 0] fails and is kept.
    // Lowering the 7 gives 5 (0, 3 and 4 hold). No edit improves
    // [0 5 0 0], although [0 0 5 0] fails too and is smaller.
    #[test]
    fn a_removed_run_moves_what_follows_up() {
        let four = |source: &mut Source| (0..4).map(|_| source.choice(9)).collect::<Vec<u64>>();
        let middle = |value: &Vec<u64>| match value.get(1..3) {
            Some(pair) if pair.iter().any(|x| *x >= 5) => Err("5 or more".to_string()),
            _ => Ok(()),
        };
        let found = counterexample(run("p", 0, "choices=3 0 7 0\t-\n", four, middle));
        assert_eq!(found.choices, [0, 5, 0, 0]);
        assert_eq!(middle(&vec![0, 0, 5, 0]), Err("5 or more".to_string()));
    }

    // spec: none - phase plan E0, 4.6: property tests run "256 cases in the
    // commit tier and 20,000 in the nightly tier"; 2.2: how a tier selects
    // the count is settled in step A7a: the gate sets `TESTKIT_PROP_CASES`
    // to `commit` or `nightly` for the step. Without the variable (a plain
    // `cargo test`) the count is that of the commit tier. Any other value
    // is refused with the value in the message, never read as a default.
    #[test]
    fn case_count_follows_the_name_the_tier_hands_over() {
        assert_eq!(CASES_VARIABLE, "TESTKIT_PROP_CASES");
        assert_eq!(cases_for(None), Ok(256));
        assert_eq!(cases_for(Some("commit")), Ok(256));
        assert_eq!(cases_for(Some("nightly")), Ok(20_000));
        for bad in ["", "256", "20000", "Nightly", "nightly ", "fast", "-"] {
            let error = cases_for(Some(bad)).unwrap_err();
            assert!(
                error.contains("TESTKIT_PROP_CASES") && error.contains(&format!("{bad:?}")),
                "{bad:?}: {error}"
            );
        }
    }
}
