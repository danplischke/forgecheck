//! `cargo xtask linux`: the Linux targets run in a local container built
//! from `tools/linux/Dockerfile`. Phase plan E0, 6.1.

use crate::error::XtaskError;
use std::path::{Path, PathBuf};

/// The environment variable that carries the host's `HEAD` into the
/// container, which has no `git`.
pub const HEAD_VARIABLE: &str = "XTASK_HEAD";

/// The two container architectures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    /// `aarch64-unknown-linux-gnu`, native on this machine.
    Arm64,
    /// `x86_64-unknown-linux-gnu`, emulated on this machine.
    Amd64,
}

impl Arch {
    /// Reads the value of `--arch`.
    pub fn parse(name: &str) -> Result<Arch, XtaskError> {
        match name {
            "arm64" => Ok(Arch::Arm64),
            "amd64" => Ok(Arch::Amd64),
            _ => Err(XtaskError::Usage(format!(
                "no architecture {name:?}; use arm64 or amd64"
            ))),
        }
    }

    /// The name used on the command line, in the image tag and the volume.
    pub fn name(self) -> &'static str {
        match self {
            Arch::Arm64 => "arm64",
            Arch::Amd64 => "amd64",
        }
    }

    /// The image built by `cargo xtask linux image` for this architecture.
    pub fn image(self) -> String {
        format!("forgecheck-linux:{}", self.name())
    }

    fn platform(self) -> String {
        format!("linux/{}", self.name())
    }
}

/// One run of a command in the container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxRun {
    /// The container's architecture.
    pub arch: Arch,
    /// The repository root on the host (absolute).
    pub repo: PathBuf,
    /// The host directory that receives gate reports (absolute); normally
    /// `<repo>/target/gate`.
    pub gate_dir: PathBuf,
    /// The host's `HEAD` commit, for the gate report.
    pub head: String,
    /// The command and its arguments inside the container.
    pub command: Vec<String>,
}

/// The memory a container may use, swap included (`--memory-swap` equal to
/// `--memory` allows no swap beyond it). Docker Desktop's VM may grow to most
/// of the host's memory, and the host's memory guard (`testrt-memguard`)
/// does not watch the VM, so the cap has to be set here; the kernel in the
/// VM then kills the largest process of the container instead of the host
/// running out (plan E0, 6.1; the crash of 2026-12-08).
const CONTAINER_MEMORY: &str = "12g";

/// The processes and threads a container may have at once.
const CONTAINER_PROCESSES: &str = "4096";

/// The arguments of `docker` for a run: no network, at most
/// [`CONTAINER_MEMORY`] of memory and [`CONTAINER_PROCESSES`] processes, the image never pulled,
/// the repository read-only at `/work`, the build directory in a named
/// volume per architecture and checkout, the gate directory writable at
/// `/work/target/gate`, and the head commit in [`HEAD_VARIABLE`]. The
/// image's `RUSTUP_AUTO_INSTALL=0` is left alone.
pub fn linux_run_arguments(run: &LinuxRun) -> Vec<String> {
    let mut arguments: Vec<String> = [
        "run",
        "--rm",
        "--network",
        "none",
        "--pull",
        "never",
        "--memory",
        CONTAINER_MEMORY,
        "--memory-swap",
        CONTAINER_MEMORY,
        "--pids-limit",
        CONTAINER_PROCESSES,
        "--platform",
    ]
    .map(str::to_string)
    .to_vec();
    arguments.push(run.arch.platform());
    for volume in [
        format!("{}:/work:ro", run.repo.display()),
        format!("{}:/target", volume_name(run.arch, &run.repo)),
        format!("{}:/work/target/gate", run.gate_dir.display()),
    ] {
        arguments.push("--volume".to_string());
        arguments.push(volume);
    }
    for variable in [
        "CARGO_TARGET_DIR=/target".to_string(),
        format!("{HEAD_VARIABLE}={}", run.head),
    ] {
        arguments.push("--env".to_string());
        arguments.push(variable);
    }
    arguments.push("--workdir".to_string());
    arguments.push("/work".to_string());
    arguments.push(run.arch.image());
    arguments.extend(run.command.iter().cloned());
    arguments
}

/// The named volume that holds the build directory: one per architecture
/// and per checkout, so that gates of two checkouts (git worktrees) never
/// build into the same directory. The checkout is named by the 64-bit
/// FNV-1a hash of its path (Fowler, Noll and Vo), which is fixed from run
/// to run and gives a name Docker accepts.
fn volume_name(arch: Arch, repo: &Path) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in repo.as_os_str().as_encoded_bytes() {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("forgecheck-target-{}-{hash:016x}", arch.name())
}

/// The command that runs `xtask` with `arguments` inside the container.
pub fn xtask_command(arguments: &[String]) -> Vec<String> {
    let mut command: Vec<String> = [
        "cargo",
        "run",
        "--locked",
        "--offline",
        "--package",
        "xtask",
        "--",
    ]
    .map(str::to_string)
    .to_vec();
    command.extend(arguments.iter().cloned());
    command
}

/// The arguments of `docker` that build the image for one architecture from
/// the directory holding the Dockerfile.
pub fn image_build_arguments(arch: Arch, directory: &Path) -> Vec<String> {
    vec![
        "build".to_string(),
        "--platform".to_string(),
        arch.platform(),
        "--tag".to_string(),
        arch.image(),
        directory.display().to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &[&str]) -> Vec<String> {
        text.iter().map(|w| w.to_string()).collect()
    }

    fn run(arch: Arch) -> LinuxRun {
        LinuxRun {
            arch,
            repo: PathBuf::from("/repo"),
            gate_dir: PathBuf::from("/repo/target/gate"),
            head: "0123456789abcdef0123456789abcdef01234567".to_string(),
            command: xtask_command(&words(&["check", "--tier", "fast"])),
        }
    }

    // spec: rules:tdd:44 rules:tdd:9 rules:machine:5 rules:machine:6 rules:machine:7
    // CLAUDE.md, "The development machine": "Every container run has at
    // most 12 GiB of memory, no swap beyond it, and at most 4096 processes."
    // CLAUDE.md, "Test-driven development": "the Linux targets run in the
    // pinned local container"; "everything under `tests/` in the repository
    // must pass offline." Phase plan E0, 6.1: "Runs use `--network none`;
    // the repository is mounted read-only at `/work`; `CARGO_TARGET_DIR` is
    // a named volume (one per architecture and per checkout); the host's `target/gate/` is
    // bind-mounted writable at `/work/target/gate` ...; the host's `HEAD`
    // commit is passed in as an environment variable"; and 6.1 after the
    // crash of 2026-12-08: "at most 12 GiB of memory, no swap beyond it,
    // and at most 4096 processes". The vector is written out by hand.
    #[test]
    fn linux_run_arguments() {
        assert_eq!(
            super::linux_run_arguments(&run(Arch::Arm64)),
            words(&[
                "run",
                "--rm",
                "--network",
                "none",
                "--pull",
                "never",
                "--memory",
                "12g",
                "--memory-swap",
                "12g",
                "--pids-limit",
                "4096",
                "--platform",
                "linux/arm64",
                "--volume",
                "/repo:/work:ro",
                "--volume",
                "forgecheck-target-arm64-f7556aa5a4543342:/target",
                "--volume",
                "/repo/target/gate:/work/target/gate",
                "--env",
                "CARGO_TARGET_DIR=/target",
                "--env",
                "XTASK_HEAD=0123456789abcdef0123456789abcdef01234567",
                "--workdir",
                "/work",
                "forgecheck-linux:arm64",
                "cargo",
                "run",
                "--locked",
                "--offline",
                "--package",
                "xtask",
                "--",
                "check",
                "--tier",
                "fast",
            ])
        );
    }

    // spec: rules:tdd:44
    // Phase plan E0, 6.1: "x86-64 uses `--platform linux/amd64`", and the
    // build directory is "a named volume (one per architecture and per
    // checkout)".
    #[test]
    fn linux_run_arguments_for_amd64_differ_in_platform_volume_and_image() {
        let arm = super::linux_run_arguments(&run(Arch::Arm64));
        let amd = super::linux_run_arguments(&run(Arch::Amd64));
        let differing: Vec<(&String, &String)> =
            arm.iter().zip(&amd).filter(|(a, b)| a != b).collect();
        let expected = words(&[
            "linux/arm64",
            "linux/amd64",
            "forgecheck-target-arm64-f7556aa5a4543342:/target",
            "forgecheck-target-amd64-f7556aa5a4543342:/target",
            "forgecheck-linux:arm64",
            "forgecheck-linux:amd64",
        ]);
        let flat: Vec<String> = differing
            .iter()
            .flat_map(|(a, b)| [(*a).clone(), (*b).clone()])
            .collect();
        assert_eq!(flat, expected);
        assert_eq!(arm.len(), amd.len());
    }

    // spec: none - phase plan E0, 6.1: the build volume is "one per
    // architecture and per checkout", named by the FNV-1a hash (64 bits,
    // Fowler, Noll and Vo; offset basis cbf29ce484222325, prime
    // 100000001b3) of the checkout's path, so that two checkouts never
    // share a build directory. The hashes were computed separately, outside
    // this program.
    #[test]
    fn linux_run_arguments_give_each_checkout_its_own_volume() {
        let mut other = run(Arch::Arm64);
        other.repo = PathBuf::from("/other");
        let here = super::linux_run_arguments(&run(Arch::Arm64));
        let there = super::linux_run_arguments(&other);
        assert_eq!(here[17], "forgecheck-target-arm64-f7556aa5a4543342:/target");
        assert_eq!(
            there[17],
            "forgecheck-target-arm64-32a9080c1b748cfc:/target"
        );
    }

    // spec: none - phase plan E0, 4.1: the argument builder leaves
    // "`RUSTUP_AUTO_INSTALL=0` not overridden"; and no option gives the
    // container a way to the network or to write the repository.
    #[test]
    fn linux_run_arguments_do_not_touch_rustup_or_widen_the_mounts() {
        for arch in [Arch::Arm64, Arch::Amd64] {
            let arguments = super::linux_run_arguments(&run(arch));
            assert!(!arguments.is_empty());
            assert!(
                arguments.iter().all(|a| !a.contains("RUSTUP")),
                "{arguments:?}"
            );
            let networks: Vec<&String> = arguments
                .iter()
                .filter(|a| a.starts_with("--net"))
                .collect();
            assert_eq!(networks, ["--network"]);
            let volumes = arguments.iter().filter(|a| *a == "--volume").count();
            assert_eq!(volumes, 3);
            let writable_binds: Vec<&String> = arguments
                .iter()
                .filter(|a| a.starts_with('/') && a.contains(':') && !a.ends_with(":ro"))
                .collect();
            assert_eq!(writable_binds, ["/repo/target/gate:/work/target/gate"]);
        }
    }

    // spec: none - phase plan E0, 6.1: the gate directory is whatever host
    // directory the caller names (the container tests use their own), and
    // the command is passed through unchanged.
    #[test]
    fn linux_run_arguments_carry_gate_directory_head_and_command() {
        let mut other = run(Arch::Arm64);
        other.gate_dir = PathBuf::from("/elsewhere/gate");
        other.head = "89abcdef0123456789abcdef0123456789abcdef".to_string();
        other.command = words(&["touch", "/work/x"]);
        let arguments = super::linux_run_arguments(&other);
        assert!(arguments.contains(&"/elsewhere/gate:/work/target/gate".to_string()));
        assert!(
            arguments.contains(&"XTASK_HEAD=89abcdef0123456789abcdef0123456789abcdef".to_string())
        );
        assert_eq!(
            arguments[arguments.len() - 3..],
            words(&["forgecheck-linux:arm64", "touch", "/work/x"])
        );
    }

    // spec: none - phase plan E0, 2.1: `cargo xtask linux image` "builds
    // the pinned image"; one image per architecture from the one
    // Dockerfile (10.1 #3b).
    #[test]
    fn image_build_arguments_name_platform_tag_and_directory() {
        assert_eq!(
            image_build_arguments(Arch::Amd64, Path::new("/repo/tools/linux")),
            words(&[
                "build",
                "--platform",
                "linux/amd64",
                "--tag",
                "forgecheck-linux:amd64",
                "/repo/tools/linux",
            ])
        );
    }

    // spec: none - phase plan E0, 2.1: `--arch arm64|amd64`.
    #[test]
    fn arch_names() {
        assert_eq!(Arch::parse("arm64").unwrap(), Arch::Arm64);
        assert_eq!(Arch::parse("amd64").unwrap(), Arch::Amd64);
        assert_eq!(Arch::Arm64.name(), "arm64");
        assert_eq!(Arch::Amd64.name(), "amd64");
        for bad in ["x86_64", "aarch64", "", "ARM64"] {
            assert_eq!(Arch::parse(bad).unwrap_err().exit_code(), 2, "{bad}");
        }
    }
}
