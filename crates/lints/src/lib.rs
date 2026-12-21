#![forbid(unsafe_code)]
//! Rust workspace source policies and manifest inspection.
pub mod error;
pub mod lint_keys;
pub mod lint_os;
pub mod lint_unsafe;
pub mod manifest;
pub mod process;
use forgecheck_syntax::toml;

/// Location of reference workspace integration fixtures.
#[cfg(test)]
pub fn fixture_root() -> &'static str {
    static ROOT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        std::env::var("FORGECHECK_FIXTURES")
            .expect("set FORGECHECK_FIXTURES to the reference workspace checkout")
    })
}
