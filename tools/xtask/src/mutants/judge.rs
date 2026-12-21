//! From the results of the mutants to the findings and the report. Phase
//! plan E0, 6.10: "Report per crate and genre", "No silent pass",
//! "Equivalent mutants". Nothing here runs a program.

use super::build::Removal;
use super::source::Excuse;
use crate::error::Finding;
use std::collections::{BTreeMap, BTreeSet};

/// What became of a mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// A test failed on it.
    Killed,
    /// Every test that reaches it passed on it.
    Survived,
    /// No test reaches it: it survived without a run.
    Unreached,
    /// It did not compile, found as the build loop says.
    Unviable(Removal),
    /// The tests did not end within the time limit.
    TimedOut,
    /// The machine, not the mutant, stopped its test twice.
    Undecided,
}

/// One mutant of the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tested {
    /// The mutant's name: `<file>:<line>:<column>: <genre>: <what>`.
    pub name: String,
    /// The package it changes.
    pub package: String,
    /// The file it changes, from the root.
    pub file: String,
    /// The 1-based line of its place.
    pub line: usize,
    /// The genre.
    pub genre: String,
    /// Whether its place lies under a `cfg` predicate whose value is not
    /// known to the rewriting.
    pub cfg: bool,
    /// Whether it was run again after the unmutated check of its program
    /// failed.
    pub rerun: bool,
    /// The result.
    pub outcome: Outcome,
}

/// What the judgement needs to know of one source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFacts {
    /// [`super::source::Source::excuses`] of the file.
    pub excuses: Result<Vec<Excuse>, (usize, String)>,
    /// The lines in scope: `None` for the whole file (`--full`).
    pub changed: Option<BTreeSet<usize>>,
    /// The first changed line that is logic, when the run is `--changed`
    /// and there is one.
    pub logic_changed: Option<usize>,
}

/// The numbers of the report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Mutants generated.
    pub generated: usize,
    /// Those that did not compile.
    pub unviable: usize,
    /// Of `unviable`, those a search of their function found.
    pub searched: usize,
    /// Of `unviable`, those removed with their site.
    pub site: usize,
    /// Those a test failed on.
    pub killed: usize,
    /// Those every test that reaches them passed on, `unreached`
    /// included.
    pub survived: usize,
    /// Of `survived`, those no test reaches.
    pub unreached: usize,
    /// Of `unreached`, those under a `cfg` predicate.
    pub cfg: usize,
    /// Those whose tests did not end in time.
    pub timed_out: usize,
    /// Those the machine stopped twice.
    pub undecided: usize,
    /// Those run again after a failed check of their program.
    pub rerun: usize,
}

/// The judgement of one run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    /// The numbers per crate and genre.
    pub rows: BTreeMap<(String, String), Counts>,
    /// Their sum.
    pub total: Counts,
    /// Survivors that no equivalence comment accepts.
    pub unexcused: usize,
    /// Equivalence comments that accept a survivor: the reasons.
    pub reasons: usize,
    /// `MU001`, `MU002`, `MU004`, `MU006`, `MU009`, by place.
    pub findings: Vec<Finding>,
}

/// The share of unviable mutants of a genre above which `MU004` is
/// raised, in percent (phase plan E0, 6.10: "more than 40 %").
pub const UNVIABLE_LIMIT: usize = 40;

/// Whether survivors and stale comments in the file at `path` are
/// findings: not in `tools/`, whose survivors are counted only (decision
/// U37-E1).
fn chased(path: &str) -> bool {
    !path.starts_with("tools/")
}

/// Adds to `changed` the lines whose equivalence comment is on a changed
/// line: a new or edited comment is judged with the code it speaks of.
pub fn widen(changed: &mut BTreeSet<usize>, excuses: &[Excuse]) {
    for excuse in excuses {
        if changed.contains(&excuse.comment) {
            changed.insert(excuse.target);
        }
    }
}

impl Counts {
    fn add(&mut self, mutant: &Tested) {
        self.generated += 1;
        self.rerun += usize::from(mutant.rerun);
        match mutant.outcome {
            Outcome::Killed => self.killed += 1,
            Outcome::Survived => self.survived += 1,
            Outcome::Unreached => {
                self.survived += 1;
                self.unreached += 1;
                self.cfg += usize::from(mutant.cfg);
            }
            Outcome::Unviable(how) => {
                self.unviable += 1;
                self.searched += usize::from(how == Removal::Search);
                self.site += usize::from(how == Removal::Site);
            }
            Outcome::TimedOut => self.timed_out += 1,
            Outcome::Undecided => self.undecided += 1,
        }
    }
}

/// Judges a run. `full` is true for `--full`: only then is `MU004` raised.
pub fn judge(tested: &[Tested], files: &BTreeMap<String, FileFacts>, full: bool) -> Verdict {
    let mut verdict = Verdict::default();
    // The findings with what orders them: file, line, code.
    let mut found: Vec<(String, usize, &'static str, String)> = Vec::new();
    // Per genre: its mutants, those that do not build, and the first file.
    let mut genres: BTreeMap<&str, (usize, usize, &str)> = BTreeMap::new();
    for mutant in tested {
        let key = (mutant.package.clone(), mutant.genre.clone());
        verdict.rows.entry(key).or_default().add(mutant);
        verdict.total.add(mutant);
        let entry = genres
            .entry(mutant.genre.as_str())
            .or_insert((0, 0, mutant.file.as_str()));
        entry.0 += 1;
        entry.1 += usize::from(matches!(mutant.outcome, Outcome::Unviable(_)));
        entry.2 = entry.2.min(mutant.file.as_str());
    }
    // A comment stays alive on a line with a survivor, and with a mutant
    // whose outcome the machine decided (timed out, undecided): that one
    // may survive in the next run (plan 6.10, "Equivalence comments", A20).
    // An out-of-reach comment stays alive with a killed mutant too: whether
    // that one falls within the cap depends on the recorded costs (U29-E1).
    let survivors = |file: &str, excuse: &Excuse| {
        tested.iter().any(|mutant| {
            let alive = match mutant.outcome {
                Outcome::Survived | Outcome::Unreached | Outcome::TimedOut | Outcome::Undecided => {
                    true
                }
                Outcome::Killed => excuse.reach,
                Outcome::Unviable(_) => false,
            };
            alive && mutant.file == file && mutant.line == excuse.target
        })
    };
    for (path, facts) in files {
        match &facts.excuses {
            Err((line, text)) => found.push((path.clone(), *line, "MU006", text.clone())),
            Ok(excuses) => {
                for excuse in excuses {
                    let judged = facts
                        .changed
                        .as_ref()
                        .is_none_or(|changed| changed.contains(&excuse.target));
                    if survivors(path, excuse) {
                        verdict.reasons += 1;
                    } else if judged && chased(path) {
                        found.push((
                            path.clone(),
                            excuse.comment,
                            "MU006",
                            format!(
                                "the equivalence comment is stale: no mutant survives on line {}",
                                excuse.target
                            ),
                        ));
                    }
                }
            }
        }
        let silent = !tested.iter().any(|mutant| &mutant.file == path);
        if let (Some(line), true) = (facts.logic_changed, silent) {
            found.push((
                path.clone(),
                line,
                "MU002",
                "logic changed here and no mutant was generated for the file".to_string(),
            ));
        }
    }
    for mutant in tested {
        let excused = files
            .get(&mutant.file)
            .and_then(|facts| facts.excuses.as_ref().ok())
            .is_some_and(|excuses| excuses.iter().any(|excuse| excuse.target == mutant.line));
        let why = match mutant.outcome {
            Outcome::Survived => "no test fails on it",
            Outcome::Unreached => "no test reaches it",
            Outcome::Undecided => {
                found.push((
                    mutant.file.clone(),
                    mutant.line,
                    "MU009",
                    format!(
                        "the mutant `{}` is undecided: the machine, not the mutant, stopped its test twice",
                        mutant.name
                    ),
                ));
                continue;
            }
            _ => continue,
        };
        if !excused && chased(&mutant.file) {
            verdict.unexcused += 1;
            found.push((
                mutant.file.clone(),
                mutant.line,
                "MU001",
                format!("the mutant `{}` survived: {why}", mutant.name),
            ));
        }
    }
    if full {
        for (genre, (generated, unviable, file)) in genres {
            if unviable * 100 > generated * UNVIABLE_LIMIT {
                found.push((
                    file.to_string(),
                    1,
                    "MU004",
                    format!(
                        "{unviable} of the {generated} mutants of the genre `{genre}` do not build: more than {UNVIABLE_LIMIT} %"
                    ),
                ));
            }
        }
    }
    found.sort();
    verdict.findings = found
        .into_iter()
        .map(|(file, line, code, text)| Finding {
            code,
            location: format!("{file}:{line}"),
            text,
        })
        .collect();
    verdict
}

impl Verdict {
    /// The lines of the report for a person.
    pub fn lines(&self) -> Vec<String> {
        let numbers = |counts: &Counts, survived: String| {
            format!(
                "generated {}, unviable {} (searched {}, site {}), killed {}, survived {survived}, unreached {} (cfg {}), timed out {}, undecided {}, re-run {}",
                counts.generated,
                counts.unviable,
                counts.searched,
                counts.site,
                counts.killed,
                counts.unreached,
                counts.cfg,
                counts.timed_out,
                counts.undecided,
                counts.rerun
            )
        };
        let mut lines: Vec<String> = self
            .rows
            .iter()
            .map(|((package, genre), counts)| {
                format!(
                    "mutants: {package} {genre}: {}",
                    numbers(counts, counts.survived.to_string())
                )
            })
            .collect();
        let survived = format!(
            "{} ({} without a reason)",
            self.total.survived, self.unexcused
        );
        lines.push(format!(
            "mutants: total: {}",
            numbers(&self.total, survived)
        ));
        lines.push(format!("mutants: reasons: {}", self.reasons));
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tested(file: &str, line: usize, genre: &str, outcome: Outcome) -> Tested {
        Tested {
            name: format!("{file}:{line}:7: {genre}: change"),
            package: file.split('/').next().unwrap().to_string(),
            file: file.to_string(),
            line,
            genre: genre.to_string(),
            cfg: false,
            rerun: false,
            outcome,
        }
    }

    fn facts(excuses: &[(usize, usize)]) -> FileFacts {
        FileFacts {
            excuses: Ok(excuses
                .iter()
                .map(|(comment, target)| Excuse {
                    comment: *comment,
                    target: *target,
                    reach: false,
                })
                .collect()),
            changed: None,
            logic_changed: None,
        }
    }

    fn files(list: &[(&str, FileFacts)]) -> BTreeMap<String, FileFacts> {
        list.iter()
            .map(|(path, facts)| (path.to_string(), facts.clone()))
            .collect()
    }

    fn shown(verdict: &Verdict) -> Vec<String> {
        verdict.findings.iter().map(Finding::to_string).collect()
    }

    use Outcome::{Killed, Survived, TimedOut, Undecided, Unreached, Unviable};
    const TEXT: Outcome = Unviable(Removal::Text);

    // spec: rules:must-fail:5
    // CLAUDE.md, "Tests must be able to fail": "A surviving mutant in new
    // or changed code means a test is missing". Phase plan E0, 4.9:
    // "`MU001` naming the mutant"; 6.10: "Report per crate and genre:
    // generated, unviable (of which `searched`), killed, survived, timed
    // out, re-run, and now also `unreached` (survived without a run
    // because no test reaches it; part of survived) and `cfg` (unreached
    // mutants in code under a `cfg` predicate)"; "Those removed at site
    // level are counted `site` in the report, next to `searched`".
    #[test]
    fn a_survivor_is_mu001_and_the_report_counts_per_crate_and_genre() {
        let mut cfg = tested("b/src/lib.rs", 8, "binary", Unreached);
        cfg.cfg = true;
        let mut rerun = tested("b/src/lib.rs", 3, "value", Killed);
        rerun.rerun = true;
        let run = [
            tested("b/src/lib.rs", 6, "binary", Survived),
            tested("b/src/lib.rs", 7, "binary", Unreached),
            cfg,
            rerun,
            tested("b/src/lib.rs", 4, "value", TEXT),
            tested("b/src/lib.rs", 4, "value", Unviable(Removal::Search)),
            tested("b/src/lib.rs", 4, "value", Unviable(Removal::Site)),
            tested("b/src/lib.rs", 5, "value", TimedOut),
            tested("a/src/lib.rs", 1, "literal", Survived),
            tested("a/src/lib.rs", 1, "literal", Killed),
        ];
        let known = files(&[("a/src/lib.rs", facts(&[])), ("b/src/lib.rs", facts(&[]))]);
        let verdict = judge(&run, &known, false);
        assert_eq!(
            shown(&verdict),
            [
                "MU001 a/src/lib.rs:1: the mutant `a/src/lib.rs:1:7: literal: change` survived: no test fails on it",
                "MU001 b/src/lib.rs:6: the mutant `b/src/lib.rs:6:7: binary: change` survived: no test fails on it",
                "MU001 b/src/lib.rs:7: the mutant `b/src/lib.rs:7:7: binary: change` survived: no test reaches it",
                "MU001 b/src/lib.rs:8: the mutant `b/src/lib.rs:8:7: binary: change` survived: no test reaches it",
            ]
        );
        let zero = "undecided 0, re-run 0";
        assert_eq!(
            verdict.lines(),
            [
                format!(
                    "mutants: a literal: generated 2, unviable 0 (searched 0, site 0), killed 1, survived 1, unreached 0 (cfg 0), timed out 0, {zero}"
                ),
                format!(
                    "mutants: b binary: generated 3, unviable 0 (searched 0, site 0), killed 0, survived 3, unreached 2 (cfg 1), timed out 0, {zero}"
                ),
                "mutants: b value: generated 5, unviable 3 (searched 1, site 1), killed 1, survived 0, unreached 0 (cfg 0), timed out 1, undecided 0, re-run 1".to_string(),
                "mutants: total: generated 10, unviable 3 (searched 1, site 1), killed 2, survived 4 (4 without a reason), unreached 2 (cfg 1), timed out 1, undecided 0, re-run 1".to_string(),
                "mutants: reasons: 0".to_string(),
            ]
        );
        assert_eq!((verdict.unexcused, verdict.reasons), (4, 0));
    }

    // spec: rules:must-fail:11
    // CLAUDE.md, "Tests must be able to fail": "In `tools/`, survivors are
    // counted, not chased." (decision U37-E1 of 2026-12-16): no `MU001` for
    // a survivor without a reason there, and no `MU006` for a stale
    // comment; they still count as survived.
    #[test]
    fn survivors_and_stale_comments_in_tools_raise_no_finding() {
        let run = [
            tested("tools/t/src/lib.rs", 3, "literal", Survived),
            tested("tools/t/src/lib.rs", 5, "literal", Killed),
            tested("crates/c/src/lib.rs", 3, "literal", Survived),
        ];
        let known = files(&[
            ("tools/t/src/lib.rs", facts(&[(4, 5)])),
            ("crates/c/src/lib.rs", facts(&[])),
        ]);
        let verdict = judge(&run, &known, false);
        assert_eq!(
            shown(&verdict),
            [
                "MU001 crates/c/src/lib.rs:3: the mutant `crates/c/src/lib.rs:3:7: literal: change` survived: no test fails on it"
            ]
        );
        assert_eq!((verdict.unexcused, verdict.total.survived), (1, 2));
    }

    // spec: none - phase plan E0, 6.10, "Mutant runs": "A second
    // *environment* does not stop the run: the mutant is reported as
    // `undecided` by name, the run completes, and the gate fails with
    // `MU009` naming it."
    #[test]
    fn an_undecided_mutant_is_mu009_and_counted() {
        let run = [
            tested("a/src/lib.rs", 4, "delete", Undecided),
            tested("a/src/lib.rs", 2, "delete", Killed),
        ];
        let verdict = judge(&run, &files(&[("a/src/lib.rs", facts(&[]))]), false);
        assert_eq!(
            shown(&verdict),
            [
                "MU009 a/src/lib.rs:4: the mutant `a/src/lib.rs:4:7: delete: change` is undecided: the machine, not the mutant, stopped its test twice"
            ]
        );
        assert_eq!(verdict.total.undecided, 1);
        assert_eq!(verdict.total.generated, 2);
    }

    // spec: rules:must-fail:6
    // CLAUDE.md, "Tests must be able to fail": "add it, or record next to
    // the code why the mutant is equivalent". Phase plan E0, 6.10:
    // "`// mutant-equivalent: <why>` next to the code ... The count is
    // printed". A mutant no test reaches survives too, and the comment
    // accepts it as it accepts one that ran.
    #[test]
    fn a_survivor_with_an_equivalence_comment_is_no_finding_and_is_counted() {
        let run = [
            tested("a/src/lib.rs", 6, "binary", Survived),
            tested("a/src/lib.rs", 6, "literal", Survived),
            tested("a/src/lib.rs", 9, "literal", Unreached),
            tested("a/src/lib.rs", 12, "literal", Survived),
        ];
        let known = files(&[("a/src/lib.rs", facts(&[(5, 6), (9, 9)]))]);
        let verdict = judge(&run, &known, true);
        assert_eq!(
            shown(&verdict),
            [
                "MU001 a/src/lib.rs:12: the mutant `a/src/lib.rs:12:7: literal: change` survived: no test fails on it"
            ]
        );
        assert_eq!((verdict.unexcused, verdict.reasons), (1, 2));
        assert_eq!(
            verdict.lines().get(2..),
            Some(
                &[
                    "mutants: total: generated 4, unviable 0 (searched 0, site 0), killed 0, survived 4 (1 without a reason), unreached 1 (cfg 0), timed out 0, undecided 0, re-run 0"
                        .to_string(),
                    "mutants: reasons: 2".to_string()
                ][..]
            )
        );
    }

    // spec: none - phase plan E0, 6.10: "a comment on a line that no longer
    // yields that mutant is an error"; the code `MU006` is this step's
    // (row A16). A comment without a reason is the same error. In
    // `--changed` only the comments of lines in the diff are judged: the
    // others' mutants were not run.
    #[test]
    fn a_stale_or_empty_equivalence_comment_is_mu006() {
        let run = [
            tested("a/src/lib.rs", 6, "literal", Killed),
            tested("a/src/lib.rs", 7, "value", TEXT),
        ];
        let stale = "the equivalence comment is stale: no mutant survives on line";
        let known = files(&[("a/src/lib.rs", facts(&[(5, 6), (7, 7), (20, 21)]))]);
        // Not `full`: the one unviable `value` mutant would raise `MU004`.
        assert_eq!(
            shown(&judge(&run, &known, false)),
            [
                format!("MU006 a/src/lib.rs:5: {stale} 6"),
                format!("MU006 a/src/lib.rs:7: {stale} 7"),
                format!("MU006 a/src/lib.rs:20: {stale} 21"),
            ]
        );
        let mut part = facts(&[(5, 6), (7, 7), (20, 21)]);
        part.changed = Some(BTreeSet::from([6, 20]));
        assert_eq!(
            shown(&judge(&run, &files(&[("a/src/lib.rs", part)]), false)),
            [format!("MU006 a/src/lib.rs:5: {stale} 6")]
        );
        let mut empty = facts(&[]);
        empty.excuses = Err((2, "the equivalence comment gives no reason".to_string()));
        assert_eq!(
            shown(&judge(&[], &files(&[("a/src/lib.rs", empty)]), true)),
            ["MU006 a/src/lib.rs:2: the equivalence comment gives no reason"]
        );
    }

    // spec: none - phase plan E0, 6.10, "Equivalence comments", as changed
    // in step A20: whether a mutant times out or is undecided depends on the
    // machine and its load, not on the tree, so such an outcome keeps the
    // comment on its line, as a survivor does; else a comment on a mutant
    // that survives in one run and times out in the next would be stale in
    // every second run. A killed or unviable mutant does not keep it.
    #[test]
    fn a_comment_on_a_mutant_that_timed_out_or_is_undecided_is_not_stale() {
        let run = [
            tested("a/src/lib.rs", 4, "value", TimedOut),
            tested("a/src/lib.rs", 6, "value", Undecided),
            tested("a/src/lib.rs", 8, "value", Killed),
            tested("a/src/lib.rs", 10, "value", TEXT),
        ];
        let known = files(&[("a/src/lib.rs", facts(&[(3, 4), (5, 6), (7, 8), (9, 10)]))]);
        let verdict = judge(&run, &known, false);
        let stale = "the equivalence comment is stale: no mutant survives on line";
        assert_eq!(
            shown(&verdict),
            [
                "MU009 a/src/lib.rs:6: the mutant `a/src/lib.rs:6:7: value: change` is undecided: the machine, not the mutant, stopped its test twice".to_string(),
                format!("MU006 a/src/lib.rs:7: {stale} 8"),
                format!("MU006 a/src/lib.rs:9: {stale} 10"),
            ]
        );
        assert_eq!((verdict.unexcused, verdict.reasons), (0, 2));
    }

    // spec: none - phase plan E0, 6.10, "Equivalence comments", as changed
    // by U29-E1 (docs/deviations.md): whether a mutant falls within the cost
    // cap depends on the recorded costs, which change with every refresh, so
    // a killed mutant keeps an out-of-reach comment on its line. A line
    // without a mutant does not, and a killed mutant keeps no other comment.
    #[test]
    fn a_killed_mutant_keeps_an_out_of_reach_comment() {
        let run = [
            tested("a/src/lib.rs", 4, "value", Killed),
            tested("a/src/lib.rs", 6, "value", Killed),
        ];
        let mut known = facts(&[(3, 4), (5, 6), (7, 8)]);
        if let Ok(excuses) = &mut known.excuses {
            for excuse in excuses.iter_mut().filter(|excuse| excuse.comment != 5) {
                excuse.reach = true;
            }
        }
        let verdict = judge(&run, &files(&[("a/src/lib.rs", known)]), false);
        let stale = "the equivalence comment is stale: no mutant survives on line";
        assert_eq!(
            shown(&verdict),
            [
                format!("MU006 a/src/lib.rs:5: {stale} 6"),
                format!("MU006 a/src/lib.rs:7: {stale} 8"),
            ]
        );
        assert_eq!(verdict.reasons, 1);
    }

    // spec: none - a comment that is new in the diff speaks of code that
    // may be old; its line is then mutated too, or the comment could not be
    // judged (this step's choice, row A16).
    #[test]
    fn a_changed_equivalence_comment_brings_its_line_into_the_diff() {
        let excuses = [
            Excuse {
                comment: 5,
                target: 6,
                reach: false,
            },
            Excuse {
                comment: 9,
                target: 9,
                reach: false,
            },
            Excuse {
                comment: 20,
                target: 21,
                reach: false,
            },
        ];
        let mut changed = BTreeSet::from([5, 30]);
        widen(&mut changed, &excuses);
        assert_eq!(changed, BTreeSet::from([5, 6, 30]));
    }

    // spec: none - phase plan E0, 6.10, "No silent pass": "zero mutants
    // generated while a logic file is in the diff is `MU002`".
    #[test]
    fn a_changed_logic_file_without_a_mutant_is_mu002() {
        let mut silent = facts(&[]);
        silent.changed = Some(BTreeSet::from([4, 5]));
        silent.logic_changed = Some(4);
        let known = files(&[("a/src/never.rs", silent)]);
        assert_eq!(
            shown(&judge(&[], &known, false)),
            ["MU002 a/src/never.rs:4: logic changed here and no mutant was generated for the file"]
        );
        for outcome in [Killed, TEXT, TimedOut, Unreached, Undecided] {
            let run = [tested("a/src/never.rs", 5, "value", outcome)];
            assert!(
                !shown(&judge(&run, &known, false))
                    .iter()
                    .any(|finding| finding.starts_with("MU002")),
                "{outcome:?}"
            );
        }
        let other = [tested("a/src/lib.rs", 5, "value", Killed)];
        assert_eq!(shown(&judge(&other, &known, false)).len(), 1);
    }

    // spec: none - phase plan E0, 6.10: "`MU004` (more than 40 % unviable)
    // is raised per genre in `--full`, since there is now one generator";
    // at the genre's first file, line 1. 2 of 5 is 40 %, 3 of 5 is 60 %,
    // 5 of 12 is 41.7 %; every kind of removal counts.
    #[test]
    fn a_genre_that_mostly_does_not_build_is_mu004() {
        let genre = |genre: &str, unviable: usize, killed: usize| -> Vec<Tested> {
            let hows = [Removal::Text, Removal::Search, Removal::Site];
            (0..unviable)
                .map(|n| {
                    let how = hows.get(n % 3).copied().unwrap_or(Removal::Text);
                    tested("b/src/z.rs", n + 1, genre, Unviable(how))
                })
                .chain((0..killed).map(|n| tested("a/src/lib.rs", n + 1, genre, Killed)))
                .collect()
        };
        let known = files(&[("a/src/lib.rs", facts(&[])), ("b/src/z.rs", facts(&[]))]);
        let mu004 = |unviable: usize, all: usize, genre: &str| {
            format!(
                "MU004 a/src/lib.rs:1: {unviable} of the {all} mutants of the genre `{genre}` do not build: more than 40 %"
            )
        };
        assert_eq!(
            shown(&judge(&genre("literal", 3, 2), &known, true)),
            [mu004(3, 5, "literal")]
        );
        assert_eq!(
            shown(&judge(&genre("delete", 5, 7), &known, true)),
            [mu004(5, 12, "delete")]
        );
        assert_eq!(
            shown(&judge(&genre("literal", 2, 3), &known, true)),
            Vec::<String>::new()
        );
        assert_eq!(
            shown(&judge(&genre("literal", 3, 2), &known, false)),
            Vec::<String>::new()
        );
        // Per genre, across crates: the genres are judged apart.
        let mut two = genre("literal", 3, 2);
        two.extend(genre("binary", 0, 10));
        assert_eq!(shown(&judge(&two, &known, true)), [mu004(3, 5, "literal")]);
        // The first file of the genre, wherever its unviable ones lie.
        let only_b = genre("arm", 3, 0);
        assert_eq!(
            shown(&judge(&only_b, &known, true)),
            [
                "MU004 b/src/z.rs:1: 3 of the 3 mutants of the genre `arm` do not build: more than 40 %"
            ]
        );
        // The limit is 40 in 100, not 40 in 99: 100 of 250 is 40 %, and
        // 101 of 250 is 40.4 %.
        assert_eq!(
            shown(&judge(&genre("literal", 100, 150), &known, true)),
            Vec::<String>::new()
        );
        assert_eq!(
            shown(&judge(&genre("literal", 101, 149), &known, true)),
            [mu004(101, 250, "literal")]
        );
    }

    // spec: rules:must-fail:6
    // CLAUDE.md, "Tests must be able to fail": "record next to the code why
    // the mutant is equivalent". Next to the code is in the same file: a
    // survivor on the same line of another file, or on another line of
    // the same file, is not accepted by the comment, which is then stale
    // (`MU006`, phase plan E0, 2.1).
    #[test]
    fn an_equivalence_comment_accepts_survivors_of_its_own_file_and_line_only() {
        let run = [tested("a/src/lib.rs", 3, "literal", Survived)];
        let known = files(&[
            ("a/src/lib.rs", facts(&[(8, 9)])),
            ("b/src/lib.rs", facts(&[(2, 3)])),
        ]);
        let verdict = judge(&run, &known, true);
        assert_eq!(
            shown(&verdict),
            [
                "MU001 a/src/lib.rs:3: the mutant `a/src/lib.rs:3:7: literal: change` survived: no test fails on it",
                "MU006 a/src/lib.rs:8: the equivalence comment is stale: no mutant survives on line 9",
                "MU006 b/src/lib.rs:2: the equivalence comment is stale: no mutant survives on line 3",
            ]
        );
        assert_eq!((verdict.unexcused, verdict.reasons), (1, 0));
    }
}
