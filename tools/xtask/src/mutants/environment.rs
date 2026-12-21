//! The environment of a test of the run: what `cargo test` gives a test
//! process, reproduced from cargo metadata and the build. Phase plan E0,
//! 6.10, "The environment of a test".
//!
//! The values were read from the environment of a unit test and an
//! integration test under `cargo test` of cargo 1.100.1: the package's
//! `CARGO_MANIFEST_DIR`, `CARGO_MANIFEST_PATH` and `CARGO_PKG_*`, the
//! `CARGO_BIN_EXE_<name>` of each binary of the package for an
//! integration test only, and `DYLD_FALLBACK_LIBRARY_PATH`, which begins
//! with the target directory and the toolchain's `lib/rustlib/<host>/lib`
//! and goes on with the value cargo found (or the default of `dyld` when
//! there was none). `<sysroot>/lib`, seen in a first probe, comes from
//! `rustup run`, not from cargo: `tests/mutants_env.rs` compares the two
//! under the same starting environment. Everything else is what cargo
//! itself was given.

use super::metadata::Package;

/// The beginning of the names of the run's own variables
/// (`FORGECHECK_MUTANT`, `FORGECHECK_MUTANT_TRACE`, ...; see `runtime.rs`),
/// which the run sets per test and never passes on from its own.
pub(super) const RUN: &str = "FORGECHECK_MUTANT";

/// The variable that names a test's coverage trace (`runtime.rs`).
pub(super) const TRACE: &str = "FORGECHECK_MUTANT_TRACE";

/// The variable through which `dyld` finds libraries (macOS).
pub const LIBRARY_PATH: &str = "DYLD_FALLBACK_LIBRARY_PATH";

/// Where the toolchain keeps its libraries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toolchain {
    /// What `rustc --print sysroot` printed, without the newline.
    pub sysroot: String,
    /// The host triple of `rustc -vV`.
    pub host: String,
}

/// The toolchain of the texts that `rustc -vV` and `rustc --print sysroot`
/// printed.
///
/// # Errors
///
/// The version text has no `host:` line, or the sysroot is empty.
pub fn toolchain(version: &str, sysroot: &str) -> Result<Toolchain, String> {
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .ok_or("rustc -vV printed no `host:` line")?;
    let sysroot = sysroot.trim_end();
    if sysroot.is_empty() {
        return Err("rustc --print sysroot printed nothing".to_string());
    }
    Ok(Toolchain {
        sysroot: sysroot.to_string(),
        host: host.to_string(),
    })
}

/// One test program as the environment needs it.
#[derive(Debug, Clone, Copy)]
pub struct Program<'a> {
    /// Its package.
    pub package: &'a Package,
    /// Whether it is an integration test (target kind `test`), which alone
    /// is given the binaries of its package.
    pub integration: bool,
    /// The binaries of its package: name and absolute path.
    pub binaries: &'a [(String, String)],
}

/// The environment of a test of `program`: `inherited` (the run's own)
/// without what cargo sets per package and program, without the run's
/// `FORGECHECK_MUTANT*` variables and without the library path, followed by
/// the package's variables with the package directory in `tree` (an
/// absolute path), the binaries, and the library path that begins with
/// `artifacts`, the absolute directory of the build's programs.
pub fn environment(
    inherited: &[(String, String)],
    program: Program<'_>,
    tree: &str,
    artifacts: &str,
    toolchain: &Toolchain,
) -> Vec<(String, String)> {
    let own = |name: &str| {
        name.starts_with("CARGO_PKG_")
            || name.starts_with("CARGO_BIN_EXE_")
            || name.starts_with(RUN)
            || [
                "CARGO_MANIFEST_DIR",
                "CARGO_MANIFEST_PATH",
                "CARGO_CRATE_NAME",
                "CARGO_PRIMARY_PACKAGE",
                "CARGO_BIN_NAME",
                "CARGO_TARGET_TMPDIR",
                LIBRARY_PATH,
            ]
            .contains(&name)
    };
    let value = |wanted: &str| {
        inherited
            .iter()
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.as_str())
    };
    let dir = match program.package.dir.as_str() {
        "" => tree.to_string(),
        dir => format!("{tree}/{dir}"),
    };
    let rest = value(LIBRARY_PATH).map_or_else(
        || {
            format!(
                "{}/lib:/usr/local/lib:/usr/lib",
                value("HOME").unwrap_or_default()
            )
        },
        str::to_string,
    );
    let Toolchain { sysroot, host } = toolchain;
    let library = format!("{artifacts}:{sysroot}/lib/rustlib/{host}/lib:{rest}");
    let mut found: Vec<(String, String)> = inherited
        .iter()
        .filter(|(name, _)| !own(name))
        .cloned()
        .collect();
    let manifest = format!("{dir}/Cargo.toml");
    found.push(("CARGO_MANIFEST_DIR".to_string(), dir));
    found.push(("CARGO_MANIFEST_PATH".to_string(), manifest));
    found.extend(program.package.variables.iter().cloned());
    if program.integration {
        found.extend(
            program
                .binaries
                .iter()
                .map(|(name, path)| (format!("CARGO_BIN_EXE_{name}"), path.clone())),
        );
    }
    found.push((LIBRARY_PATH.to_string(), library));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(name: &str, value: &str) -> (String, String) {
        (name.to_string(), value.to_string())
    }

    fn package() -> Package {
        Package {
            name: "p".to_string(),
            dir: "crates/p".to_string(),
            targets: Vec::new(),
            depends: Vec::new(),
            variables: vec![
                pair("CARGO_PKG_NAME", "p"),
                pair("CARGO_PKG_VERSION", "1.0.0"),
            ],
        }
    }

    fn toolchain_here() -> Toolchain {
        Toolchain {
            sysroot: "/r".to_string(),
            host: "aarch64-apple-darwin".to_string(),
        }
    }

    // spec: none - phase plan E0, 6.10, "The environment of a test": the
    // variables of the package, the binaries for an integration test and
    // the library path as `cargo test` of cargo 1.100.1 set them (read
    // from a unit test and an integration test of a probe crate); what
    // cargo set for the run's own program (`cargo xtask` is `cargo run`)
    // and the run's switch are not passed on.
    #[test]
    fn a_test_gets_the_variables_of_its_package_and_not_those_of_the_run() {
        let inherited = [
            pair("HOME", "/h"),
            pair("CARGO", "/r/bin/cargo"),
            pair("CARGO_MANIFEST_DIR", "/w/tools/xtask"),
            pair("CARGO_MANIFEST_PATH", "/w/tools/xtask/Cargo.toml"),
            pair("CARGO_PKG_NAME", "xtask"),
            pair("CARGO_PKG_DESCRIPTION", "x"),
            pair("CARGO_BIN_EXE_xtask", "/w/target/debug/xtask"),
            pair("CARGO_CRATE_NAME", "xtask"),
            pair("CARGO_PRIMARY_PACKAGE", "1"),
            pair("CARGO_BIN_NAME", "xtask"),
            pair("CARGO_TARGET_TMPDIR", "/w/target/tmp"),
            pair(LIBRARY_PATH, "/w/target/debug:/u/lib"),
            pair("FORGECHECK_MUTANT", "7"),
            pair("FORGECHECK_MUTANT_TRACE", "/t"),
            pair("PATH", "/bin"),
            pair("CARGO_HOME", "/h/.cargo"),
        ];
        let package = package();
        let binaries = [pair("p-bin", "/w/target/mutants/build/debug/p-bin")];
        let program = |integration| Program {
            package: &package,
            integration,
            binaries: &binaries,
        };
        let base = [
            pair("HOME", "/h"),
            pair("CARGO", "/r/bin/cargo"),
            pair("PATH", "/bin"),
            pair("CARGO_HOME", "/h/.cargo"),
            pair("CARGO_MANIFEST_DIR", "/m/tree/crates/p"),
            pair("CARGO_MANIFEST_PATH", "/m/tree/crates/p/Cargo.toml"),
            pair("CARGO_PKG_NAME", "p"),
            pair("CARGO_PKG_VERSION", "1.0.0"),
        ];
        let library = pair(
            LIBRARY_PATH,
            "/m/build/debug:/r/lib/rustlib/aarch64-apple-darwin/lib:/w/target/debug:/u/lib",
        );
        let unit = environment(
            &inherited,
            program(false),
            "/m/tree",
            "/m/build/debug",
            &toolchain_here(),
        );
        let mut wanted = base.to_vec();
        wanted.push(library.clone());
        assert_eq!(unit, wanted);
        let integration = environment(
            &inherited,
            program(true),
            "/m/tree",
            "/m/build/debug",
            &toolchain_here(),
        );
        let mut wanted = base.to_vec();
        wanted.push(pair(
            "CARGO_BIN_EXE_p-bin",
            "/w/target/mutants/build/debug/p-bin",
        ));
        wanted.push(library);
        assert_eq!(integration, wanted);
    }

    // spec: none - phase plan E0, 6.10, "The environment of a test": with
    // no library path to go on with, cargo 1.100.1 ends the one it sets
    // with `$HOME/lib:/usr/local/lib:/usr/lib`, the default of `dyld`
    // (seen in a test of a probe crate started with `env -i`); a package
    // at the root of the tree has the tree as its directory.
    #[test]
    fn without_a_library_path_the_default_of_dyld_ends_it() {
        let mut package = package();
        package.dir = String::new();
        let found = environment(
            &[pair("HOME", "/h")],
            Program {
                package: &package,
                integration: false,
                binaries: &[],
            },
            "/m/tree",
            "/m/build/debug",
            &toolchain_here(),
        );
        assert_eq!(
            found,
            [
                pair("HOME", "/h"),
                pair("CARGO_MANIFEST_DIR", "/m/tree"),
                pair("CARGO_MANIFEST_PATH", "/m/tree/Cargo.toml"),
                pair("CARGO_PKG_NAME", "p"),
                pair("CARGO_PKG_VERSION", "1.0.0"),
                pair(
                    LIBRARY_PATH,
                    "/m/build/debug:/r/lib/rustlib/aarch64-apple-darwin/lib:/h/lib:/usr/local/lib:/usr/lib"
                ),
            ]
        );
    }

    // spec: none - phase plan E0, 6.10, "The environment of a test": the
    // toolchain's library directories come from `rustc --print sysroot`
    // and the `host:` line of `rustc -vV` (output of rustc 1.100.1).
    #[test]
    fn the_toolchain_is_read_from_rustc() {
        let version = "rustc 1.100.1 (0000 2026-11-26)\nbinary: rustc\nhost: aarch64-apple-darwin\nrelease: 1.100.1\n";
        assert_eq!(
            toolchain(version, "/r\n"),
            Ok(Toolchain {
                sysroot: "/r".to_string(),
                host: "aarch64-apple-darwin".to_string(),
            })
        );
        assert_eq!(
            toolchain("rustc 1.100.1\n", "/r\n"),
            Err("rustc -vV printed no `host:` line".to_string())
        );
        assert_eq!(
            toolchain(version, "\n"),
            Err("rustc --print sysroot printed nothing".to_string())
        );
    }
}
