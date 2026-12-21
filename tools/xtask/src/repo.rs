//! The repository check `GT001` (phase plan E0, 2.1): the remotes are the
//! listed ones, the forbidden paths are ignored and not tracked, and the
//! exclusion list of the tree hash is `.gitignore` plus the report files.

use crate::error::{Finding, XtaskError};
use std::path::Path;
use std::process::{Command, Output};

pub use crate::tree::EXCLUDE_FILE;
/// The list of the remotes that may be configured, relative to the root.
pub const REMOTES_FILE: &str = "tools/xtask/remotes.txt";
/// The one line the exclusion list holds beyond those of `.gitignore`: a
/// phase report cites the tree hash and so cannot be part of it.
pub const REPORT_PATTERN: &str = "docs/phases/*-report.md";
/// The paths that are never committed (CLAUDE.md, "Git").
pub const FORBIDDEN: [&str; 4] = [
    "mupdf-1.28.7-source/",
    "pdfium-upstream/",
    "pdfium-github-mirror/",
    "target/",
];

const CODE: &str = "GT001";

/// What git says about one forbidden path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathFacts {
    /// The path, as in [`FORBIDDEN`].
    pub path: String,
    /// Whether the index holds a file below it.
    pub tracked: bool,
    /// Whether the ignore rules cover it.
    pub ignored: bool,
}

/// Everything `GT001` judges, gathered before it judges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoFacts {
    /// What `git remote` printed.
    pub remotes: String,
    /// The text of `tools/xtask/remotes.txt`.
    pub allowed_remotes: String,
    /// The text of `.gitignore`.
    pub gitignore: String,
    /// The text of `tools/xtask/tree-exclude.txt`.
    pub exclude: String,
    /// One entry per forbidden path.
    pub paths: Vec<PathFacts>,
}

/// The lines of a list file that say something: not empty, not a comment.
fn list_lines(text: &str) -> Vec<(usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.trim_end()))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
        .collect()
}

fn finding(location: String, text: String) -> Finding {
    Finding {
        code: CODE,
        location,
        text,
    }
}

/// The findings of `GT001` over facts already gathered.
pub fn check(facts: &RepoFacts) -> Vec<Finding> {
    let mut findings = Vec::new();
    let configured: Vec<&str> = facts.remotes.lines().map(str::trim).collect();
    let allowed = list_lines(&facts.allowed_remotes);
    for remote in configured.iter().filter(|remote| !remote.is_empty()) {
        if !allowed.iter().any(|(_, name)| name == remote) {
            findings.push(finding(
                REMOTES_FILE.to_string(),
                format!("the remote {remote:?} is configured and not listed"),
            ));
        }
    }
    for (line, name) in &allowed {
        if !configured.contains(name) {
            findings.push(finding(
                format!("{REMOTES_FILE}:{line}"),
                format!("the listed remote {name:?} is not configured"),
            ));
        }
    }
    for path in FORBIDDEN {
        match facts.paths.iter().find(|facts| facts.path == path) {
            None => findings.push(finding(path.to_string(), "not checked".to_string())),
            Some(facts) => {
                if facts.tracked {
                    findings.push(finding(
                        path.to_string(),
                        "files below it are tracked".to_string(),
                    ));
                }
                if !facts.ignored {
                    findings.push(finding(
                        ".gitignore".to_string(),
                        format!("{path} is not ignored"),
                    ));
                }
            }
        }
    }
    let ignore = list_lines(&facts.gitignore);
    let exclude = list_lines(&facts.exclude);
    for (index, (line, text)) in exclude.iter().enumerate() {
        let earlier = exclude.iter().take(index).any(|(_, other)| other == text);
        if earlier {
            findings.push(finding(
                format!("{EXCLUDE_FILE}:{line}"),
                format!("the line {text:?} stands twice"),
            ));
        } else if *text != REPORT_PATTERN && !ignore.iter().any(|(_, other)| other == text) {
            findings.push(finding(
                format!("{EXCLUDE_FILE}:{line}"),
                format!("the line {text:?} is neither a line of .gitignore nor {REPORT_PATTERN}"),
            ));
        }
    }
    for (_, text) in &ignore {
        if !exclude.iter().any(|(_, other)| other == text) {
            findings.push(finding(
                EXCLUDE_FILE.to_string(),
                format!("the line {text:?} of .gitignore is missing"),
            ));
        }
    }
    if !exclude.iter().any(|(_, text)| *text == REPORT_PATTERN) {
        findings.push(finding(
            EXCLUDE_FILE.to_string(),
            format!("the line {REPORT_PATTERN:?} is missing"),
        ));
    }
    findings
}

/// Runs `git` in `root`. A machine without git is an environment error
/// that names the program.
pub(crate) fn git(root: &Path, arguments: &[&str]) -> Result<Output, XtaskError> {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(arguments)
        .output()
        .map_err(|error| {
            XtaskError::Environment(format!("the program `git` cannot be run: {error}"))
        })
}

/// The standard output of a git command that has to succeed.
pub(crate) fn git_text(root: &Path, arguments: &[&str]) -> Result<String, XtaskError> {
    let output = git(root, arguments)?;
    if !output.status.success() {
        return Err(XtaskError::Environment(format!(
            "git {}: {}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    String::from_utf8(output.stdout).map_err(|_| {
        XtaskError::Environment(format!(
            "git {}: printed text that is not UTF-8",
            arguments.join(" ")
        ))
    })
}

fn read(root: &Path, path: &str) -> Result<String, XtaskError> {
    std::fs::read_to_string(root.join(path))
        .map_err(|error| XtaskError::Environment(format!("{path}: {error}")))
}

/// Gathers the facts of the repository at `root`.
pub fn facts(root: &Path) -> Result<RepoFacts, XtaskError> {
    let mut paths = Vec::new();
    for path in FORBIDDEN {
        let tracked = !git_text(root, &["ls-files", "--", path])?.is_empty();
        let ignore = git(root, &["check-ignore", "-q", "--no-index", path])?;
        let ignored = match ignore.status.code() {
            Some(0) => true,
            Some(1) => false,
            _ => {
                return Err(XtaskError::Environment(format!(
                    "git check-ignore {path}: {}",
                    String::from_utf8_lossy(&ignore.stderr).trim()
                )));
            }
        };
        paths.push(PathFacts {
            path: path.to_string(),
            tracked,
            ignored,
        });
    }
    Ok(RepoFacts {
        remotes: git_text(root, &["remote"])?,
        allowed_remotes: read(root, REMOTES_FILE)?,
        gitignore: read(root, ".gitignore")?,
        exclude: read(root, EXCLUDE_FILE)?,
        paths,
    })
}

/// The findings of `GT001` for the repository at `root`.
pub fn findings(root: &Path) -> Result<Vec<Finding>, XtaskError> {
    Ok(check(&facts(root)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const IGNORE: &str =
        "mupdf-1.28.7-source/\n.DS_Store\ntarget/\npdfium-github-mirror/\npdfium-upstream/\n";

    fn clean() -> RepoFacts {
        RepoFacts {
            remotes: String::new(),
            allowed_remotes: String::new(),
            gitignore: IGNORE.to_string(),
            exclude: format!("{IGNORE}docs/phases/*-report.md\n"),
            paths: FORBIDDEN
                .iter()
                .map(|path| PathFacts {
                    path: (*path).to_string(),
                    tracked: false,
                    ignored: true,
                })
                .collect(),
        }
    }

    fn lines(findings: &[Finding]) -> Vec<String> {
        findings.iter().map(Finding::to_string).collect()
    }

    // spec: rules:git:1
    // CLAUDE.md, "Git": "Never commit `mupdf-1.28.7-source/`,
    // `pdfium-upstream/`, `pdfium-github-mirror/` or `target/`." These are
    // the four forbidden paths of GT001.
    #[test]
    fn forbidden_paths_are_the_four_of_the_rules() {
        assert_eq!(
            FORBIDDEN,
            [
                "mupdf-1.28.7-source/",
                "pdfium-upstream/",
                "pdfium-github-mirror/",
                "target/"
            ]
        );
    }

    // spec: rules:git:4 rules:never-broken:20 rules:never-broken:3 rules:git:1
    // CLAUDE.md, "Git": "The only remote is `origin`, ... Push only
    // when asked."; rule 10: "Keep the repository private."; rule
    // 5: "Both trees are git-ignored and stay that way."; "Never commit
    // `mupdf-1.28.7-source/` ...". Phase plan E0, 2.1, GT001. The accepting
    // case: no remote and an empty list, the four paths ignored and not
    // tracked, the exclusion list as the plan gives it. A listed remote
    // that is configured is accepted too.
    #[test]
    fn repository_as_the_rules_want_it_has_no_finding() {
        assert_eq!(check(&clean()), []);
        let listed = RepoFacts {
            remotes: "backup\norigin\n".to_string(),
            allowed_remotes: "origin\nbackup\n".to_string(),
            ..clean()
        };
        assert_eq!(check(&listed), []);
    }

    // spec: rules:git:4 rules:never-broken:20
    // CLAUDE.md, "Git": "The only remote is `origin`"; rule 10: "Keep the
    // repository private." GT001 rejects when "`git remote` prints anything
    // other than the lines of `tools/xtask/remotes.txt`": a remote that is
    // not listed, and a listed one that is not configured.
    #[test]
    fn remote_that_is_not_listed_is_gt001() {
        let added = RepoFacts {
            remotes: "origin\n".to_string(),
            ..clean()
        };
        assert_eq!(
            lines(&check(&added)),
            ["GT001 tools/xtask/remotes.txt: the remote \"origin\" is configured and not listed"]
        );
        let two = RepoFacts {
            remotes: "origin\nupstream\n".to_string(),
            allowed_remotes: "origin\n".to_string(),
            ..clean()
        };
        assert_eq!(
            lines(&check(&two)),
            ["GT001 tools/xtask/remotes.txt: the remote \"upstream\" is configured and not listed"]
        );
        let gone = RepoFacts {
            allowed_remotes: "mirror\norigin\n".to_string(),
            remotes: "mirror\n".to_string(),
            ..clean()
        };
        assert_eq!(
            lines(&check(&gone)),
            ["GT001 tools/xtask/remotes.txt:2: the listed remote \"origin\" is not configured"]
        );
    }

    // spec: rules:never-broken:3 rules:git:1
    // CLAUDE.md, rule 5: "Both trees are git-ignored and stay that way.";
    // "Git": "Never commit `mupdf-1.28.7-source/`, `pdfium-upstream/`,
    // `pdfium-github-mirror/` or `target/`." GT001 rejects when "one of the
    // four forbidden paths is tracked or not ignored"; each path in turn,
    // each way.
    #[test]
    fn forbidden_path_that_is_tracked_or_not_ignored_is_gt001() {
        for (index, path) in FORBIDDEN.iter().enumerate() {
            let mut tracked = clean();
            tracked.paths[index].tracked = true;
            assert_eq!(
                lines(&check(&tracked)),
                [format!("GT001 {path}: files below it are tracked")]
            );
            let mut open = clean();
            open.paths[index].ignored = false;
            assert_eq!(
                lines(&check(&open)),
                [format!("GT001 .gitignore: {path} is not ignored")]
            );
        }
        let mut both = clean();
        both.paths[3].tracked = true;
        both.paths[3].ignored = false;
        assert_eq!(check(&both).len(), 2);
        // A path nobody asked git about is not taken for clean.
        let mut fewer = clean();
        fewer.paths.remove(1);
        assert_eq!(
            lines(&check(&fewer)),
            ["GT001 pdfium-upstream/: not checked"]
        );
    }

    // spec: none - phase plan E0, 2.1 "Tree hash": "`repo` (GT001) fails
    // when a line of `.gitignore` is missing from it or it holds any other
    // line"; GT001: "`tools/xtask/tree-exclude.txt` differs from the lines
    // of `.gitignore` plus `docs/phases/*-report.md`".
    #[test]
    fn exclusion_list_that_differs_from_gitignore_plus_reports_is_gt001() {
        let with = |exclude: &str, gitignore: &str| RepoFacts {
            exclude: exclude.to_string(),
            gitignore: gitignore.to_string(),
            ..clean()
        };
        let full = format!("{IGNORE}docs/phases/*-report.md\n");
        // A line of .gitignore is missing.
        let missing = full.replace("target/\n", "");
        assert_eq!(
            lines(&check(&with(&missing, IGNORE))),
            ["GT001 tools/xtask/tree-exclude.txt: the line \"target/\" of .gitignore is missing"]
        );
        // The report line is missing.
        assert_eq!(
            lines(&check(&with(IGNORE, IGNORE))),
            ["GT001 tools/xtask/tree-exclude.txt: the line \"docs/phases/*-report.md\" is missing"]
        );
        // Another line.
        let more = format!("{full}specs/\n");
        assert_eq!(
            lines(&check(&with(&more, IGNORE))),
            [
                "GT001 tools/xtask/tree-exclude.txt:7: the line \"specs/\" is neither a line of .gitignore nor docs/phases/*-report.md"
            ]
        );
        // The same line twice.
        let twice = format!("{full}target/\n");
        assert_eq!(
            lines(&check(&with(&twice, IGNORE))),
            ["GT001 tools/xtask/tree-exclude.txt:7: the line \"target/\" stands twice"]
        );
        // A new line in .gitignore that the list does not follow.
        let grown = format!("{IGNORE}*.orig\n");
        assert_eq!(
            lines(&check(&with(&full, &grown))),
            ["GT001 tools/xtask/tree-exclude.txt: the line \"*.orig\" of .gitignore is missing"]
        );
        // Order is free: the listing is sorted by path whatever the order.
        let reordered = "docs/phases/*-report.md\ntarget/\n.DS_Store\nmupdf-1.28.7-source/\npdfium-upstream/\npdfium-github-mirror/\n";
        assert_eq!(check(&with(reordered, IGNORE)), []);
    }

    // spec: none - phase plan E0, 2.1: the comment lines and empty lines of a
    // list file say nothing; every other line counts, with its number.
    #[test]
    fn a_list_file_says_its_lines_that_are_no_comment() {
        assert_eq!(list_lines("a\n\n# c\nb  \n"), [(1, "a"), (4, "b")]);
    }

    /// Runs git in `root` with no configuration but the repository's own.
    ///
    /// Only on macOS: the Linux container has no `git` (linux.rs); git
    /// runs on the host.
    #[cfg(target_os = "macos")]
    fn fixture_git(root: &Path, arguments: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(arguments)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(status.success(), "git {arguments:?}");
    }

    // spec: rules:git:1
    // CLAUDE.md, "Git": "Never commit `mupdf-1.28.7-source/`,
    // `pdfium-upstream/`, `pdfium-github-mirror/` or `target/`." A path is
    // tracked when the index holds a file below it; `git_text` gives what
    // git printed, and a git command that fails is an environment error.
    #[test]
    #[cfg(target_os = "macos")]
    fn the_facts_say_which_forbidden_path_is_tracked() {
        let root = std::env::temp_dir().join(format!("xtask-repo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in [
            (".gitignore", IGNORE),
            (REMOTES_FILE, ""),
            (EXCLUDE_FILE, ""),
            ("target/x", "x"),
        ] {
            let file = root.join(path);
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent).unwrap_or_else(|e| panic!("{e}"));
            }
            std::fs::write(&file, text).unwrap_or_else(|e| panic!("{e}"));
        }
        fixture_git(&root, &["init", "--quiet"]);
        fixture_git(&root, &["add", "--force", "target/x"]);
        let facts_of = facts(&root).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            (
                facts_of.gitignore.as_str(),
                facts_of.allowed_remotes.as_str(),
                facts_of.exclude.as_str()
            ),
            (IGNORE, "", "")
        );
        let tracked: Vec<(String, bool)> = facts_of
            .paths
            .into_iter()
            .map(|facts| (facts.path, facts.tracked))
            .collect();
        let expected: Vec<(String, bool)> = FORBIDDEN
            .iter()
            .map(|path| (path.to_string(), *path == "target/"))
            .collect();
        assert_eq!(tracked, expected);
        assert_eq!(
            git_text(&root, &["ls-files"]).unwrap_or_else(|e| panic!("{e}")),
            "target/x\n"
        );
        assert!(matches!(
            git_text(&root, &["no-such-command"]),
            Err(XtaskError::Environment(_))
        ));
        std::fs::remove_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
    }
}
