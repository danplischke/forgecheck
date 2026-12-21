# Forgecheck

Forgecheck runs specification, dependency and Rust source checks from the root of a project. The CLI builds offline using Rust and the local workspace. Tested on Rust 1.100.1.

See the [0.10 compatibility policy](COMPATIBILITY.md) for the public Rust API, CLI output, exit codes and upgrade behavior.

## Install

```sh
cargo install --path crates/cli --locked --offline
forgecheck --help
forgecheck --root ../my-project spec check
```

The default build includes requirement verification, coverage, mutation testing, spec checks, dependency inventory, Rust lints and project tiers. Starting with v0.9, install the extended build if your tiers call `forgecheck xtask` or `forgecheck provenance`.

```sh
cargo install --path crates/cli --locked --offline --features extended
```

Both archives contain a binary named `forgecheck`. Choose one per installation. Rerun verification on each target after upgrading.

## Using the engine from Rust

`forgecheck-engine` owns requirement discovery, execution, evidence and policy. Its public API returns typed rows and a gate outcome. The CLI handles arguments, presentation and process exit codes. The shared `forgecheck-syntax` crate provides TOML parsing and Rust expressions. Workspace lint rules live in `forgecheck-lints`. The engine has no dependency on the lint crate or extended commands.

For a local checkout, add `forgecheck-engine = { path = "../forgecheck/crates/engine" }` under dependencies. Run from the trusted workspace root. The current directory and environment are process-wide, so use separate processes to work on different roots concurrently.

```rust
use forgecheck_engine::{Request, run};

fn main() -> Result<(), String> {
    let report = run(Request::Verify(Some("REQ-427")))?;
    for row in report.rows {
        println!("{} {}", row.id, row.status.label());
    }
    for message in report.diagnostics {
        eprintln!("{message}");
    }
    if report.failed {
        return Err("verification failed".into());
    }
    Ok(())
}
```

An operational error returns `Err`. A failed gate returns `Ok` with `failed = true`. Inspect row statuses for informational requests such as `Request::Report`. Failure diagnostics stay in memory and are excluded from saved evidence.

## Reading a result

A verified requirement passed its configured checks. A test can exercise unrelated code and detect every mutation there. Review the assertions against the actual claim, particularly on the first run. For critical behavior add an independent oracle. Use full `verify` to gate execution. `report` is informational except for configured regressions.

## Verify a requirement

Run the checked-in example from the Forgecheck checkout.

```sh
forgecheck --root examples/range check
forgecheck --root examples/range explain REQ-427 --json
```

For your own project, put the claims in `requirements.toml`. IDs and descriptions are required. The optional source can be a private reference.

```toml
[[requirement]]
id = "REQ-427"
description = "Reject reversed ranges."
source = "Range rules, section 2"
```

Add the local macro as a development dependency, adjusting the path to your checkout.

```toml
[dev-dependencies]
forgecheck = { package = "forgecheck-macros", path = "../forgecheck/crates/macros" }
```

```rust
#[forgecheck::verifies("REQ-427")]
#[test]
fn rejects_reversed_ranges() {
    assert!(!valid(10, 5));
}
```

List multiple IDs as separate string literals. The attribute validates IDs and leaves the function and harness intact. Keep the fully qualified spelling. The runner reads Rust tokens and matches source locations and module names against compiled libtest names. An adjacent `// spec: REQ-427` above the test attributes provides the same link without a macro dependency. Custom harnesses, generated tests and nonstandard module layouts may require an adapter.

The dependency inventory rejects paths outside the checked workspace, including the sibling checkout above. Use the comment syntax in projects that enforce a local-only inventory, or vendor the macro and core crates inside the project.

Python users can add `adapters/python` to their import path and apply `@forgecheck.verifies("REQ-427")` above a test. The CLI embeds this module, discovers decorators with Python's AST and executes synchronous test functions and unittest methods in separate processes. Set `PYTHON` to the desired interpreter. The default is `python` on Windows and `python3` elsewhere. Optimized interpreters disable assertions and produce incomplete evidence. Tests that require pytest fixtures need a separate runner.

| Command | Behavior |
|---|---|
| `check` | Run the configured fast tier and verify all rows in requirements.toml when present. Explicit tiers run only their listed commands. |
| `verify [ID]` | Rerun a single requirement or every requirement. |
| `verify --impacted` | Rerun likely affected, missing, incomplete or failing rows on this host. |
| `explain ID` | Show saved evidence including observed source lines. |
| `report` | Summarize all current results. |
| `impact` | Preview likely reruns across all configured targets. |
| `next` | Show the first incomplete or failing row in ID order. |

Append `--json` for machine output. Requirement commands return an array. Other checks return an object with the exit code and captured streams. Verification exits 0 when all required evidence passes, 1 for failed or incomplete evidence, and 2 for setup or input errors. A failed test outranks missing evidence. Ignored, disabled, ambiguous and unlinked tests leave a requirement incomplete.

With an existing TSV registry and no requirements.toml, `verify ID` reads tested rows and Rust citations directly. Run `spec check` separately to validate the source registry. Evidence refers to the source file and row so quotations stay in the original repository. File-level, non-libtest and Python comment citations can require manual reconciliation.

## Evidence integrity

A verification pass runs each distinct linked test once and shares that observation and coverage with its requirements. Requirements targeting the same Cargo package set share a mutation workspace and baseline. Forgecheck builds each covered mutation once per group and runs each needed test at most once against that change. Each requirement receives credit only from its own linked tests. Independent verifiers still run per requirement.

The Rust coverage and impact checks share an in-memory function index for the current invocation. Native and section-based registries discover Rust links during fingerprinting. Numbered registries retain their range-aware citation parser. All three normalize duplicate links before execution. Rust tests with competing source definitions under the same qualified name in one file are incomplete, even if only one variant compiled. Python checks the decorated function against its original source location. Wrappers that substitute another callable can be rejected.

Forgecheck stores structured JSON in the existing per-target records. Rerun full verification on each target after upgrading. Existing regression baselines remain in use. Preserve `target/forgecheck/native-registry` with the baselines in CI. Once the marker exists, deleting `requirements.toml` fails the gate. When intentionally migrating away from the native registry, review and archive the marker and baseline together. For a clean checkout, `prevent_regression = true` requires a native or legacy registry.

Local evidence tracks the target, compiler and Cargo versions for Rust, Python interpreter identity for linked Python tests, common build flags and simple literal Rust `env!` and `option_env!` references. Use `environment = ["APP_MODE"]` under `[verification]` to track additional non-sensitive runtime inputs. Values contribute to a digest. Imported target records must match their target directory, but only the producing machine can check its environment. Treat records as trusted local artifacts.

## Verify the verifier

The intentionally defective [range fixture](examples/verifier) exercises the installed CLI. Run these commands from the Forgecheck root.

```sh
forgecheck --root examples/verifier check
cargo test --locked --offline -p forgecheck --test verification -- --include-ignored
```

The first command should exit 1. BOUNDARY passes. UNTESTED, VACUOUS, IGNORED and DISABLED should be incomplete. WEAK passes an ordinary execution but misses a boundary mutation. The second command runs isolated variants including that mutation and requires matching LLVM tools. It should exit 0.

Empty bodies and simple constant-only assertions earn incomplete evidence even if their harness reports success. This is a conservative source check. Assertions hidden inside helpers or macros still need review. The Python adapter also checks that unittest reached its completion marker.

With coverage enabled, every linked Rust test must reach implementation code. With regression prevention enabled as well, Forgecheck remembers the set of observed file and function names per requirement and target. A later run with no overlap is incomplete. A first run has no baseline for comparison. Shared helpers can hide an unrelated change, and moving or renaming all relevant functions can require baseline review. After reviewing such a change, archive the corresponding record under `target/forgecheck/previously-verified` outside that directory and rerun verification.

## Optional evidence

Rust tests get the environment `cargo test` would give them, including `[env]` settings, but a configured target `runner` is not used. Execution alone is the default. Add only the checks you need to `forgecheck.toml`. Unknown sections are errors, and so is a `verifier` without an `independent` setting.

```toml
[verification]
coverage = true
mutation = true
independent = true
verifier = ["python3", "scripts/reference.py"]

[platforms]
targets = ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"]

[policy]
prevent_regression = true
```

- Coverage requires llvm-cov and llvm-profdata matching rustc. Set `LLVM_BIN` to the tools directory. Forgecheck collects LLVM line hits for linked Rust tests, excluding recognized test bodies. Hits indicate reachability and can include unrelated helpers. Instrumented builds use `target/forgecheck-coverage` and keep the compiler flags from Cargo's configuration. A `rustc-wrapper` set in a configuration file is bypassed for those builds, while one in `RUSTC_WRAPPER` still applies.
- Coverage and mutation do not measure Python tests. A requirement with only Python links can pass on execution alone, and its details say so. A requirement with any Rust link still needs both.
- Mutation implies coverage. In a disposable sibling copy, Forgecheck changes one operator at a time on covered Rust implementation lines and reruns the linked tests. This needs permission to create the sibling directory and space for a second build. Use a disposable checkout for projects with sensitive local data or external side effects.
- The verifier receives the requirement ID as its last argument. Exit 0 records a pass, 77 records incomplete evidence and other exits record failure. The project is responsible for the verifier's independence.
- Run verification natively on each listed target. Each run writes records to `target/forgecheck/<host>/`. Assemble those directories from trusted runs in the same checkout before reporting. A missing target leaves verification incomplete. For Python-only projects the host key is architecture-OS. Records are local files and have no signatures.
- The regression policy remembers verified IDs in `target/forgecheck/previously-verified`. Preserve this directory between CI runs. A report fails when an established result is lost. Removing an established requirement requires an explicit baseline update.

A workspace fingerprint invalidates results conservatively when project files change. The native registry tracks each ID and description individually, so editing only a source locator preserves execution results. Build output, Git metadata, common virtual environments and caches are excluded. A nested directory named `target` or `venv` is excluded only if it holds the markers of real build output or a virtual environment, since both are valid module names. Files behind symbolic links are tracked by content, but linked tests must be in regular files. Links into build output are excluded, and a link to a directory that contains the workspace is an error. External dependencies outside the checkout, runner configuration outside the repository and remote services can change independently. Rerun verification after environmental changes.

### Picking tests after a change

Enable `coverage = true` under `[verification]` and run `forgecheck verify` once. After editing code, use `forgecheck impact` to preview the requirements and `forgecheck verify --impacted` for a local feedback run. Append `--json` to either command. An empty selection prints `[]` in JSON mode and runs no tests.

For each verified Rust requirement and target, Forgecheck fingerprints the linked test bodies and whole functions reached by LLVM coverage, including helpers. Editing a shared function selects every requirement that reached it. Editing another body in the same file can leave those requirements out, even when line numbers shift. Files with direct `line!` or `column!` calls invalidate broadly to account for position changes. Each record retains its own starting point across partial runs.

Changes outside function bodies, including signatures, imports, build scripts, configuration and dependency files, trigger broad reverification. Missing, failing and incomplete records are retried. Without usable coverage, with Python links or with an independent verifier, workspace changes trigger the full fallback for those rows.

Treat this as a local estimate. Compile-time dependencies, generated code and unobserved execution paths can escape coverage. Skipping a row leaves its evidence untouched, so `report`, `explain` and `next` can still show stale results even when `impact` is empty. Use full `verify` or the default `check` for a release gate.

### Reading mutation results

Each supported site gets one replacement. Comparisons move the equality boundary or invert equality. Logical operators swap `&&` and `||`, and unary `!` is removed. Arithmetic, bitwise and shift operators also change, for example `+` to `-`, `&` to `|` and `<<` to `>>`. Forgecheck parses expressions and preserves operand grouping. It skips macro arguments, types and patterns.

A result such as `survived src/lib.rs:8:14 + -> -` means the linked tests passed with subtraction at line 8, column 14. Check whether a different input would distinguish the two operations. Equivalent changes can survive, and coverage is measured per line, so a short-circuited expression can appear on a covered line.

Any survivor fails verification unless you accept it. Only conclusive runs enter the detected fraction. An unbuildable change, timeout or abnormal exit leaves evidence incomplete unless another change survived. Having no supported sites also leaves evidence incomplete. So does a covered function that Forgecheck cannot parse, reported as `not mutated`, but only for the requirements that reach it.

Some changes cannot be detected because they never alter the result. Review such a change, then copy the ID from the report into `forgecheck.toml` with the reason.

```toml
[[verification.accept]]
id = "0123456789abcdef"
reason = "Both branches return the limit at the boundary."
```

This also covers changes that cannot be built or do not finish. Accepted changes and their reasons stay in the report. The ID depends on the file and the full text of the function, including its attributes and doc comments, so editing the function requires a new review while moving it within the file does not. Changes in code the function calls are not tracked. IDs that no longer match have no effect.

## Quality gates

Put a `forgecheck.toml` in your project. Run `forgecheck check --tier fast` to execute each argument array in order. A failure stops the tier. The name `forgecheck` resolves to the running executable. Other programs run directly in the project directory. Only run tiers from a trusted checkout.

```toml
[tiers]
fast = [
  ["forgecheck", "lint"],
  ["forgecheck", "deps", "check"],
  ["cargo", "fmt", "--all", "--check"],
]
commit = [
  ["forgecheck", "spec", "check", "--require-text"],
  ["cargo", "test", "--workspace", "--locked"],
]

[lint.unsafe]
mode = "source"
allow = ["crates/platform"]
cite_tests = true

[lint.os]
mode = "modules"
only = ["crates/codec"]
deny = ["fs", "process"]
```

The example profiles in `examples/` show how to combine these checks with project-local commands. The composite GitHub Action accepts `root`, `tier` and `extended`. Set `extended: "true"` for tiers using the optional commands. Check out the trusted repository and install Rust with rustfmt and Clippy before running `danplischke/forgecheck@v0.10.0` or pin a commit. The runner needs read access to this private repository.

## Rust policy

Run `forgecheck lint` for all configured rules or select `lint unsafe` or `lint os`. Use repository-relative crate directories, with `.` for a root package. The scanner visits crates and tools, explicitly listed workspace members and local dependencies. Use explicit member paths for other directories.

- Unsafe `source` permits unsafe tokens only in the listed crates, each with a preceding safety comment. An empty allowlist denies unsafe code. Set `cite_tests` to require a named test in the comment.
- Unsafe `operations` checks safety comments on unsafe blocks and implementations. It accepts a list of exempt crate directories in `exempt`. Function declarations, function pointer types and unsafe attributes fall outside this check.
- Unsafe `strict` also checks crate-root attributes, workspace lint inheritance, source placement and dependencies on the test runtime. Test citations default to required.
- OS `modules` reports explicit standard library module paths and imports, including grouped imports, in Rust source and tests. Omit `only` to check every discovered crate. Use `exempt` to skip specified crates.
- OS `strict` enforces no_std confinement outside tools and exempt crates, along with checks on test clocks and blocking operations. It assumes the workspace layout in the strict profile.

These checks use Rust tokens. They follow symbolic links and skip build output by the same rules as verification. Macros, generated code and re-exports can obscure the eventual call target. Keep compiler lints and runtime tests in your tiers.

## Specification evidence

`forgecheck spec check` selects a checker from `spec-coverage/documents.tsv`.

- Section registries use document, text path, source and an optional fetched flag. They support Rust and Python citations. Add `--require-text` to fail when missing fetched text leaves quotes unchecked.
- Registries with a name and kind header support page and line references, document hashes, claims and Rust test citations. Use `forgecheck spec uncovered DOCUMENT` to inspect gaps.

A matching quote and test tag demonstrate traceability. Run the tests on each supported feature and target to establish execution. Review whether assertions cover the requirement and its edge cases.

## Dependency inventory

Run `forgecheck deps list > candidate.deps`. Review the output and copy approved lines to `forgecheck.deps`. Run `forgecheck deps check` to reject additions. An empty file permits only local packages inside the project.

The inventory uses Cargo metadata for one locked workspace, all features and no platform filter. It records external names, versions and sources, plus each local crate's direct dependencies by kind. A dependency approved as transitive still needs a direct entry to be used by a local crate. Review changed parent relationships separately and run the tool for each independent workspace.

## Measuring shared execution

Build the release binary, install LLVM tools matching rustc and run the benchmark from the checkout.

```sh
cargo build --release --locked --offline -p forgecheck
python3 benchmarks/shared.py target/release/forgecheck
python3 benchmarks/shared.py target/release/forgecheck --coverage-only --rows 100
```

The benchmark warms the build, times three complete verification runs and checks the evidence count. It measures reuse when requirements share a test. Projects with disjoint tests or different Cargo package sets will see different costs. Tests must tolerate sharing a workspace. Run individual requirements separately if they depend on mutable state.

## Extended checks and development

With `--features extended`, `forgecheck provenance` exposes the provenance scanner. The extended `forgecheck xtask` commands for benchmarks, mutation tests, fuzzing and platform orchestration still depend on specific workspace layouts, tools and policy tables. Use project-owned commands in tiers when those conventions differ.

```sh
cargo run --locked --offline -p forgecheck -- check --tier fast
FORGECHECK_FIXTURES=/path/to/reference-workspace cargo test --workspace -- --include-ignored
```

The second command includes the tests that require external project fixtures and reference documents. The default suite uses synthetic fixtures and bundled test vectors.

The source components are licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
