//! `spec-coverage`: the specification-coverage gate. Phase plan E0, 2.6.
#![forbid(unsafe_code)]

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use spec_coverage::{DiskTree, cli};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (root, rest) = match cli::root(&arguments) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("spec-coverage: {error}");
            return ExitCode::from(2);
        }
    };
    let root = root.unwrap_or_else(|| ".".to_string());
    let outcome = cli::run(&rest, &DiskTree::new(&root));
    for (path, content) in &outcome.writes {
        let target = Path::new(&root).join(path);
        let written = target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&target, content));
        if let Err(error) = written {
            eprintln!("spec-coverage: {path}: {error}");
            return ExitCode::from(2);
        }
    }
    // A closed pipe is no reason to panic; the exit code stands.
    let _ = std::io::stdout().write_all(outcome.stdout.as_bytes());
    let _ = std::io::stderr().write_all(outcome.stderr.as_bytes());
    ExitCode::from(outcome.code)
}
