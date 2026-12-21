//! `provenance-scan`: the tripwire for code that resembles a reference
//! tree. Phase plan E0, 2.8 and 6.11.
#![forbid(unsafe_code)]

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use provenance_scan::cli;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let outcome = cli::run(&arguments, Path::new("."));
    // A closed pipe is no reason to panic; the exit code stands.
    let _ = std::io::stdout().write_all(outcome.stdout.as_bytes());
    let _ = std::io::stderr().write_all(outcome.stderr.as_bytes());
    ExitCode::from(outcome.code)
}
