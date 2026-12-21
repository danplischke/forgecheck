//! The pool's side of `testrt-limit serve`: one limiter per worker, one
//! request line in and one answer line out per test. Phase plan E0, 6.10,
//! "Mutant runs"; the protocol is that of A19a sub-step 4a.

use super::environment::RUN;
use super::outcome::{self, Answer};
use crate::gate::json_string;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdout, Command, Stdio};

/// The limiter's program from the root of the repository: built from the
/// untouched checkout into the ordinary target directory, never from the
/// rewritten tree, so it holds no mutant (plan 6.10).
pub const PROGRAM: &str = "target/release/testrt-limit";

/// One test to run, as `testrt-limit serve` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Returned with the answer; the test never sees it.
    pub token: String,
    /// The program.
    pub program: String,
    /// Its arguments.
    pub args: Vec<String>,
    /// Its working directory.
    pub dir: String,
    /// Its whole environment.
    pub env: Vec<(String, String)>,
    /// The file its standard output goes to.
    pub stdout: String,
    /// The file its standard error goes to.
    pub stderr: String,
    /// The CPU time it may use, in milliseconds.
    pub cpu_ms: u64,
    /// The wall time it may take, in milliseconds.
    pub wall_ms: u64,
    /// The footprint its tree may have, in MiB.
    pub mem_mib: u64,
    /// The wall time after which a tree below `block_ppm` is blocked, in
    /// milliseconds.
    pub block_ms: u64,
    /// The CPU rate floor of its tree, in CPU time per million of wall
    /// time; 0 checks nothing.
    pub block_ppm: u64,
}

/// The line of `request`, without the newline.
pub fn line(request: &Request) -> String {
    let list = |items: Vec<String>| format!("[{}]", items.join(","));
    let args = list(request.args.iter().map(|arg| json_string(arg)).collect());
    let env = list(
        request
            .env
            .iter()
            .map(|(name, value)| format!("[{},{}]", json_string(name), json_string(value)))
            .collect(),
    );
    format!(
        "{{\"token\":{},\"program\":{},\"args\":{args},\"dir\":{},\"env\":{env},\
         \"stdout\":{},\"stderr\":{},\"cpu_ms\":{},\"wall_ms\":{},\"mem_mib\":{},\"block_ms\":{},\"block_ppm\":{}}}",
        json_string(&request.token),
        json_string(&request.program),
        json_string(&request.dir),
        json_string(&request.stdout),
        json_string(&request.stderr),
        request.cpu_ms,
        request.wall_ms,
        request.mem_mib,
        request.block_ms,
        request.block_ppm,
    )
}

/// A running `testrt-limit serve`.
#[derive(Debug)]
pub struct Limiter {
    child: Child,
    output: BufReader<ChildStdout>,
}

impl Limiter {
    /// Starts `program serve` with `args` and the environment `inherited`
    /// without the run's `FORGECHECK_MUTANT*` variables, which the limiter
    /// gets per test only.
    ///
    /// # Errors
    ///
    /// The program cannot be started.
    pub fn start(
        program: &str,
        args: &[String],
        inherited: &[(String, String)],
    ) -> Result<Limiter, String> {
        let mut child = Command::new(program)
            .args(args)
            .env_clear()
            .envs(
                inherited
                    .iter()
                    .filter(|(name, _)| !name.starts_with(RUN))
                    .cloned(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| format!("cannot start the limiter {program}: {error}"))?;
        let (true, Some(output)) = (child.stdin.is_some(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("the limiter {program} has no pipes"));
        };
        Ok(Limiter {
            child,
            output: BufReader::new(output),
        })
    }

    /// Sends `request` and reads the answer.
    ///
    /// # Errors
    ///
    /// The limiter cannot be written to, ends without an answer, answers
    /// a line that is no answer or one for another token; each stops the
    /// run (plan 6.10).
    pub fn ask(&mut self, request: &Request) -> Result<Answer, String> {
        let token = &request.token;
        let sent = match self.child.stdin.as_mut() {
            Some(input) => writeln!(input, "{}", line(request)).and_then(|()| input.flush()),
            None => Ok(()),
        };
        let mut answer = Vec::new();
        let read = self.output.read_until(b'\n', &mut answer);
        if matches!(read, Ok(0)) {
            return Err(format!(
                "the limiter ended without an answer for the test {token:?}"
            ));
        }
        read.and(sent)
            .map_err(|error| format!("the limiter failed on the test {token:?}: {error}"))?;
        let wrong = |error: String| format!("the limiter's answer for the test {token:?}{error}");
        match outcome::answer(&answer).map_err(|error| wrong(format!(": {error}")))? {
            Answer::Report(report) if report.token != *token => {
                Err(wrong(format!(" names the test {:?}", report.token)))
            }
            Answer::Fault {
                token: named,
                message,
            } if named != *token => Err(wrong(format!(" names the test {named:?}: {message}"))),
            answer => Ok(answer),
        }
    }
}

impl Drop for Limiter {
    /// Reaps the limiter; `wait` first closes its input, on which it
    /// exits.
    fn drop(&mut self) {
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: none - the request of `testrt-limit serve` (phase plan E0,
    // 6.10, as built in A19a sub-step 4a): one JSON object per line with
    // `token`, `program`, `args`, `dir`, `env` as `[name, value]` pairs,
    // `stdout`, `stderr`, `cpu_ms`, `wall_ms` and `mem_mib`; strings
    // escaped as JSON requires (RFC 8259, 7: quotation mark, reverse
    // solidus and the control characters).
    #[test]
    fn a_request_is_one_line_of_json() {
        let request = Request {
            token: "7".to_string(),
            program: "/b/p".to_string(),
            args: vec!["--exact".to_string(), "a::\"b\"".to_string()],
            dir: "/t/p".to_string(),
            env: vec![
                ("A".to_string(), "x\ny".to_string()),
                ("B".to_string(), "c:\\d".to_string()),
            ],
            stdout: "/o/7.out".to_string(),
            stderr: "/o/7.err".to_string(),
            cpu_ms: 200,
            wall_ms: 1000,
            mem_mib: 256,
            block_ms: 450,
            block_ppm: 66_667,
        };
        assert_eq!(
            line(&request),
            "{\"token\":\"7\",\"program\":\"/b/p\",\"args\":[\"--exact\",\"a::\\\"b\\\"\"],\
             \"dir\":\"/t/p\",\"env\":[[\"A\",\"x\\u000ay\"],[\"B\",\"c:\\\\d\"]],\
             \"stdout\":\"/o/7.out\",\"stderr\":\"/o/7.err\",\"cpu_ms\":200,\"wall_ms\":1000,\
             \"mem_mib\":256,\"block_ms\":450,\"block_ppm\":66667}"
        );
        let empty = Request {
            args: Vec::new(),
            env: Vec::new(),
            ..request
        };
        assert!(line(&empty).contains("\"args\":[],\"dir\":\"/t/p\",\"env\":[],"));
    }

    // spec: none - phase plan E0, 6.10: the limiter is built from the
    // untouched checkout into the ordinary target directory; "a unit test
    // holds that the path the pool uses lies outside
    // `target/mutants/build`"; it lies outside all of `target/mutants`.
    #[test]
    fn the_limiter_lies_outside_the_mutated_build() {
        assert_eq!(PROGRAM, "target/release/testrt-limit");
        assert!(!PROGRAM.starts_with(&format!("{}/", super::super::drive::WORK)));
    }

    // spec: none - the limiter of `testrt-limit serve` (phase plan E0,
    // 6.10, as built in A19a sub-step 4a): it gets the environment without
    // the run's `FORGECHECK_MUTANT*` variables; a report or a fault for the
    // test asked about is its answer, one that names another test stops
    // the run; dropping it reaps it.
    #[test]
    fn the_limiter_answers_for_the_test_asked_and_is_reaped() {
        let script = r#"read l; printf '{"token":"t","exit":0,"signal":null,"limit":null,"cpu_us":1,"tree_cpu_us":2,"wall_us":3,"peak":4,"processes":[]}\n'
read l; printf '{"token":"t","fault":"%s %s"}\n' "$A" "${FORGECHECK_MUTANT_X-none}"
read l; printf '{"token":"u","fault":"m"}\n'
read l"#;
        let args = ["-c".to_string(), script.to_string()];
        let inherited = [
            ("A".to_string(), "a".to_string()),
            ("FORGECHECK_MUTANT_X".to_string(), "x".to_string()),
        ];
        let mut limiter =
            Limiter::start("/bin/sh", &args, &inherited).unwrap_or_else(|e| panic!("{e}"));
        let request = Request {
            token: "t".to_string(),
            program: "p".to_string(),
            args: Vec::new(),
            dir: "d".to_string(),
            env: Vec::new(),
            stdout: "o".to_string(),
            stderr: "e".to_string(),
            cpu_ms: 1,
            wall_ms: 1,
            mem_mib: 1,
            block_ms: 1,
            block_ppm: 0,
        };
        match limiter.ask(&request) {
            Ok(Answer::Report(report)) => {
                assert_eq!((report.token.as_str(), report.peak), ("t", 4));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            limiter.ask(&request),
            Ok(Answer::Fault {
                token: "t".to_string(),
                message: "a none".to_string()
            })
        );
        assert_eq!(
            limiter.ask(&request),
            Err("the limiter's answer for the test \"t\" names the test \"u\": m".to_string())
        );
        let pid = limiter.child.id().to_string();
        drop(limiter);
        // `kill -0` finds a process that is not yet reaped, a zombie too;
        // `/bin/ps` is setuid and not permitted under the mutation run.
        let probe = Command::new("/bin/sh")
            .args(["-c", "kill -0 \"$1\"", "sh", &pid])
            .output()
            .unwrap_or_else(|e| panic!("{e}"));
        let said = String::from_utf8_lossy(&probe.stderr);
        assert!(
            !probe.status.success() && said.contains("No such process"),
            "process {pid}: {said}"
        );
    }
}
