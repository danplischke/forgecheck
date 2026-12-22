# Forgecheck 0.10 compatibility policy

The 0.10 series is a prerelease. Patch updates preserve the public interfaces below. A change that requires callers to edit code, configuration or automation belongs in a later minor release with migration notes. Correctness fixes can reject evidence an earlier build accepted.

## Changes since 0.10.0

These changes belong in the next minor release. Rerun full verification on each target after upgrading.

- `forgecheck.toml` rejects unknown top-level sections. Correct the spelling or remove them.
- `verifier` needs an `independent` setting beside it. Set it to `true` to run the verifier or `false` to keep it off.
- Files behind symbolic links, and modules named `target` or `venv`, now count toward evidence and lints. A link to a directory that contains the workspace is an error.
- `check` exits 1 instead of 2 when the fast tier fails and `requirements.toml` exists. A tier that reaches itself through `--root`, a script or another project fails.
- Rust tests get the environment `cargo test` provides. Coverage builds keep configured compiler flags and use `target/forgecheck-coverage`.
- Requirements linked only to Python tests can pass with coverage or mutation enabled.
- A function that cannot be parsed for mutation leaves only the requirements that reach it incomplete. `verification.accept` records reviewed mutants.

## Command line

Keep the command forms in the [README](README.md), including the global `--root DIR` prefix and trailing `--json`. The default and extended binaries use the same requirement commands. Only the extended binary provides `xtask` and `provenance`. The historical tools' internal flags and diagnostic text are outside this compatibility policy.

| Exit | Meaning |
|---|---|
| 0 | The requested operation succeeded. Informational reports can include failed rows. |
| 1 | A gate failed, including incomplete evidence during verification. |
| 2 | Usage, configuration, workspace or execution error. Retry a busy workspace after the current operation finishes. |

For verification and native requirement checks, JSON output is an array in requirement ID order. A successful empty selection is `[]`. Each object contains the following fields.

| Field | Type |
|---|---|
| `id`, `description` | string |
| `source` | string or null |
| `status` | `verified`, `incomplete` or `failed` |
| `details` | array of diagnostic strings |

Treat diagnostic wording as human-readable. Ignore unknown JSON fields and object key ordering. A requirement command that cannot run emits an object with an `error` string. Other commands run under the JSON wrapper and return `exit_code`, `stdout` and `stderr`. Use the process exit code for gate decisions.

## Rust and test links

The supported Rust surface comprises `forgecheck_engine::run`, `Request`, `Report`, `Row`, `Status` and its labels. The engine returns an operational error separately from a report with a failed gate. Keep the process working directory and environment stable during a request. Run independent roots in separate processes.

Existing `#[forgecheck::verifies("ID")]`, Rust comment links, Python decorators, native registry fields and documented verification settings remain supported. Run Python with assertions enabled. Optimized interpreters return incomplete evidence.

## Evidence lifecycle

Refresh evidence on each target after any version change. Local record files, scope hashes and internal parser APIs are implementation details. Preserve regression baselines and the native registry marker across CI runs. Only import evidence produced by trusted hosts.

Verification holds an exclusive filesystem lock while capturing and publishing evidence. Reports take a shared lock when the lock file exists. Lock contention fails promptly. The operating system releases the lock on process exit. Leave `target/forgecheck/workspace.lock` in place. The lock coordinates cooperating engine requests on a filesystem that supports file locking. It does not serialize arbitrary external tools or custom tier commands. Each record is published atomically, and interrupted runs can leave incomplete records.

The CLI and Rust API contract tests live in [verification.rs](crates/cli/tests/verification.rs) and [api.rs](crates/engine/tests/api.rs). Native runtime checks and cross-target compilation are separate validation steps.
