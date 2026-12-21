//! The check `NT001` (phase plan E0, 2.1): at most 25 commits since the
//! last passing nightly run on this machine, read from the nightly gate
//! report of the host. Counted in commits; no clock is read.

use crate::error::{Finding, XtaskError};
use crate::gate::ReportFacts;
use crate::repo::git;
use std::path::Path;

/// The report `NT001` reads, relative to the root.
pub const REPORT: &str = "target/gate/aarch64-apple-darwin-nightly.json";
/// The number of commits that may follow the last passing nightly run.
pub const LIMIT: u64 = 25;

const CODE: &str = "NT001";

/// What the count of commits starts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Base {
    /// Case (a): the report passes and its head, held here, is an ancestor
    /// of `HEAD`.
    Report(String),
    /// Case (b): no usable report, for the reason held here; every commit
    /// reachable from `HEAD` counts.
    Nothing(String),
}

/// The finding for `count` commits since `base`, when there are too many.
pub fn judge(base: &Base, count: u64) -> Option<Finding> {
    if count <= LIMIT {
        return None;
    }
    let remedy = format!("at most {LIMIT} are allowed; run `cargo xtask check --tier nightly`");
    let text = match base {
        Base::Report(head) => {
            format!("{count} commits since the last passing nightly run at {head}; {remedy}")
        }
        Base::Nothing(reason) => format!("{reason} and HEAD has {count} commits; {remedy}"),
    };
    Some(Finding {
        code: CODE,
        location: REPORT.to_string(),
        text,
    })
}

/// Whether `text` is a full commit id: 40 hexadecimal digits in lower case.
fn is_commit_id(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Where the count starts in the repository at `root`.
pub(crate) fn base(root: &Path) -> Result<Base, XtaskError> {
    let text = match std::fs::read(root.join(REPORT)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Base::Nothing("the file is absent".to_string()));
        }
        Err(error) => return Ok(Base::Nothing(format!("it cannot be read ({error})"))),
    };
    let facts = match ReportFacts::parse(&text) {
        Ok(facts) => facts,
        Err(error) => return Ok(Base::Nothing(format!("it cannot be read ({error})"))),
    };
    if !facts.pass {
        return Ok(Base::Nothing("its result is fail".to_string()));
    }
    if !is_commit_id(&facts.head) {
        return Ok(Base::Nothing(format!(
            "its head {:?} is not a commit id",
            facts.head
        )));
    }
    let ancestor = git(root, &["merge-base", "--is-ancestor", &facts.head, "HEAD"])?;
    // 0: an ancestor. 1: not one. Anything else: git does not know the
    // commit (another clone, rewritten history), which is case (b) too.
    if ancestor.status.code() == Some(0) {
        Ok(Base::Report(facts.head))
    } else {
        Ok(Base::Nothing(format!(
            "its head {} is not an ancestor of HEAD",
            facts.head
        )))
    }
}

/// The findings of `NT001` for the repository at `root`.
pub fn findings(root: &Path) -> Result<Vec<Finding>, XtaskError> {
    let base = base(root)?;
    let range = match &base {
        Base::Report(head) => format!("{head}..HEAD"),
        Base::Nothing(_) => "HEAD".to_string(),
    };
    let printed = crate::repo::git_text(root, &["rev-list", "--count", &range])?;
    let count: u64 = printed.trim().parse().map_err(|_| {
        XtaskError::Environment(format!("git rev-list --count {range}: printed {printed:?}"))
    })?;
    Ok(judge(&base, count).into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: plan:intro:3
    // docs/plan.md, intro (L10): "hand before each phase report and at
    // least every 25 commits (the commit tier checks this ...)". Phase plan
    // E0, 2.1, NT001: "more than 25 commits since the last passing nightly
    // run"; 25 pass, 26 fail, in case (a) and in case (b).
    #[test]
    fn twenty_five_commits_pass_and_twenty_six_are_nt001() {
        let head = "ab".repeat(20);
        let report = Base::Report(head.clone());
        let nothing = Base::Nothing("the file is absent".to_string());
        for base in [&report, &nothing] {
            assert_eq!(judge(base, 0), None);
            assert_eq!(judge(base, 25), None);
            assert!(judge(base, 26).is_some());
            assert!(judge(base, u64::MAX).is_some());
        }
        assert_eq!(
            judge(&report, 26).map(|f| f.to_string()),
            Some(format!(
                "NT001 target/gate/aarch64-apple-darwin-nightly.json: 26 commits since the last passing nightly run at {head}; at most 25 are allowed; run `cargo xtask check --tier nightly`"
            ))
        );
        assert_eq!(
            judge(&nothing, 27).map(|f| f.to_string()),
            Some(
                "NT001 target/gate/aarch64-apple-darwin-nightly.json: the file is absent and HEAD has 27 commits; at most 25 are allowed; run `cargo xtask check --tier nightly`"
                    .to_string()
            )
        );
    }

    // spec: none - the head of a report is data from a file; only a full
    // commit id is handed to git, so no text of a report can be read as an
    // option.
    #[test]
    fn only_forty_lower_case_hex_digits_are_a_commit_id() {
        assert!(is_commit_id(&"0f".repeat(20)));
        assert!(!is_commit_id(&"0F".repeat(20)));
        assert!(!is_commit_id(&"0".repeat(39)));
        assert!(!is_commit_id(&"0".repeat(41)));
        assert!(!is_commit_id("--all"));
        assert!(!is_commit_id(&format!("-{}", "0".repeat(39))));
    }

    /// Runs git in the fixture repository at `root`, free of the user's
    /// configuration, and gives what it printed.
    ///
    /// Only on macOS: the Linux container has no `git` (linux.rs); git
    /// runs on the host.
    #[cfg(target_os = "macos")]
    fn fixture_git(root: &Path, arguments: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(arguments)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(output.status.success(), "git {arguments:?}");
        String::from_utf8(output.stdout).unwrap_or_else(|e| panic!("{e}"))
    }

    // spec: plan:intro:3
    // Phase plan E0, 2.1, NT001: the commits are counted since the head of
    // a passing report that is an ancestor of HEAD (case (a)), else every
    // commit reachable from HEAD (case (b)); a report that is absent and
    // one that cannot be read are told apart.
    #[test]
    #[cfg(target_os = "macos")]
    fn the_count_starts_at_a_passing_report_or_at_the_first_commit() {
        let root = std::env::temp_dir().join(format!("xtask-nightly-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
        fixture_git(&root, &["init", "--quiet"]);
        for _ in 0..26 {
            fixture_git(&root, &["commit", "--quiet", "--allow-empty", "-m", "c"]);
        }
        assert_eq!(
            base(&root).unwrap_or_else(|e| panic!("{e}")),
            Base::Nothing("the file is absent".to_string())
        );
        let texts: Vec<String> = findings(&root)
            .unwrap_or_else(|e| panic!("{e}"))
            .iter()
            .map(|f| f.text.clone())
            .collect();
        assert_eq!(
            texts,
            [
                "the file is absent and HEAD has 26 commits; at most 25 are allowed; \
              run `cargo xtask check --tier nightly`"
            ]
        );
        let report = root.join(REPORT);
        std::fs::create_dir_all(&report).unwrap_or_else(|e| panic!("{e}"));
        match base(&root).unwrap_or_else(|e| panic!("{e}")) {
            Base::Nothing(reason) => assert!(reason.starts_with("it cannot be read ("), "{reason}"),
            other => panic!("{other:?}"),
        }
        std::fs::remove_dir(&report).unwrap_or_else(|e| panic!("{e}"));
        let first = fixture_git(&root, &["rev-list", "--max-parents=0", "HEAD"]);
        let first = first.trim();
        std::fs::write(
            &report,
            format!(r#"{{"head":"{first}","tree_hash":"x","result":"pass"}}"#),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            base(&root).unwrap_or_else(|e| panic!("{e}")),
            Base::Report(first.to_string())
        );
        assert_eq!(
            findings(&root).unwrap_or_else(|e| panic!("{e}")),
            Vec::new()
        );
        std::fs::remove_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
    }
}
