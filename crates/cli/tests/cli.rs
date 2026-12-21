//! Exercise the installed interface from a separate workspace.
#![cfg(test)]
use std::{fs, path::Path, process::Command};

fn check(root: &Path, args: &[&str]) -> i32 {
    Command::new(env!("CARGO_BIN_EXE_forgecheck"))
        .arg("--root")
        .arg(root)
        .args(args)
        .output()
        .unwrap()
        .status
        .code()
        .unwrap()
}

#[test]
fn tiers_propagate_findings_and_reject_missing_steps() {
    let root = std::env::temp_dir().join(format!("forgecheck-tier-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("spec-coverage")).unwrap();
    fs::write(
        root.join("forgecheck.toml"),
        r#"[tiers]
fast = [["forgecheck","--version"]]
bad = [["forgecheck","spec","check"]]
empty = []
"#,
    )
    .unwrap();
    fs::write(root.join("spec-coverage/documents.tsv"), "invalid row\n").unwrap();
    assert_eq!(check(&root, &["check", "--tier", "fast"]), 0);
    assert_eq!(check(&root, &["check", "--tier", "bad"]), 1);
    assert_eq!(check(&root, &["check", "--tier", "empty"]), 2);
    assert_eq!(check(&root, &["check", "--tier", "missing"]), 2);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rust_policies_use_the_configured_crate_and_ignore_literals() {
    let root = std::env::temp_dir().join(format!("forgecheck-policy-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(root.join("crates/codec/src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/codec\"]",
    )
    .unwrap();
    fs::write(
        root.join("crates/codec/Cargo.toml"),
        "[package]\nname = \"codec\"\nversion = \"0.1.0\"",
    )
    .unwrap();
    let config = root.join("forgecheck.toml");
    let file = root.join("crates/codec/src/lib.rs");
    let rules = r#"[lint.unsafe]
mode = "source"
allow = ["crates/codec"]
[lint.os]
mode = "modules"
only = ["crates/codec"]
deny = ["fs"]
"#;
    fs::write(&config, rules).unwrap();
    fs::write(
        &file,
        "// std::fs::read\nconst X:&str=\"unsafe std::fs\";\n",
    )
    .unwrap();
    assert_eq!(check(&root, &["lint"]), 0);
    for source in [
        "use std::{fs as disk, io};",
        "use std::r#fs::*;",
        "fn f(){std /* gap */ ::fs::read(\"x\");}",
        "use std as platform;",
    ] {
        fs::write(&file, source).unwrap();
        assert_eq!(check(&root, &["lint", "os"]), 1, "{source}");
    }
    fs::write(&file, "unsafe fn f() {}").unwrap();
    assert_eq!(check(&root, &["lint", "unsafe"]), 1);
    fs::write(
        &file,
        "// SAFETY: caller provides a valid pointer.\nunsafe fn f() {}",
    )
    .unwrap();
    assert_eq!(check(&root, &["lint"]), 0);
    fs::write(
        &config,
        rules.replace("allow =", "cite_tests = true\nallow ="),
    )
    .unwrap();
    assert_eq!(check(&root, &["lint", "unsafe"]), 1);
    fs::write(&config, rules.replace("allow =", "typo =")).unwrap();
    assert_eq!(check(&root, &["lint"]), 2);
    fs::write(
        &config,
        rules.replace("only = [\"crates/codec\"]", "only = [\"missing\"]"),
    )
    .unwrap();
    assert_eq!(check(&root, &["lint", "os"]), 2);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn operations_check_distinguishes_function_types_from_unsafe_blocks() {
    let root = std::env::temp_dir().join(format!("forgecheck-operations-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname=\"core-test\"\nversion=\"0.1.0\"",
    )
    .unwrap();
    fs::write(
        root.join("forgecheck.toml"),
        "[lint.unsafe]\nmode=\"operations\"",
    )
    .unwrap();
    let file = root.join("src/lib.rs");
    fs::write(&file, "type F = unsafe fn();").unwrap();
    assert_eq!(check(&root, &["lint"]), 0);
    for source in [
        "fn f(){ unsafe /* comment */ {} }",
        "unsafe impl Send for S {}",
    ] {
        fs::write(&file, source).unwrap();
        assert_eq!(check(&root, &["lint"]), 1);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn extended_commands_require_explicit_build_support() {
    for (command, usage) in [("xtask", "cargo xtask"), ("provenance", "provenance-scan")] {
        let output = Command::new(env!("CARGO_BIN_EXE_forgecheck"))
            .args([command, "--invalid-command"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        let expected = if cfg!(feature = "extended") {
            usage
        } else {
            "--features extended"
        };
        assert!(diagnostic.contains(expected), "{diagnostic}");
    }
}

#[test]
fn default_build_excludes_historical_tools() {
    for package in ["forgecheck-engine", "forgecheck"] {
        let output = Command::new("cargo")
            .args([
                "tree",
                "--locked",
                "--offline",
                "--edges",
                "normal",
                "--prefix",
                "none",
                "-p",
                package,
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let tree = String::from_utf8(output.stdout).unwrap();
        for name in tree.lines().filter_map(|s| s.split_whitespace().next()) {
            assert!(!matches!(name, "xtask" | "provenance-scan"), "{tree}");
            if package == "forgecheck-engine" {
                assert_ne!(name, "forgecheck-lints", "{tree}");
            }
        }
    }
}

#[test]
fn unsafe_code_cannot_hide_in_a_target_module_or_symlink() {
    let base = std::env::temp_dir().join(format!("forgecheck-hidden-{}", std::process::id()));
    let root = base.join("root");
    fs::create_dir_all(root.join("src/target")).unwrap();
    fs::create_dir_all(root.join("crates/x/target")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname=\"hidden\"\nversion=\"0.1.0\"",
    )
    .unwrap();
    fs::write(
        root.join("forgecheck.toml"),
        "[lint.unsafe]\nmode=\"source\"\nallow=[]",
    )
    .unwrap();
    fs::write(root.join("src/lib.rs"), "").unwrap();
    let code = "pub fn f(){ unsafe {} }";
    // Real build output stays out of the scan.
    fs::write(root.join("crates/x/target/CACHEDIR.TAG"), "").unwrap();
    fs::write(root.join("crates/x/target/generated.rs"), code).unwrap();
    assert_eq!(check(&root, &["lint"]), 0);
    let module = root.join("src/target/mod.rs");
    fs::write(&module, code).unwrap();
    assert_eq!(check(&root, &["lint"]), 1);
    fs::write(&module, "").unwrap();
    assert_eq!(check(&root, &["lint"]), 0);
    #[cfg(unix)]
    {
        fs::write(base.join("outside.rs"), code).unwrap();
        std::os::unix::fs::symlink(base.join("outside.rs"), root.join("src/linked.rs")).unwrap();
        assert_eq!(check(&root, &["lint"]), 1);
    }
    fs::remove_dir_all(base).unwrap();
}
