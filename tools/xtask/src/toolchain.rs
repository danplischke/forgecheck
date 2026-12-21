//! `cargo xtask toolchain`: the compiler that runs is the pinned one
//! (finding `TC001`), and the installed nightly named in the pin is the
//! recorded build (finding `TC003`, macOS host only). Phase plan E0, 6.1
//! and 7.2.
//!
//! `TC002` (the pinned pair of compiler and libFuzzer runtime, and the
//! archive's hash) is judged in `fuzz.rs` and joined in `run.rs`.

use crate::error::{Finding, XtaskError};
use crate::pin::{NightlyPin, StablePin, ToolchainFile};

/// What `rustc -vV` reports about the compiler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustcVersion {
    /// The `release:` line.
    pub release: String,
    /// The `commit-hash:` line.
    pub commit_hash: String,
    /// The `LLVM version:` line.
    pub llvm: String,
    /// The `host:` line.
    pub host: String,
}

/// Reads the output of `rustc -vV`. An output without one of the four lines
/// is an environment error: the program that answered is not a usable
/// `rustc`.
pub fn parse_rustc_verbose(text: &str) -> Result<RustcVersion, XtaskError> {
    let value = |key: &str| -> Result<String, XtaskError> {
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(": "))
            .map(|value| value.trim().to_string())
            .ok_or_else(|| XtaskError::Environment(format!("`rustc -vV` printed no `{key}` line")))
    };
    Ok(RustcVersion {
        release: value("release")?,
        commit_hash: value("commit-hash")?,
        llvm: value("LLVM version")?,
        host: value("host")?,
    })
}

/// Compares the running compiler with the pin. `installed_targets` is the
/// list of targets whose standard library is installed, or `None` where the
/// list is not part of the check: in the Linux container, which holds only
/// its own target (phase plan E0, 6.1).
pub fn compare(
    file: &ToolchainFile,
    pin: &StablePin,
    seen: &RustcVersion,
    installed_targets: Option<&[String]>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    let pin_place = format!("tools/xtask/toolchains.tsv:{}", pin.line);
    if pin.channel != file.channel {
        findings.push(Finding {
            code: "TC001",
            location: pin_place.clone(),
            text: format!(
                "the stable row says {} but rust-toolchain.toml pins {}",
                pin.channel, file.channel
            ),
        });
    }
    if seen.release != file.channel {
        findings.push(Finding {
            code: "TC001",
            location: format!("rust-toolchain.toml:{}", file.channel_line),
            text: format!(
                "the pin is {} but the compiler that runs is {}",
                file.channel, seen.release
            ),
        });
    } else if seen.commit_hash != pin.commit_hash {
        // Another build of the same release number. Its LLVM is not compared:
        // one cause, one finding.
        findings.push(Finding {
            code: "TC001",
            location: pin_place.clone(),
            text: format!(
                "the pinned toolchain {} is commit {} but the compiler that runs is commit {}",
                pin.channel, pin.commit_hash, seen.commit_hash
            ),
        });
    } else if seen.llvm != pin.llvm {
        // The pinned source built against another LLVM: what Homebrew's
        // 1.100.1 is (same commit hash, LLVM 23.1.6).
        findings.push(Finding {
            code: "TC001",
            location: pin_place.clone(),
            text: format!(
                "the pinned toolchain has LLVM {} but the compiler that runs has LLVM {} (is a `cargo` that ignores rust-toolchain.toml first on PATH?)",
                pin.llvm, seen.llvm
            ),
        });
    }
    if let Some(installed) = installed_targets {
        for target in &file.targets {
            if !installed.contains(target) {
                findings.push(Finding {
                    code: "TC001",
                    location: format!("rust-toolchain.toml:{}", file.targets_line),
                    text: format!(
                        "the standard library for the pinned target {target} is not installed"
                    ),
                });
            }
        }
    }
    findings
}

/// Compares the installed toolchain that carries the pinned nightly's name
/// with the recorded build. `seen` is what that toolchain's `rustc -vV`
/// prints.
pub fn compare_nightly(pin: &NightlyPin, seen: &RustcVersion) -> Vec<Finding> {
    let location = format!("tools/xtask/toolchains.tsv:{}", pin.line);
    if seen.commit_hash != pin.commit_hash {
        // Another build under the pinned name. Its LLVM is not compared: one
        // cause, one finding.
        vec![Finding {
            code: "TC003",
            location,
            text: format!(
                "the pinned {} is commit {} but the installed toolchain of that name is commit {}",
                pin.channel, pin.commit_hash, seen.commit_hash
            ),
        }]
    } else if seen.llvm != pin.llvm {
        vec![Finding {
            code: "TC003",
            location,
            text: format!(
                "the pinned {} has LLVM {} but the installed toolchain of that name has LLVM {}",
                pin.channel, pin.llvm, seen.llvm
            ),
        }]
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> ToolchainFile {
        ToolchainFile {
            channel: "1.100.1".to_string(),
            channel_line: 5,
            components: vec!["rustfmt".to_string(), "clippy".to_string()],
            targets: vec![
                "aarch64-apple-darwin".to_string(),
                "wasm32-unknown-unknown".to_string(),
            ],
            targets_line: 7,
        }
    }

    fn pin() -> StablePin {
        StablePin {
            channel: "1.100.1".to_string(),
            commit_hash: "20ddd01716a87c0fcf06ae4752d85a4abc15bcdf".to_string(),
            llvm: "23.1.5".to_string(),
            line: 2,
        }
    }

    fn seen(release: &str, llvm: &str) -> RustcVersion {
        seen_commit(release, "20ddd01716a87c0fcf06ae4752d85a4abc15bcdf", llvm)
    }

    fn seen_commit(release: &str, commit_hash: &str, llvm: &str) -> RustcVersion {
        RustcVersion {
            release: release.to_string(),
            commit_hash: commit_hash.to_string(),
            llvm: llvm.to_string(),
            host: "aarch64-apple-darwin".to_string(),
        }
    }

    // The text `rustc -vV` prints, written out by hand in its documented
    // shape (one `key: value` per line after the first).
    const VERBOSE: &str = "rustc 1.100.1 (20ddd0171 2026-11-25)\nbinary: rustc\ncommit-hash: 20ddd01716a87c0fcf06ae4752d85a4abc15bcdf\ncommit-date: 2026-11-25\nhost: aarch64-apple-darwin\nrelease: 1.100.1\nLLVM version: 23.1.5\n";

    // spec: none - phase plan E0, 6.1: "`xtask toolchain` compares `rustc -V`
    // and `rustc -vV`'s LLVM line with the pin".
    #[test]
    fn rustc_verbose_output_is_read_by_key() {
        assert_eq!(
            parse_rustc_verbose(VERBOSE).unwrap(),
            seen("1.100.1", "23.1.5")
        );
    }

    // spec: none - phase plan E0, section 2: exit 2 for an environment
    // error; a `rustc` whose answer lacks a line cannot be compared.
    #[test]
    fn rustc_verbose_output_without_a_needed_line_is_an_environment_error() {
        for key in ["commit-hash: ", "host: ", "release: ", "LLVM version: "] {
            let text: String = VERBOSE
                .lines()
                .filter(|line| !line.starts_with(key))
                .map(|line| format!("{line}\n"))
                .collect();
            let error = parse_rustc_verbose(&text).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{key}");
            assert!(
                error.to_string().contains(key.trim_end_matches(": ")),
                "{error}"
            );
        }
    }

    // spec: rules:dependencies:5
    // CLAUDE.md, "Dependencies": a tool is listed "with its pinned version";
    // the gate compares the installed version with it. Good twin of the
    // three rejecting tests below.
    #[test]
    fn toolchain_check_accepts_the_pinned_compiler() {
        let installed = [
            "aarch64-apple-darwin".to_string(),
            "wasm32-unknown-unknown".to_string(),
        ];
        assert_eq!(
            compare(
                &file(),
                &pin(),
                &seen("1.100.1", "23.1.5"),
                Some(&installed)
            ),
            []
        );
        assert_eq!(
            compare(&file(), &pin(), &seen("1.100.1", "23.1.5"), None),
            []
        );
    }

    // spec: rules:conventions:4 rules:dependencies:5
    // CLAUDE.md, "Code conventions": "Rust stable for everything that is
    // built, shipped or gated"; phase plan E0, 4.9 "Toolchain drift": a pin
    // naming another version than the compiler that runs is `TC001`.
    #[test]
    fn toolchain_check_rejects_another_release_with_tc001() {
        let findings = compare(&file(), &pin(), &seen("1.99.0", "23.1.5"), None);
        assert_eq!(
            findings,
            [Finding {
                code: "TC001",
                location: "rust-toolchain.toml:5".to_string(),
                text: "the pin is 1.100.1 but the compiler that runs is 1.99.0".to_string(),
            }]
        );
    }

    // spec: rules:dependencies:5
    // Phase plan E0, 6.1: the Homebrew compiler has the pinned release
    // number and LLVM 23.1.6 where the pin has 23.1.5; only the LLVM line
    // tells them apart.
    #[test]
    fn toolchain_check_rejects_another_llvm_with_tc001() {
        let findings = compare(&file(), &pin(), &seen("1.100.1", "23.1.6"), None);
        assert_eq!(
            findings,
            [Finding {
                code: "TC001",
                location: "tools/xtask/toolchains.tsv:2".to_string(),
                text: "the pinned toolchain has LLVM 23.1.5 but the compiler that runs has LLVM 23.1.6 (is a `cargo` that ignores rust-toolchain.toml first on PATH?)".to_string(),
            }]
        );
    }

    // spec: rules:dependencies:5
    // CLAUDE.md, "Dependencies": a tool is listed "with its pinned version".
    // Phase plan E0, 7.2: the commit hash `rustc -vV` prints is recorded in
    // `toolchains.tsv`. A compiler with the pinned release number built from
    // another commit is not the pinned one. One cause, one finding: the LLVM
    // line of another build is not compared, whatever it says.
    #[test]
    fn toolchain_check_rejects_another_commit_with_tc001() {
        let other = "0123456789abcdef0123456789abcdef01234567";
        let expected = [Finding {
            code: "TC001",
            location: "tools/xtask/toolchains.tsv:2".to_string(),
            text: "the pinned toolchain 1.100.1 is commit 20ddd01716a87c0fcf06ae4752d85a4abc15bcdf but the compiler that runs is commit 0123456789abcdef0123456789abcdef01234567".to_string(),
        }];
        assert_eq!(
            compare(
                &file(),
                &pin(),
                &seen_commit("1.100.1", other, "23.1.5"),
                None
            ),
            expected
        );
        assert_eq!(
            compare(
                &file(),
                &pin(),
                &seen_commit("1.100.1", other, "23.1.6"),
                None
            ),
            expected
        );
    }

    // spec: none - phase plan E0, 4.9 "Toolchain drift": another release is
    // one cause and gives one finding; its commit and LLVM necessarily differ
    // and are not reported beside it.
    #[test]
    fn toolchain_check_reports_another_release_once() {
        let other = "0123456789abcdef0123456789abcdef01234567";
        let findings = compare(
            &file(),
            &pin(),
            &seen_commit("1.99.0", other, "22.0.1"),
            None,
        );
        assert_eq!(
            findings,
            [Finding {
                code: "TC001",
                location: "rust-toolchain.toml:5".to_string(),
                text: "the pin is 1.100.1 but the compiler that runs is 1.99.0".to_string(),
            }]
        );
    }

    // spec: none - phase plan E0, 7.2: `toolchains.tsv` and
    // `rust-toolchain.toml` must name the same stable release.
    #[test]
    fn toolchain_check_rejects_two_pin_files_that_disagree() {
        let mut other = pin();
        other.channel = "1.100.0".to_string();
        let findings = compare(&file(), &other, &seen("1.100.1", "23.1.5"), None);
        assert_eq!(
            findings,
            [Finding {
                code: "TC001",
                location: "tools/xtask/toolchains.tsv:2".to_string(),
                text: "the stable row says 1.100.0 but rust-toolchain.toml pins 1.100.1"
                    .to_string(),
            }]
        );
    }

    // spec: none - phase plan E0, 2.1: cross-target clippy on the host
    // "needs the six `rust-std` components"; 6.1: in the container the list
    // of installed targets is not compared.
    #[test]
    fn toolchain_check_rejects_a_pinned_target_that_is_not_installed() {
        let installed = ["aarch64-apple-darwin".to_string()];
        let findings = compare(
            &file(),
            &pin(),
            &seen("1.100.1", "23.1.5"),
            Some(&installed),
        );
        assert_eq!(
            findings,
            [Finding {
                code: "TC001",
                location: "rust-toolchain.toml:7".to_string(),
                text: "the standard library for the pinned target wasm32-unknown-unknown is not installed".to_string(),
            }]
        );
        // The container's rule: the same compiler, the list not compared.
        assert_eq!(
            compare(&file(), &pin(), &seen("1.100.1", "23.1.5"), None),
            []
        );
    }

    fn nightly_pin() -> NightlyPin {
        NightlyPin {
            channel: "nightly-2026-12-07".to_string(),
            commit_hash: "d25cb07212941b71917f49611ea55e2472ac2f40".to_string(),
            llvm: "23.1.7".to_string(),
            line: 3,
        }
    }

    // spec: rules:dependencies:5 rules:conventions:4
    // CLAUDE.md, "Dependencies": a tool is listed "with its pinned version";
    // "Code conventions": "a pinned nightly is a listed test tool". Phase
    // plan E0, 7.2: the nightly's commit hash is recorded; an installed
    // toolchain of that name printing another one is `TC003`.
    #[test]
    fn nightly_check_rejects_another_commit_with_tc003() {
        let seen = seen_commit(
            "1.102.0-nightly",
            "0123456789abcdef0123456789abcdef01234567",
            "23.1.7",
        );
        assert_eq!(
            compare_nightly(&nightly_pin(), &seen),
            [Finding {
                code: "TC003",
                location: "tools/xtask/toolchains.tsv:3".to_string(),
                text: "the pinned nightly-2026-12-07 is commit d25cb07212941b71917f49611ea55e2472ac2f40 but the installed toolchain of that name is commit 0123456789abcdef0123456789abcdef01234567".to_string(),
            }]
        );
    }

    // spec: rules:dependencies:5
    // Good twin of the two rejecting tests: the build recorded in the pin.
    #[test]
    fn nightly_check_accepts_the_recorded_build() {
        let seen = seen_commit(
            "1.102.0-nightly",
            "d25cb07212941b71917f49611ea55e2472ac2f40",
            "23.1.7",
        );
        assert_eq!(compare_nightly(&nightly_pin(), &seen), []);
    }

    // spec: rules:dependencies:5
    // Phase plan E0, 7.2: the LLVM version `rustc -vV` prints is recorded
    // with the commit hash. The recorded source built against another LLVM
    // is not the recorded toolchain (the stable pin's Homebrew case).
    #[test]
    fn nightly_check_rejects_another_llvm_with_tc003() {
        let seen = seen_commit(
            "1.102.0-nightly",
            "d25cb07212941b71917f49611ea55e2472ac2f40",
            "23.1.6",
        );
        assert_eq!(
            compare_nightly(&nightly_pin(), &seen),
            [Finding {
                code: "TC003",
                location: "tools/xtask/toolchains.tsv:3".to_string(),
                text: "the pinned nightly-2026-12-07 has LLVM 23.1.7 but the installed toolchain of that name has LLVM 23.1.6".to_string(),
            }]
        );
    }
}
