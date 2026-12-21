//! Compiled by the engine and started by Cargo in one of two roles.
//!
//! As the target runner, record the environment Cargo gives a test binary
//! instead of running it. As the rustc wrapper, add coverage instrumentation
//! without replacing any flags the project configures.
use std::{env, ffi::OsString, fs, io, process};

fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let first = args.next().unwrap_or_default();
    if first == "--environment" {
        return record(args.next().unwrap_or_default());
    }
    let args: Vec<_> = args.collect();
    // A wrapper from the environment still runs, now inside this one.
    let mut command = match env::var_os("FORGECHECK_RUSTC_WRAPPER") {
        Some(wrapper) => {
            let mut command = process::Command::new(wrapper);
            command.arg(first);
            command
        }
        None => process::Command::new(first),
    };
    let version_query = args.first().is_some_and(|a| a == "-vV");
    command.args(args);
    if !version_query {
        command.arg("-Cinstrument-coverage");
    }
    process::exit(command.status()?.code().unwrap_or(1))
}

/// NUL cannot occur in a path, a name or a value. Values that are not UTF-8
/// are left out; the test inherits them from Forgecheck like any others.
fn record(binary: OsString) -> io::Result<()> {
    let mut data = binary.to_string_lossy().into_owned();
    for (name, value) in env::vars_os() {
        if let (Some(name), Some(value)) = (name.to_str(), value.to_str()) {
            data.push_str(&format!("\0{name}\0{value}"));
        }
    }
    let dir = env::current_exe()?.with_file_name("environment");
    fs::write(dir.join(process::id().to_string()), data)
}
