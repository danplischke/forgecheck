//! Test the public commands against small independent projects.
#![cfg(test)]
use std::{fs, path::PathBuf, process::Command};

struct Project(PathBuf);
impl Project {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fc-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let project = Self(dir);
        project.write(
            "requirements.toml",
            "[[requirement]]\nid='R1'\ndescription='range check'\nsource='optional'\n",
        );
        project
    }
    fn write(&self, file: &str, text: &str) {
        fs::write(self.0.join(file), text).unwrap()
    }
    fn run(&self, args: &[&str], code: i32) -> String {
        let result = Command::new(env!("CARGO_BIN_EXE_forgecheck"))
            .current_dir(&self.0)
            .args(args)
            .env("CARGO_NET_OFFLINE", "true")
            .env_remove("CARGO_TARGET_DIR")
            .output()
            .unwrap();
        assert_eq!(
            result.status.code(),
            Some(code),
            "{args:?}: {} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    }
    fn rust(&self) {
        let macros = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../macros")
            .canonicalize()
            .unwrap();
        self.write(
            "Cargo.toml",
            &format!(
                r#"[package]
name = "fixture"
edition = "2024"
version = "0.1.0"
[dev-dependencies]
forgecheck = {{package = "forgecheck-macros", path = '{}'}}
"#,
                macros.display()
            ),
        );
        fs::create_dir(self.0.join("src")).unwrap();
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const RUST: &str = r#"pub fn valid(a:u64,b:u64)->bool {
    a <= b
}
#[cfg(test)]
mod tests {
    #[forgecheck::verifies("R1")]
    #[test]
    fn boundary(){assert!(super::valid(2,2));}
}
"#;

#[test]
fn rust_evidence_tracks_execution_and_freshness() {
    let p = Project::new("rust");
    p.rust();
    p.write("src/lib.rs", RUST);
    assert!(p.run(&["check"], 0).contains("tests::boundary: verified"));
    assert_eq!(p.run(&["next", "--json"], 0).trim(), "[]");
    p.write(
        "requirements.toml",
        "[[requirement]]\nid='R1'\ndescription='range check'\nsource='new page'\n",
    );
    assert!(p.run(&["report"], 0).contains("verified"));
    p.write("src/lib.rs", &RUST.replace("2,2", "3,2"));
    assert!(p.run(&["impact"], 0).contains("stale evidence"));
    assert!(p.run(&["verify", "R1"], 1).contains("failed"));
    p.write(
        "src/lib.rs",
        &RUST.replace("#[test]", "#[ignore]\n    #[test]"),
    );
    assert!(p.run(&["check"], 1).contains("incomplete"));
    p.write(
        "src/lib.rs",
        &RUST.replace("#[test]", "#[cfg(any())]\n    #[test]"),
    );
    assert!(p.run(&["check"], 1).contains("missing or ambiguous"));
    p.write("src/lib.rs", &RUST.replace("R1", "unknown"));
    p.run(&["check"], 2);
    p.write(
        "src/lib.rs",
        &RUST.replace("#[forgecheck::verifies(\"R1\")]", "// spec: R1"),
    );
    p.run(&["check"], 0);
}

#[test]
fn python_results_and_matrix() {
    let p = Project::new("python");
    p.write(
        "test_range.py",
        "import forgecheck\n@forgecheck.verifies('R1')\ndef test_range():\n    assert min(1, 2) == 1\n",
    );
    let result = p.run(&["check", "--json"], 0);
    testkit::json::parse(result.as_bytes()).unwrap();
    p.write(
        "forgecheck.toml",
        "[verification]\nindependent=true\nverifier=['python3','-c','import sys; sys.exit(77)']\n",
    );
    assert!(p.run(&["check"], 1).contains("incomplete"));
    p.write(
        "forgecheck.toml",
        &format!(
            "[platforms]\ntargets=['{}-{}','missing-host']\n",
            std::env::consts::ARCH,
            std::env::consts::OS
        ),
    );
    assert!(p.run(&["check"], 1).contains("missing-host: incomplete"));
    assert!(p.run(&["impact"], 0).contains("missing-host: incomplete"));
    assert_eq!(p.run(&["verify", "--impacted", "--json"], 0).trim(), "[]");
    p.write("test_range.py","import forgecheck, unittest\nclass Case(unittest.TestCase):\n    @forgecheck.verifies('R1')\n    def test_range(self):\n        self.fail()\n");
    assert!(p.run(&["verify", "R1"], 1).contains("failed"));
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn mutation_evidence_needs_a_discriminating_test() {
    let p = ranges("mutation");
    p.write("forgecheck.toml", "[verification]\nmutation=true\n");
    assert!(p.run(&["verify", "BOUNDARY"], 0).contains("1/1 detected"));
    let result = p.run(&["verify", "WEAK"], 1);
    assert!(
        result.contains("WEAK  failed") && result.contains("survived"),
        "{result}"
    );
    assert_eq!(fs::read_to_string(p.0.join("src/lib.rs")).unwrap(), FIXTURE);
}

const FIXTURE: &str = include_str!("../../../examples/verifier/src/lib.rs");
const CLAIMS: &str = include_str!("../../../examples/verifier/requirements.toml");

fn ranges(name: &str) -> Project {
    let p = Project::new(name);
    p.rust();
    p.write("src/lib.rs", FIXTURE);
    p.write("requirements.toml", CLAIMS);
    p
}

#[test]
fn verifier_rejects_missing_ignored_disabled_and_vacuous_evidence() {
    let p = ranges("audit");
    let report = p.run(&["check"], 1);
    for id in ["IGNORED", "DISABLED", "VACUOUS", "UNTESTED"] {
        assert!(report.contains(&format!("{id}  incomplete")), "{report}");
    }
    assert!(report.contains("BOUNDARY  verified"));
    assert!(report.contains("no linked tests"));
    assert!(report.contains("empty or constant-only test"));
    p.write(
        "src/lib.rs",
        &FIXTURE.replace("start <= end", "start < end"),
    );
    assert!(p.run(&["impact"], 0).contains("BOUNDARY  incomplete"));
    assert!(
        p.run(&["verify", "BOUNDARY"], 1)
            .contains("BOUNDARY  failed")
    );
    p.write("src/lib.rs", &FIXTURE.replace("BOUNDARY", "MISSING"));
    assert!(
        p.run(&["check", "--json"], 2)
            .contains("unknown requirement MISSING")
    );
}

#[test]
fn removed_requirement_is_a_regression_even_when_verifying_another_id() {
    let p = ranges("remove");
    p.write("forgecheck.toml", "[policy]\nprevent_regression=true\n");
    p.run(&["verify", "BOUNDARY"], 0);
    p.write("src/lib.rs", &FIXTURE.replace("BOUNDARY", "WEAK"));
    p.write("requirements.toml", &CLAIMS.replace("BOUNDARY", "NEW"));
    assert!(
        p.run(&["verify", "WEAK", "--json"], 2)
            .contains("BOUNDARY was removed")
    );
    assert!(
        p.run(&["report", "--json"], 2)
            .contains("BOUNDARY was removed")
    );
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn unrelated_code_cannot_replace_observed_range_evidence() {
    let p = ranges("unrelated");
    p.write(
        "forgecheck.toml",
        "[verification]\ncoverage=true\n[policy]\nprevent_regression=true\n",
    );
    p.run(&["verify", "BOUNDARY"], 0);
    let unrelated = FIXTURE.replace("super::valid(2, 2)", "super::even(2)");
    p.write("src/lib.rs", &unrelated);
    let report = p.run(&["verify", "BOUNDARY"], 1);
    assert!(
        report.contains("no overlap with previously verified functions"),
        "{report}"
    );
    assert!(p.run(&["report"], 1).contains("BOUNDARY  incomplete"));
    assert!(p.run(&["impact"], 0).contains("BOUNDARY  incomplete"));
    p.write("src/lib.rs", FIXTURE);
    p.run(&["verify", "BOUNDARY"], 0);
}

#[test]
fn python_placeholders_and_early_exit_are_not_passes() {
    let p = Project::new("py-placeholder");
    for body in ["pass", "assert True", "...", "raise unittest.SkipTest()"] {
        p.write("test_range.py",&format!("import forgecheck, unittest\n@forgecheck.verifies('R1')\ndef test_range():\n    {body}\n"));
        assert!(p.run(&["check"], 1).contains("incomplete"));
    }
    p.write("test_range.py","import forgecheck, sys\nsys.exit(0)\n@forgecheck.verifies('R1')\ndef test_range():\n    assert False\n");
    assert!(p.run(&["check"], 1).contains("incomplete"));
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn a_second_test_cannot_supply_another_tests_missing_coverage() {
    let p = ranges("partial-coverage");
    p.write("forgecheck.toml", "[verification]\ncoverage=true\n");
    p.write(
        "src/lib.rs",
        &FIXTURE
            .replace("VACUOUS", "BOUNDARY")
            .replace("assert!(true);", "let xs = [1]; assert_eq!(xs.len(), 1);"),
    );
    let report = p.run(&["verify", "BOUNDARY"], 1);
    assert!(
        report.contains("placeholder: no implementation coverage"),
        "{report}"
    );
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn operator_evidence_distinguishes_strong_and_weak_tests() {
    let p = Project::new("operators");
    p.rust();
    p.write("forgecheck.toml", "[verification]\nmutation=true\n");
    let source = r#"pub fn compute(a:i32, b:i32, active:bool, blocked:bool) -> (i32,i32,i32,bool) {
    (a + b, a & b, a << b, active && !blocked)
}
#[cfg(test)]
mod tests {
    #[forgecheck::verifies("R1")]
    #[test]
    fn values(){assert_eq!(super::compute(6,2,true,true),(8,2,24,false));}
}"#;
    p.write("src/lib.rs", source);
    let result = p.run(&["verify", "R1"], 0);
    assert!(result.contains("5/5 detected"), "{result}");
    for op in ["+ -> -", "& -> |", "<< -> >>", "&& -> ||", "! -> removed"] {
        assert!(result.contains(op), "{result}");
    }
    let weak = source
        .replace("6,2,true,true", "6,0,true,false")
        .replace("8,2,24,false", "6,0,6,true");
    p.write("src/lib.rs", &weak);
    let result = p.run(&["verify", "R1"], 1);
    assert!(result.contains("2/5 detected"), "{result}");
    assert_eq!(result.matches("survived src/lib.rs:").count(), 3);
    assert_eq!(fs::read_to_string(p.0.join("src/lib.rs")).unwrap(), weak);
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn invalid_and_aborted_mutants_are_incomplete() {
    let p = Project::new("inconclusive");
    p.rust();
    p.write("forgecheck.toml", "[verification]\nmutation=true\n");
    let source = r#"pub fn compute(a:String,b:&str) -> String { a + b }
#[cfg(test)]
mod tests {
    #[forgecheck::verifies("R1")]
    #[test]
    fn values(){assert_eq!(super::compute("a".into(),"b"),"ab");}
}"#;
    p.write("src/lib.rs", source);
    let result = p.run(&["verify", "R1"], 1);
    assert!(
        result.contains("R1  incomplete") && result.contains("1 unbuildable"),
        "{result}"
    );
    p.write(
        "src/lib.rs",
        &RUST.replace(
            "assert!(super::valid(2,2));",
            "if !super::valid(2,2) {std::process::exit(7)}",
        ),
    );
    let result = p.run(&["verify", "R1"], 1);
    assert!(
        result.contains("R1  incomplete")
            && result.contains("1 inconclusive")
            && !result.contains("survived"),
        "{result}"
    );
}

const SPLIT: &str = r#"pub fn positive(a:i32) -> bool {
    shared(a) > 0
}
pub fn even(b:i32) -> bool {
    shared(b) % 2 == 0
}
fn shared(n:i32)->i32 { n }
#[cfg(test)]
mod tests {
    // spec: R1
    #[test]
    fn first(){assert!(super::positive(2));}
    // spec: R2
    #[test]
    fn second(){assert!(super::even(4));}
}"#;

const PAIR: &str = "[[requirement]]\nid='R1'\ndescription='positive'\n[[requirement]]\nid='R2'\ndescription='even'\n";

fn split(name: &str) -> Project {
    let p = Project::new(name);
    p.rust();
    p.write("src/lib.rs", SPLIT);
    p.write("requirements.toml", PAIR);
    p
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn impact_selects_covered_functions_and_keeps_skipped_records_stale() {
    let p = split("impact");
    p.write(
        "forgecheck.toml",
        "[verification]\ncoverage=true\n[policy]\nprevent_regression=true\n",
    );
    let first = p.run(&["verify", "--impacted"], 0);
    assert!(
        first.contains("R1  verified") && first.contains("R2  verified"),
        "{first}"
    );
    assert_eq!(p.run(&["verify", "--impacted", "--json"], 0).trim(), "[]");
    let changed = SPLIT.replace("shared(a) > 0", "let value = shared(a);\n    value >= 1");
    p.write("src/lib.rs", &changed);
    let impact = p.run(&["impact"], 0);
    assert!(
        impact.contains("R1  incomplete") && !impact.contains("R2 "),
        "{impact}"
    );
    let result = p.run(&["verify", "--impacted"], 0);
    assert!(
        result.contains("R1  verified") && !result.contains("R2 "),
        "{result}"
    );
    assert_eq!(p.run(&["impact", "--json"], 0).trim(), "[]");
    assert!(p.run(&["report"], 1).contains("R2  incomplete"));
    p.write("src/lib.rs", &changed.replace("even(4)", "even(3)"));
    let result = p.run(&["verify", "--impacted"], 1);
    assert!(
        result.contains("R2  failed") && !result.contains("R1 "),
        "{result}"
    );
    assert!(p.run(&["impact"], 0).contains("R2  failed"));
    p.write("src/lib.rs", &changed);
    p.run(&["verify"], 0);
    p.write("src/lib.rs", &changed.replace("{ n }", "{ n + 0 }"));
    let shared = p.run(&["impact"], 0);
    assert!(
        shared.contains("R1  incomplete") && shared.contains("R2  incomplete"),
        "{shared}"
    );
    p.write("src/lib.rs", &changed);
    p.write(
        "requirements.toml",
        &PAIR.replace("positive", "greater than zero"),
    );
    let desc = p.run(&["impact"], 0);
    assert!(
        desc.contains("R1  incomplete") && !desc.contains("R2 "),
        "{desc}"
    );
    p.write("requirements.toml", PAIR);
    p.write("other.txt", "build input");
    let global = p.run(&["impact"], 0);
    assert!(
        global.contains("R1  incomplete") && global.contains("R2  incomplete"),
        "{global}"
    );
}

#[test]
fn selective_verification_without_coverage_is_conservative() {
    let p = split("no-coverage");
    p.run(&["verify"], 0);
    assert_eq!(p.run(&["impact", "--json"], 0).trim(), "[]");
    p.write("src/lib.rs", &SPLIT.replace("even(4)", "even(6)"));
    let result = p.run(&["verify", "--impacted"], 0);
    assert!(
        result.contains("R1  verified") && result.contains("R2  verified"),
        "{result}"
    );
}
