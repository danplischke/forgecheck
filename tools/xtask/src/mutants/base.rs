//! The revision `mutants --changed` compares with, and the file that
//! records it. Phase plan E0, 6.10, "What is mutated per commit", and
//! `MU005` in 2.1. Nothing here runs a program.

use crate::error::Finding;
use crate::gate::ReportFacts;
use testkit::json::{self, Document, Value};

/// The file `mutants --record` writes: the last revision at which a run
/// was clean. Under `target/`, because no tool writes a tracked file.
pub const CLEAN_FILE: &str = "target/gate/mutants-clean.json";

/// What `MU005` tells the reader to do.
pub const REMEDY: &str = "run `cargo xtask mutants --full`, then `cargo xtask mutants --record`";

/// The text of [`CLEAN_FILE`] for the revision `head`.
pub fn clean_text(head: &str) -> String {
    format!("{{\"head\": \"{head}\"}}\n")
}

/// Whether `text` is a full commit id: 40 hexadecimal digits in lower
/// case. Nothing else is handed to git as a revision.
pub fn is_commit_id(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The member `head` of the text of [`CLEAN_FILE`], when it is a commit id.
fn recorded(text: &[u8]) -> Option<String> {
    let document = Document::strict(json::parse(text).ok()?).ok()?;
    match document.get("head")?.value() {
        Value::String(head) if is_commit_id(head) => Some(head.to_string()),
        _ => None,
    }
}

/// The revision to compare with. `clean` is the content of [`CLEAN_FILE`]
/// and `nightly` that of the nightly report, each `None` when the file is
/// absent; `ancestor` says whether a revision is an ancestor of `HEAD`.
///
/// # Errors
///
/// `MU005` when there is no such revision. A file that is present and
/// unusable is not passed over for the other.
pub fn base(
    clean: Option<&[u8]>,
    nightly: Option<&[u8]>,
    ancestor: &mut dyn FnMut(&str) -> bool,
) -> Result<String, Finding> {
    let why = match (clean, nightly) {
        (Some(clean), _) => match recorded(clean) {
            Some(head) if ancestor(&head) => return Ok(head),
            Some(_) => format!("the revision of {CLEAN_FILE} is not an ancestor of HEAD"),
            None => format!("{CLEAN_FILE} names no revision"),
        },
        (None, nightly) => {
            let report = match nightly.map(ReportFacts::parse) {
                None => "so is the nightly report",
                Some(Err(_)) => "the nightly report cannot be read",
                Some(Ok(facts)) if !facts.pass => "the nightly report did not pass",
                Some(Ok(facts)) if !is_commit_id(&facts.head) => {
                    "the nightly report names no revision"
                }
                Some(Ok(facts)) if ancestor(&facts.head) => return Ok(facts.head),
                Some(Ok(_)) => "the revision of the nightly report is not an ancestor of HEAD",
            };
            format!("no base revision: {CLEAN_FILE} is absent and {report}")
        }
    };
    Err(Finding {
        code: "MU005",
        location: format!("{CLEAN_FILE}:1"),
        text: format!("{why}; {REMEDY}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0123456789abcdef0123456789abcdef01234567";
    const B: &str = "89abcdef0123456789abcdef0123456789abcdef";

    fn nightly(head: &str, result: &str) -> String {
        format!("{{\"head\": \"{head}\", \"tree_hash\": \"t\", \"result\": \"{result}\"}}")
    }

    fn found(
        clean: Option<&str>,
        report: Option<&str>,
        ancestors: &[&str],
    ) -> Result<String, String> {
        let mut asked = Vec::new();
        let result = base(
            clean.map(str::as_bytes),
            report.map(str::as_bytes),
            &mut |head| {
                asked.push(head.to_string());
                ancestors.contains(&head)
            },
        );
        // Only a full commit id is ever handed to git.
        assert!(asked.iter().all(|head| head == A || head == B), "{asked:?}");
        result.map_err(|finding| {
            assert_eq!(finding.code, "MU005");
            assert_eq!(finding.location, "target/gate/mutants-clean.json:1");
            let (why, remedy) = finding.text.split_once("; ").unwrap();
            assert_eq!(
                remedy,
                "run `cargo xtask mutants --full`, then `cargo xtask mutants --record`"
            );
            why.to_string()
        })
    }

    // spec: none - phase plan E0, 6.10: the base is "the `head` in
    // `target/gate/mutants-clean.json` ..., or, when that file is absent,
    // the `head` of the last passing nightly report".
    #[test]
    fn the_base_is_the_recorded_revision_or_else_that_of_the_nightly_report() {
        let clean = clean_text(A);
        assert_eq!(clean, format!("{{\"head\": \"{A}\"}}\n"));
        assert_eq!(found(Some(&clean), None, &[A]), Ok(A.to_string()));
        assert_eq!(
            found(Some(&clean), Some(&nightly(B, "pass")), &[A, B]),
            Ok(A.to_string())
        );
        assert_eq!(
            found(None, Some(&nightly(B, "pass")), &[B]),
            Ok(B.to_string())
        );
    }

    // spec: none - phase plan E0, 2.1, `MU005`: "no diff base: neither
    // `target/gate/mutants-clean.json` nor a passing nightly report whose
    // `head` is an ancestor of `HEAD`. Exit 1, and the message names the
    // remedy"; 6.10: "it never falls back to an empty diff". A recorded
    // file that is unusable is not passed over for the nightly report (the
    // stricter reading, row A16).
    #[test]
    fn without_a_base_the_finding_is_mu005_and_names_the_remedy() {
        let pass = nightly(B, "pass");
        for (clean, report, ancestors, why) in [
            (
                None,
                None,
                &[][..],
                "no base revision: target/gate/mutants-clean.json is absent and so is the nightly report",
            ),
            (
                None,
                Some(nightly(B, "fail")),
                &[B][..],
                "no base revision: target/gate/mutants-clean.json is absent and the nightly report did not pass",
            ),
            (
                None,
                Some(pass.clone()),
                &[A][..],
                "no base revision: target/gate/mutants-clean.json is absent and the revision of the nightly report is not an ancestor of HEAD",
            ),
            (
                None,
                Some("{".to_string()),
                &[B][..],
                "no base revision: target/gate/mutants-clean.json is absent and the nightly report cannot be read",
            ),
            (
                None,
                Some(nightly("--all", "pass")),
                &[B][..],
                "no base revision: target/gate/mutants-clean.json is absent and the nightly report names no revision",
            ),
            (
                Some(clean_text(A)),
                Some(pass.clone()),
                &[B][..],
                "the revision of target/gate/mutants-clean.json is not an ancestor of HEAD",
            ),
            (
                Some("{}".to_string()),
                Some(pass.clone()),
                &[A, B][..],
                "target/gate/mutants-clean.json names no revision",
            ),
            (
                Some(String::new()),
                Some(pass.clone()),
                &[A, B][..],
                "target/gate/mutants-clean.json names no revision",
            ),
            (
                Some("{\"head\": \"HEAD\"}".to_string()),
                Some(pass.clone()),
                &[A, B][..],
                "target/gate/mutants-clean.json names no revision",
            ),
            (
                Some(format!("{{\"head\": \"{}\"}}", A.to_uppercase())),
                None,
                &[A][..],
                "target/gate/mutants-clean.json names no revision",
            ),
            (
                Some(format!("{{\"head\": \"{A}0\"}}")),
                None,
                &[A][..],
                "target/gate/mutants-clean.json names no revision",
            ),
        ] {
            assert_eq!(
                found(clean.as_deref(), report.as_deref(), ancestors),
                Err(why.to_string())
            );
        }
    }
}
