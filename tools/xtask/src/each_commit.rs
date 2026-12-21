//! The step `each-commit` (`EC001`, phase plan E0, 2.1, the nightly tier):
//! every commit after the start commit up to `HEAD` must pass `cargo fmt
//! --check` and `cargo test --workspace --locked --offline`; the first that
//! does not is named.
//!
//! Each commit is checked out in turn in one detached worktree,
//! [`TREE_DIR`], and built there. One fixed directory, not one per commit,
//! so that cargo reuses the build of the previous commit; a worktree, not a
//! `git archive` export, because tests of the tree run `git` in their own
//! root.

use crate::error::{Finding, XtaskError};
use crate::nightly::Base;
use crate::process::finding;
use crate::repo::git_text;
use crate::run::{Programs, cargo};
use std::path::Path;

/// The hand-written start commit, from the root.
pub const START_FILE: &str = "tools/xtask/each-commit-start";

/// The worktree the commits are checked out in, from the root.
pub const TREE_DIR: &str = "target/each-commit/tree";

/// What the last command printed, stdout and stderr, from the root
/// (decision U39-E1): the output of the command that failed when a commit
/// is red.
pub const OUTPUT_FILE: &str = "target/each-commit/output.txt";

/// The two commands every commit must pass, in order.
pub const COMMANDS: [&[&str]; 2] = [
    &["fmt", "--check"],
    &["test", "--workspace", "--locked", "--offline"],
];

/// The start commit: the head of the last passing nightly report when it
/// is an ancestor of `HEAD` (`base`), otherwise the commit named in
/// [`START_FILE`], whose text is `start_file` (`None` when it is absent).
///
/// # Errors
///
/// An environment error when the report gives no start and the file is
/// absent or does not hold one full commit id.
pub fn start(base: &Base, start_file: Option<&str>) -> Result<String, XtaskError> {
    if let Base::Report(head) = base {
        return Ok(head.clone());
    }
    match start_file.map(str::trim) {
        Some(id) if crate::mutants::base::is_commit_id(id) => Ok(id.to_string()),
        Some(text) => Err(XtaskError::Environment(format!(
            "{START_FILE}: {text:?} is not a full commit id"
        ))),
        None => Err(XtaskError::Environment(format!(
            "{START_FILE} is absent and no passing nightly report names a start"
        ))),
    }
}

/// The finding for the commit `id` with the subject `subject` that fails
/// `cargo <command>`.
pub fn red(id: &str, subject: &str, command: &[&str]) -> Finding {
    finding(
        "EC001",
        id,
        format!(
            "the commit `{subject}` fails `cargo {}`; its output is in {OUTPUT_FILE}",
            command.join(" ")
        ),
    )
}

/// Runs the step in the repository at `root`: one line `<id> green:
/// <subject>` per commit that passes, then the finding of the first that
/// does not, after which no later commit is built.
pub(crate) fn run(
    root: &Path,
    programs: &Programs,
) -> Result<(Vec<String>, Vec<Finding>), XtaskError> {
    let start_text = match std::fs::read_to_string(root.join(START_FILE)) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(XtaskError::Environment(format!("{START_FILE}: {e}"))),
    };
    let start = start(&crate::nightly::base(root)?, start_text.as_deref())?;
    let log = git_text(
        root,
        &[
            "log",
            "--reverse",
            "--format=%H %s",
            &format!("{start}..HEAD"),
        ],
    )?;
    let tree = root.join(TREE_DIR);
    let tree_text = tree.to_string_lossy();
    if !tree.join(".git").is_file() {
        // A worktree left by a run that was stopped is forgotten first.
        let _ = std::fs::remove_dir_all(&tree);
        git_text(root, &["worktree", "prune"])?;
        git_text(
            root,
            &[
                "worktree", "add", "--quiet", "--detach", "--force", &tree_text, "HEAD",
            ],
        )?;
    }
    // Commits before f0ae5f6 look for the pinned tools beside their own
    // tree, which here is below `target/` (decision U39-E1).
    let tools = crate::mutants::tools_dir(root, std::env::var_os(crate::mutants::TOOLS_VARIABLE));
    let output_path = root.join(OUTPUT_FILE);
    let output_error = |e: std::io::Error| XtaskError::Environment(format!("{OUTPUT_FILE}: {e}"));
    let mut lines = Vec::new();
    for entry in log.lines() {
        let (id, subject) = entry.split_once(' ').unwrap_or((entry, ""));
        git_text(&tree, &["checkout", "--quiet", "--detach", "--force", id])?;
        // Untracked files of the previous commit go; ignored ones, the
        // build among them, stay.
        git_text(&tree, &["clean", "--quiet", "-d", "--force"])?;
        for command in COMMANDS {
            let output = std::fs::File::create(&output_path).map_err(output_error)?;
            let errors = output.try_clone().map_err(output_error)?;
            let status = cargo(programs, &tree)
                .args(command)
                .env_remove("CARGO_TARGET_DIR")
                .env(crate::mutants::TOOLS_VARIABLE, &tools)
                .stdout(output)
                .stderr(errors)
                .status()
                .map_err(|e| XtaskError::Environment(format!("cargo: {e}")))?;
            if !status.success() {
                return Ok((lines, vec![red(id, subject, command)]));
            }
        }
        lines.push(format!("{id} green: {subject}"));
    }
    Ok((lines, Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0123456789abcdef0123456789abcdef01234567";
    const B: &str = "89abcdef0123456789abcdef0123456789abcdef";

    // spec: none - phase plan E0, 2.1, the nightly tier, `each-commit`:
    // "Start commit: the `head` of the previous passing nightly report when
    // it is an ancestor of `HEAD`, otherwise the commit named in the
    // hand-written `tools/xtask/each-commit-start`". A file that names no
    // commit id is an environment error, not a start: its text would be
    // handed to git.
    #[test]
    fn the_start_is_the_last_nightly_head_or_the_hand_written_commit() {
        let report = Base::Report(A.to_string());
        let nothing = Base::Nothing("the file is absent".to_string());
        assert_eq!(start(&report, Some(&format!("{B}\n"))).unwrap(), A);
        assert_eq!(start(&report, None).unwrap(), A);
        assert_eq!(start(&nothing, Some(&format!("{B}\n"))).unwrap(), B);
        assert_eq!(start(&nothing, Some(B)).unwrap(), B);
        for bad in [
            None,
            Some(""),
            Some("HEAD\n"),
            Some("--all\n"),
            Some(&A[1..]),
        ] {
            let error = start(&nothing, bad).unwrap_err();
            assert!(matches!(error, XtaskError::Environment(_)), "{bad:?}");
            assert!(error.to_string().contains(START_FILE), "{bad:?}: {error}");
        }
    }

    // spec: none - phase plan E0, 2.1, EC001: "the finding names the first
    // such commit"; it says which of the two commands failed.
    #[test]
    fn the_finding_names_the_commit_its_subject_and_the_command() {
        assert_eq!(
            red(A, "E0a step A1", COMMANDS[1]).to_string(),
            format!(
                "EC001 {A}: the commit `E0a step A1` fails `cargo test --workspace --locked --offline`; its output is in target/each-commit/output.txt"
            )
        );
        assert_eq!(
            red(B, "x", COMMANDS[0]).to_string(),
            format!(
                "EC001 {B}: the commit `x` fails `cargo fmt --check`; its output is in target/each-commit/output.txt"
            )
        );
    }

    /// Runs git in the fixture repository at `root`, free of the user's
    /// configuration, and gives what it printed, trimmed.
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
        String::from_utf8(output.stdout)
            .unwrap_or_else(|e| panic!("{e}"))
            .trim()
            .to_string()
    }

    // spec: none - phase plan E0, 2.1, the nightly tier, `each-commit`:
    // every commit after the start is built in order, one line `<id>
    // green: <subject>` each, and the first that fails is named; the start
    // file that is absent and one that cannot be read are told apart.
    #[test]
    #[cfg(target_os = "macos")]
    fn each_commit_after_the_start_is_green_or_named() {
        let root = std::env::temp_dir().join(format!("xtask-each-commit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("tools/xtask")).unwrap_or_else(|e| panic!("{e}"));
        fixture_git(&root, &["init", "--quiet"]);
        fixture_git(
            &root,
            &["commit", "--quiet", "--allow-empty", "-m", "start"],
        );
        let first = fixture_git(&root, &["rev-parse", "HEAD"]);
        std::fs::write(root.join(START_FILE), format!("{first}\n"))
            .unwrap_or_else(|e| panic!("{e}"));
        let mut ids = Vec::new();
        for subject in ["a", "b"] {
            fixture_git(&root, &["add", "."]);
            fixture_git(
                &root,
                &["commit", "--quiet", "--allow-empty", "-m", subject],
            );
            ids.push(fixture_git(&root, &["rev-parse", "HEAD"]));
        }
        let green =
            run(&root, &Programs::with_cargo("/usr/bin/true")).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            green,
            (
                vec![
                    format!("{} green: a", ids[0]),
                    format!("{} green: b", ids[1])
                ],
                Vec::new()
            )
        );
        let red_run =
            run(&root, &Programs::with_cargo("/usr/bin/false")).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(red_run, (Vec::new(), vec![red(&ids[0], "a", COMMANDS[0])]));
        std::fs::remove_file(root.join(START_FILE)).unwrap_or_else(|e| panic!("{e}"));
        match run(&root, &Programs::with_cargo("/usr/bin/true")) {
            Err(XtaskError::Environment(text)) => assert_eq!(
                text,
                format!("{START_FILE} is absent and no passing nightly report names a start")
            ),
            other => panic!("{other:?}"),
        }
        std::fs::create_dir(root.join(START_FILE)).unwrap_or_else(|e| panic!("{e}"));
        match run(&root, &Programs::with_cargo("/usr/bin/true")) {
            Err(XtaskError::Environment(text)) => {
                assert!(text.starts_with(&format!("{START_FILE}: ")), "{text}");
            }
            other => panic!("{other:?}"),
        }
        std::fs::remove_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
    }

    // spec: none - decision U39-E1 (docs/deviations.md): a commit from
    // before f0ae5f6 finds the pinned tools beside its own tree, which in
    // the worktree is `target/each-commit/forgecheck-tools`, absent; every
    // command therefore gets `FORGECHECK_TOOLS_DIR`, the tools directory of
    // the main checkout, which those commits read too. What a command
    // printed, on stdout and stderr, is kept in `OUTPUT_FILE` until the
    // next command, so the finding of a red commit can be read.
    #[test]
    #[cfg(target_os = "macos")]
    fn each_command_gets_the_tools_directory_and_leaves_its_output() {
        use std::os::unix::fs::PermissionsExt;
        let root =
            std::env::temp_dir().join(format!("xtask-each-commit-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("tools/xtask")).unwrap_or_else(|e| panic!("{e}"));
        fixture_git(&root, &["init", "--quiet"]);
        fixture_git(
            &root,
            &["commit", "--quiet", "--allow-empty", "-m", "start"],
        );
        let first = fixture_git(&root, &["rev-parse", "HEAD"]);
        std::fs::write(root.join(START_FILE), format!("{first}\n"))
            .unwrap_or_else(|e| panic!("{e}"));
        fixture_git(&root, &["add", "."]);
        fixture_git(&root, &["commit", "--quiet", "-m", "a"]);
        let id = fixture_git(&root, &["rev-parse", "HEAD"]);
        let fake = root.with_extension("cargo.sh");
        std::fs::write(
            &fake,
            "#!/bin/sh\nprintf 'tools=%s\\n' \"$FORGECHECK_TOOLS_DIR\"\necho to-stderr >&2\nexit 1\n",
        )
        .unwrap_or_else(|e| panic!("{e}"));
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|e| panic!("{e}"));
        let fake_text = fake.to_string_lossy().into_owned();
        let found = run(&root, &Programs::with_cargo(&fake_text)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(found, (Vec::new(), vec![red(&id, "a", COMMANDS[0])]));
        let tools =
            crate::mutants::tools_dir(&root, std::env::var_os(crate::mutants::TOOLS_VARIABLE));
        assert!(
            !tools.starts_with(root.join("target")),
            "{}",
            tools.display()
        );
        let output =
            std::fs::read_to_string(root.join(OUTPUT_FILE)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(output, format!("tools={}\nto-stderr\n", tools.display()));
        std::fs::remove_file(&fake).unwrap_or_else(|e| panic!("{e}"));
        std::fs::remove_dir_all(&root).unwrap_or_else(|e| panic!("{e}"));
    }
}
