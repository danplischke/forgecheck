//! `xtask`: the local gate of the project (`cargo xtask check`) and the
//! commands around it. Phase plan E0, section 2.1.
//!
//! Exit codes of every command: 0 = pass, 1 = findings, 2 = usage or
//! environment error. A gate never exits 0 when it could not run.
#![forbid(unsafe_code)]

pub mod bench;
pub mod bench_run;
pub mod cli;
pub mod data;
pub mod demo;
pub mod deplist;
pub mod deps;
pub mod each_commit;
pub use forgecheck_lints::error;
pub mod fontdata;
pub mod fuzz;
pub mod gate;
pub mod ledger;
pub use forgecheck_lints::lint_keys;
pub use forgecheck_lints::lint_os;
pub use forgecheck_lints::lint_unsafe;
pub mod linux;
pub mod load;
pub mod lock;
pub use forgecheck_lints::manifest;
pub mod mutants;
pub mod nightly;
pub mod pin;
pub mod process;
pub mod repo;
pub mod run;
pub mod spdx;
pub mod tiers;
pub use forgecheck_syntax::toml;
pub mod toolchain;
pub mod tree;
pub mod unsafe_runs;

/// Location of reference workspace integration fixtures.
#[cfg(test)]
pub fn fixture_root() -> &'static str {
    static ROOT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        std::env::var("FORGECHECK_FIXTURES")
            .expect("set FORGECHECK_FIXTURES to the reference workspace checkout")
    })
}
