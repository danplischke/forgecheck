# Forgecheck

Forgecheck runs specification, dependency and Rust source checks from the root of a project. The CLI builds offline using Rust and the local workspace. Tested on Rust 1.100.1.

## Install

```sh
cargo install --path crates/cli --locked --offline
forgecheck --help
forgecheck --root ../my-project spec check
```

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

The example profiles in `examples/` show how to combine these checks with project-local commands. The composite GitHub Action accepts `root` and `tier`. Check out the trusted repository and install Rust with rustfmt and Clippy before running `danplischke/forgecheck@v0.2.0` or pin a commit. The runner needs read access to this private repository.

## Rust policy

Run `forgecheck lint` for all configured rules or select `lint unsafe` or `lint os`. Use repository-relative crate directories, with `.` for a root package. The scanner visits crates and tools, explicitly listed workspace members and local dependencies. Use explicit member paths for other directories.

- Unsafe `source` permits unsafe tokens only in the listed crates, each with a preceding safety comment. An empty allowlist denies unsafe code. Set `cite_tests` to require a named test in the comment.
- Unsafe `operations` checks safety comments on unsafe blocks and implementations. It accepts a list of exempt crate directories in `exempt`. Function declarations, function pointer types and unsafe attributes fall outside this check.
- Unsafe `strict` also checks crate-root attributes, workspace lint inheritance, source placement and dependencies on the test runtime. Test citations default to required.
- OS `modules` reports explicit standard library module paths and imports, including grouped imports, in Rust source and tests. Omit `only` to check every discovered crate. Use `exempt` to skip specified crates.
- OS `strict` enforces no_std confinement outside tools and exempt crates, along with checks on test clocks and blocking operations. It assumes the workspace layout in the strict profile.

These checks use Rust tokens. Macros, generated code and re-exports can obscure the eventual call target. Keep compiler lints and runtime tests in your tiers.

## Specification evidence

`forgecheck spec check` selects a checker from `spec-coverage/documents.tsv`.

- Section registries use document, text path, source and an optional fetched flag. They support Rust and Python citations. Add `--require-text` to fail when missing fetched text leaves quotes unchecked.
- Registries with a name and kind header support page and line references, document hashes, claims and Rust test citations. Use `forgecheck spec uncovered DOCUMENT` to inspect gaps.

A matching quote and test tag demonstrate traceability. Run the tests on each supported feature and target to establish execution. Review whether assertions cover the requirement and its edge cases.

## Dependency inventory

Run `forgecheck deps list > candidate.deps`. Review the output and copy approved lines to `forgecheck.deps`. Run `forgecheck deps check` to reject additions. An empty file permits only local packages inside the project.

The inventory uses Cargo metadata for one locked workspace, all features and no platform filter. It records external names, versions and sources, plus each local crate's direct dependencies by kind. A dependency approved as transitive still needs a direct entry to be used by a local crate. Review changed parent relationships separately and run the tool for each independent workspace.

## Extended checks and development

`forgecheck provenance` exposes the provenance scanner. The extended `forgecheck xtask` commands for benchmarks, mutation tests, fuzzing and platform orchestration still depend on specific workspace layouts, tools and policy tables. Use project-owned commands in tiers when those conventions differ.

```sh
cargo run --locked --offline -p forgecheck -- check --tier fast
FORGECHECK_FIXTURES=/path/to/reference-workspace cargo test --workspace -- --include-ignored
```

The second command includes the tests that require external project fixtures and reference documents. The default suite uses synthetic fixtures and bundled test vectors.

The source components are licensed under MIT OR Apache-2.0.
