//! `cargo xtask`: the local gate. Phase plan E0, 2.1.
#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    ExitCode::from(xtask::run::run(&arguments))
}
