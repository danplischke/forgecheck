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
        self.run_with(args, code, "a")
    }
    fn run_with(&self, args: &[&str], code: i32, mode: &str) -> String {
        let result = Command::new(env!("CARGO_BIN_EXE_forgecheck"))
            .current_dir(&self.0)
            .args(args)
            .env("CARGO_NET_OFFLINE", "true")
            .env("FC_TEST_MODE", mode)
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
        &format!(
            "[verification]\nindependent=true\nverifier=['{}','-c','import sys; sys.exit(77)']\n",
            if cfg!(windows) { "python" } else { "python3" }
        ),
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
    assert_eq!(
        result
            .replace('\\', "/")
            .matches("survived src/lib.rs:")
            .count(),
        3
    );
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

#[test]
fn integrity_disabled_rust_test_cannot_borrow_a_name() {
    let p = Project::new("shadow-rust");
    p.rust();
    p.write(
        "src/lib.rs",
        r#"// spec: R1
#[cfg(any())]
#[test] fn same(){panic!("not run")}
#[test] fn same(){assert_eq!(1+1,2);}"#,
    );
    assert!(p.run(&["verify"], 1).contains("ambiguous"));
}

#[test]
fn integrity_shadowed_python_test_is_incomplete() {
    let p = Project::new("shadow-py");
    for replacement in [
        "def test_case(): assert 1==1",
        "@forgecheck.verifies('R1')\ndef test_case(): assert min(1,2)==1",
    ] {
        p.write("test.py",&format!("import forgecheck\n@forgecheck.verifies('R1')\ndef test_case(): raise AssertionError\n{replacement}\n"));
        assert!(p.run(&["verify"], 1).contains("incomplete"));
    }
}

#[test]
fn integrity_registry_removal_does_not_disable_gate() {
    let p = Project::new("lost-registry");
    p.write(
        "forgecheck.toml",
        "[tiers]\nfast=[['cargo','--version']]\n[policy]\nprevent_regression=true\n",
    );
    p.write(
        "test.py",
        "import forgecheck\n@forgecheck.verifies('R1')\ndef test_case(): assert min(1,2)==1\n",
    );
    p.run(&["check"], 0);
    fs::remove_file(p.0.join("requirements.toml")).unwrap();
    assert!(p.run(&["check", "--json"], 2).contains("requirements.toml"));
}

#[test]
fn integrity_build_environment_invalidates_records() {
    let p = Project::new("env");
    p.rust();
    p.write(
        "src/lib.rs",
        r#"// spec: R1
#[test] fn configured(){assert_eq!(env!("FC_TEST_MODE"), "a");}"#,
    );
    p.run(&["verify"], 0);
    assert!(p.run_with(&["report"], 0, "b").contains("stale"));
    assert!(p.run_with(&["impact"], 0, "b").contains("R1"));
    assert!(
        p.run_with(&["verify", "--impacted"], 1, "b")
            .contains("failed")
    );
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn integrity_position_sensitive_code_cannot_skip_a_line_shift() {
    let p = Project::new("shift");
    p.rust();
    p.write("forgecheck.toml", "[verification]\ncoverage=true\n");
    let source = "pub fn other()->i32 { 3 }\npub fn where_am_i()->u32 { line!() }\n// spec: R1\n#[test] fn position(){assert_eq!(where_am_i(),2);}";
    p.write("src/lib.rs", source);
    p.run(&["verify"], 0);
    p.write("src/lib.rs", &source.replace("{ 3 }", "{\n3 }"));
    assert!(p.run(&["verify", "--impacted"], 1).contains("failed"));
}

#[test]
fn integrity_shared_test_runs_once_per_invocation() {
    let p = split("shared-test");
    p.write(
        "src/lib.rs",
        r#"// spec: R1,R2
#[test] fn count(){
    std::fs::OpenOptions::new().write(true).create_new(true).open("target/once").unwrap();
}"#,
    );
    let result = p.run(&["verify"], 0);
    assert!(result.contains("R1  verified") && result.contains("R2  verified"));
}

#[test]
fn integrity_declared_environment_and_target_are_bound_to_evidence() {
    let p = Project::new("context-target");
    p.write("test.py","import forgecheck, os\n@forgecheck.verifies('R1')\ndef test_case(): assert os.environ['FC_TEST_MODE']=='a'\n");
    let host = format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS);
    p.write("forgecheck.toml",&format!("[verification]\nenvironment=['FC_TEST_MODE']\n[platforms]\ntargets=['{host}','missing-host']\n"));
    p.run(&["verify"], 1);
    let dir = p.0.join("target/forgecheck");
    let source = fs::read_dir(dir.join(host))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::create_dir(dir.join("missing-host")).unwrap();
    fs::copy(
        &source,
        dir.join("missing-host").join(source.file_name().unwrap()),
    )
    .unwrap();
    assert!(p.run(&["report"], 0).contains("invalid hash or target"));
    assert!(
        p.run_with(&["report"], 0, "b")
            .contains("build context changed")
    );
    assert!(
        p.run_with(&["verify", "--impacted"], 1, "b")
            .contains("failed")
    );
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn shared_mutants_preserve_each_requirements_own_verdict() {
    let p = split("mutation-plan");
    p.write("requirements.toml",&format!("{PAIR}[[requirement]]\nid='R3'\ndescription='shared'\n[[requirement]]\nid='R4'\ndescription='other function'\n"));
    p.write("forgecheck.toml", "[verification]\nmutation=true\n");
    let source = r#"pub fn positive(a:i32)->bool { a > 0 }
pub fn double(a:i32)->i32 { a + a }
// spec: R1
#[test] fn strong(){assert!(!positive(0));}
// spec: R2,R3
#[test] fn weak(){assert!(positive(1));}
// spec: R4
#[test] fn other(){assert_eq!(double(2),4);}"#;
    p.write("src/lib.rs", source);
    let all = p.run(&["verify", "--json"], 1);
    let mut individual = vec![];
    for (id, code) in [("R1", 0), ("R2", 1), ("R3", 1), ("R4", 0)] {
        let single = p.run(&["verify", id, "--json"], code);
        assert!(
            single.contains(if code == 0 {
                "1/1 detected"
            } else {
                "0/1 detected"
            }),
            "{single}"
        );
        individual.push(
            single
                .trim()
                .trim_start_matches('[')
                .strip_suffix(']')
                .unwrap()
                .to_string(),
        );
    }
    assert_eq!(all.trim(), format!("[{}]", individual.join(",")));
    assert_eq!(fs::read_to_string(p.0.join("src/lib.rs")).unwrap(), source);
}

#[test]
fn optimized_python_cannot_get_credit_for_removed_assertions() {
    let p = Project::new("optimize");
    p.write(
        "test_bad.py",
        "import forgecheck\n@forgecheck.verifies('R1')\ndef test_false(): assert min(1,2)==2\n",
    );
    let result = Command::new(env!("CARGO_BIN_EXE_forgecheck"))
        .current_dir(&p.0)
        .env("PYTHONOPTIMIZE", "1")
        .arg("verify")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stdout).contains("incomplete"));
}

#[test]
fn registry_growth_during_verification_aborts_publication() {
    let p = Project::new("new-row");
    p.write(
        "test_growth.py",
        r#"import forgecheck
@forgecheck.verifies("R1")
def test_growth():
    with open("requirements.toml","a") as doc:
        doc.write("[[requirement]]\nid='R2'\ndescription='added'\n")
    assert min(1,2)==1
"#,
    );
    assert!(
        p.run(&["verify", "--json"], 2)
            .contains("workspace changed")
    );
    assert!(p.run(&["report"], 0).contains("verification unfinished"));
}

#[test]
fn busy_workspace_never_overwrites_a_valid_record() {
    let p = Project::new("locking");
    p.write(
        "test_x.py",
        "import forgecheck\n@forgecheck.verifies('R1')\ndef test_x(): assert min(1,2)==1\n",
    );
    p.run(&["verify"], 0);
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(p.0.join("target/forgecheck/workspace.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    for cmd in ["verify", "report", "impact"] {
        assert!(p.run(&[cmd, "--json"], 2).contains("busy"));
    }
    drop(lock);
    assert!(p.run(&["report"], 0).contains("R1  verified"));
}

#[test]
fn requirement_json_contract_and_exit_codes() {
    use testkit::json::{self, Value};
    let p = Project::new("contract");
    p.write("requirements.toml","[[requirement]]\nid='R2'\ndescription='second'\n[[requirement]]\nid='R1'\ndescription='Unicode λ and \"quotes\"'\nsource='private'\n");
    for (args, code, expected) in [
        (&["check", "--json"][..], 1, 2),
        (&["verify", "--json"], 1, 2),
        (&["verify", "--impacted", "--json"], 1, 2),
        (&["report", "--json"], 0, 2),
        (&["impact", "--json"], 0, 2),
        (&["next", "--json"], 0, 1),
        (&["explain", "R1", "--json"], 0, 1),
    ] {
        let data = p.run(args, code);
        let Value::Array(rows) = json::parse(data.as_bytes()).unwrap() else {
            panic!("{data}")
        };
        assert_eq!(rows.len(), expected);
        for (i, row) in rows.into_iter().enumerate() {
            let doc = json::Document::strict(row).unwrap();
            let value = |key| doc.get(key).unwrap().value().clone();
            assert_eq!(value("id"), Value::String(format!("R{}", i + 1).into()));
            assert_eq!(value("status"), Value::String("incomplete".into()));
            assert_eq!(
                value("source"),
                if i == 0 {
                    Value::String("private".into())
                } else {
                    Value::Null
                }
            );
            assert_eq!(
                value("description"),
                Value::String(
                    if i == 0 {
                        "Unicode λ and \"quotes\""
                    } else {
                        "second"
                    }
                    .into()
                )
            );
            assert!(
                matches!(value("details"),Value::Array(lines) if !lines.is_empty() && lines.iter().all(|l|matches!(l,Value::String(_))))
            );
        }
    }
    let data = p.run(&["verify", "unknown", "--json"], 2);
    let doc = json::Document::strict(json::parse(data.as_bytes()).unwrap()).unwrap();
    assert!(matches!(
        doc.get("error").unwrap().value(),
        Value::String(_)
    ));
    let data = p.run(&["--version", "--json"], 0);
    let doc = json::Document::strict(json::parse(data.as_bytes()).unwrap()).unwrap();
    assert!(matches!(
        doc.get("exit_code").unwrap().value(),
        Value::Number(_)
    ));
    assert!(
        matches!(doc.get("stdout").unwrap().value(),Value::String(s) if s.contains(env!("CARGO_PKG_VERSION")))
    );
    assert!(matches!(
        doc.get("stderr").unwrap().value(),
        Value::String(_)
    ));
}

const MODULE: &str = "pub fn over(a:u32)->bool{ a > 1 }\n";
const BROKEN: &str = "pub fn over(_a:u32)->bool{ true }\n";

fn module_user(name: &str, module: &str) -> Project {
    let p = Project::new(name);
    p.rust();
    p.write(
        "src/lib.rs",
        &format!(
            "pub mod {module};\n// spec: R1\n#[test] fn limit(){{assert!(!{module}::over(1));assert!({module}::over(2));}}\n"
        ),
    );
    p
}

#[test]
fn integrity_source_modules_named_like_build_folders_are_tracked() {
    for module in ["target", "venv"] {
        let p = module_user(&format!("named-{module}"), module);
        let file = format!("src/{module}/mod.rs");
        fs::create_dir(p.0.join("src").join(module)).unwrap();
        p.write(&file, MODULE);
        p.run(&["verify"], 0);
        assert!(p.run(&["report"], 0).contains("R1  verified"));
        p.write(&file, BROKEN);
        assert!(p.run(&["report"], 0).contains("stale evidence"), "{module}");
        p.run(&["verify"], 1);
    }
}

#[test]
fn integrity_nested_build_output_does_not_invalidate_evidence() {
    let p = Project::new("nested-output");
    p.rust();
    p.write("src/lib.rs", RUST);
    for (dir, marker) in [
        ("a/target", "CACHEDIR.TAG"),
        ("b/target", ".rustc_info.json"),
        ("c/target/forgecheck", "workspace.lock"),
        ("d/venv", "pyvenv.cfg"),
    ] {
        fs::create_dir_all(p.0.join(dir)).unwrap();
        p.write(&format!("{dir}/{marker}"), "");
    }
    p.run(&["verify"], 0);
    for dir in ["a/target", "b/target", "c/target", "d/venv"] {
        p.write(&format!("{dir}/output"), "changed");
    }
    assert!(p.run(&["report"], 0).contains("R1  verified"));
}

#[cfg(unix)]
#[test]
fn integrity_symlinked_sources_are_tracked() {
    use std::os::unix::fs::symlink;
    let outside = Project::new("link-source");
    let p = module_user("link-user", "linked");
    // One link to a file and one to a directory, both outside the workspace.
    for directory in [false, true] {
        let link = if directory {
            fs::create_dir(outside.0.join("dir")).unwrap();
            fs::remove_file(p.0.join("src/linked.rs")).unwrap();
            symlink(outside.0.join("dir"), p.0.join("src/linked")).unwrap();
            "dir/mod.rs"
        } else {
            symlink(outside.0.join("code.rs"), p.0.join("src/linked.rs")).unwrap();
            "code.rs"
        };
        outside.write(link, MODULE);
        p.run(&["verify"], 0);
        assert!(p.run(&["report"], 0).contains("R1  verified"));
        outside.write(link, BROKEN);
        assert!(p.run(&["report"], 0).contains("stale evidence"), "{link}");
        p.run(&["verify"], 1);
    }
}

#[cfg(unix)]
#[test]
fn symlink_cycles_end_and_enclosing_links_are_rejected() {
    use std::os::unix::fs::symlink;
    let p = Project::new("link-cycle");
    p.rust();
    p.write("src/lib.rs", RUST);
    fs::create_dir(p.0.join("a")).unwrap();
    fs::create_dir(p.0.join("b")).unwrap();
    symlink("..", p.0.join("src/up")).unwrap();
    symlink("../b", p.0.join("a/b")).unwrap();
    symlink("../a", p.0.join("b/a")).unwrap();
    symlink("missing", p.0.join("dangling")).unwrap();
    // An alias of an annotated file is not a second linked test.
    symlink("src/lib.rs", p.0.join("alias.rs")).unwrap();
    p.run(&["verify"], 0);
    // Links into build output are build output.
    symlink("target/forgecheck", p.0.join("records")).unwrap();
    p.run(&["verify"], 0);
    symlink("../..", p.0.join("src/outer")).unwrap();
    assert!(
        p.run(&["report", "--json"], 2)
            .contains("contains the workspace")
    );
}

#[cfg(unix)]
#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn mutation_covers_symlinked_and_target_modules() {
    let outside = Project::new("mutation-source");
    outside.write("code.rs", MODULE);
    let p = module_user("mutation-link", "linked");
    std::os::unix::fs::symlink(outside.0.join("code.rs"), p.0.join("src/linked.rs")).unwrap();
    p.write("forgecheck.toml", "[verification]\nmutation=true\n");
    assert!(p.run(&["verify"], 0).contains("1/1 detected"));
    assert_eq!(
        fs::read_to_string(outside.0.join("code.rs")).unwrap(),
        MODULE
    );
    let p = module_user("mutation-target", "target");
    fs::create_dir(p.0.join("src/target")).unwrap();
    p.write("src/target/mod.rs", MODULE);
    p.write("forgecheck.toml", "[verification]\nmutation=true\n");
    assert!(p.run(&["verify"], 0).contains("1/1 detected"));
}

#[test]
fn misconfigured_checks_are_errors() {
    let p = Project::new("config");
    p.rust();
    p.write("src/lib.rs", RUST);
    for (config, message) in [
        (
            "[verificaton]\nmutation=true\n",
            "unknown section verificaton",
        ),
        (
            "[polcy]\nprevent_regression=true\n",
            "unknown section polcy",
        ),
        ("coverage=true\n", "unknown section coverage"),
        ("[verification]\nverifier=['false']\n", "independent = true"),
    ] {
        p.write("forgecheck.toml", config);
        let error = p.run(&["verify", "--json"], 2);
        assert!(error.contains(message), "{error}");
    }
    p.write(
        "forgecheck.toml",
        "[tiers]\nfast=[['forgecheck','--version']]\n[polcy]\n",
    );
    p.run(&["check", "--tier", "fast"], 2);
    // Turning a configured verifier off explicitly remains valid.
    p.write(
        "forgecheck.toml",
        "[tiers]\n[lint]\n[platforms]\n[policy]\n[verification]\nindependent=false\nverifier=['false']\n",
    );
    p.run(&["verify"], 0);
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn macros_in_type_position_do_not_stop_mutation() {
    let p = Project::new("type-macro");
    p.rust();
    p.write("forgecheck.toml", "[verification]\nmutation=true\n");
    p.write(
        "src/lib.rs",
        r#"macro_rules! word { () => { u32 } }
pub fn over(a: u32) -> bool {
    let limit: word![] = 1;
    a as word!() > limit
}
// spec: R1
#[test] fn limit(){assert!(!over(1));assert!(over(2));}
"#,
    );
    assert!(p.run(&["verify"], 0).contains("1/1 detected"));
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn an_unreadable_function_only_affects_requirements_that_reach_it() {
    let p = Project::new("unreadable");
    p.rust();
    p.write("forgecheck.toml", "[verification]\nmutation=true\n");
    p.write(
        "requirements.toml",
        "[[requirement]]\nid='DEEP'\ndescription='nested beyond the parser limit'\n[[requirement]]\nid='PLAIN'\ndescription='ordinary code'\n[[requirement]]\nid='WEAK'\ndescription='reaches both and misses a mutant'\n",
    );
    p.write(
        "src/lib.rs",
        &format!(
            r#"#![allow(unused_parens)]
pub fn deep(a: u32) -> bool {{
    {}a{} > 1
}}
pub fn plain(a: u32) -> bool {{
    a > 1
}}
// spec: DEEP
#[test] fn deep_limit(){{assert!(!deep(1));assert!(plain(2)&&!plain(1));}}
// spec: PLAIN
#[test] fn plain_limit(){{assert!(!plain(1));}}
// spec: WEAK
#[test] fn weak(){{assert!(deep(2)&&plain(2));}}
"#,
            "(".repeat(130),
            ")".repeat(130)
        ),
    );
    let report = p.run(&["verify"], 1);
    assert!(report.contains("DEEP  incomplete"), "{report}");
    assert!(
        report
            .replace('\\', "/")
            .contains("not mutated src/lib.rs:2 deep:"),
        "{report}"
    );
    assert!(report.contains("PLAIN  verified"), "{report}");
    // A survivor outranks the function that could not be read.
    assert!(report.contains("WEAK  failed"), "{report}");
}

/// Cargo settings that a test can observe while it compiles and runs.
fn cargo_settings(name: &str) -> Project {
    let p = Project::new(name);
    p.rust();
    fs::create_dir(p.0.join(".cargo")).unwrap();
    p.write(
        ".cargo/config.toml",
        "[build]\nbuild-dir='target/shared'\nrustflags=['--cfg','special']\n[env]\nFC_CONFIGURED='yes'\n[target.'cfg(all())']\nrunner=['unused-runner']\n",
    );
    p.write(
        "build.rs",
        "fn main(){println!(\"cargo::rustc-env=FC_GENERATED=yes\");}",
    );
    p.write(
        "src/lib.rs",
        r#"pub fn over(a: u32) -> bool { cfg!(special) && a > 1 }
// spec: R1
#[test] fn settings() {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    assert_eq!(var("CARGO_MANIFEST_DIR"), env!("CARGO_MANIFEST_DIR"));
    assert_eq!(var("CARGO_PKG_NAME"), "fixture");
    assert_eq!(var("FC_CONFIGURED"), "yes");
    assert_eq!(var("FC_GENERATED"), "yes");
    assert_eq!(var("OUT_DIR"), env!("OUT_DIR"));
    // Forgecheck's own plumbing must not leak into the test.
    assert!(std::env::vars().all(|(_, v)| !v.contains("forgecheck/cargo")));
    assert!(over(2) && !over(1));
}
"#,
    );
    p
}

#[test]
fn tests_run_with_the_environment_cargo_provides() {
    let p = cargo_settings("cargo env");
    assert!(p.run(&["verify"], 0).contains("settings: verified"));
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn coverage_and_mutation_keep_configured_compiler_flags() {
    let p = cargo_settings("cargo flags");
    p.write("forgecheck.toml", "[verification]\nmutation=true\n");
    // The && and the > are both detected.
    assert!(p.run(&["verify"], 0).contains("2/2 detected"));
    // Cargo prefers target flags to build flags. Coverage must not merge them.
    p.write(
        ".cargo/config.toml",
        "[build]\nrustflags=['--cfg','special']\n[target.'cfg(all())']\nrustflags=['--cfg','other']\n[env]\nFC_CONFIGURED='yes'\n",
    );
    assert!(p.run(&["verify"], 1).contains("settings: failed"));
}

#[test]
fn a_failed_tier_is_a_failed_gate_with_or_without_requirements() {
    let p = Project::new("tier-exit");
    p.rust();
    p.write("src/lib.rs", RUST);
    p.write(
        "forgecheck.toml",
        "[tiers]\nfast=[['forgecheck','spec','check']]\n",
    );
    let result = p.run(&["check", "--json"], 1);
    assert_eq!(result.trim(), r#"{"error":"fast quality tier failed"}"#);
    p.run(&["check"], 1);
    p.run(&["check", "--tier", "fast"], 1);
    // A tier that cannot start remains an execution error.
    p.write(
        "forgecheck.toml",
        "[tiers]\nfast=[['fc-missing-program']]\n",
    );
    p.run(&["check"], 2);
}

#[test]
fn a_tier_cannot_reenter_itself_but_can_check_another_project() {
    let p = Project::new("tier-loop");
    p.write(
        "forgecheck.toml",
        "[tiers]\nfast=[['forgecheck','--root','.','check','--tier','fast']]\nouter=[['forgecheck','--root','nested','check','--tier','outer']]\n",
    );
    p.run(&["check", "--tier", "fast"], 1);
    fs::create_dir(p.0.join("nested")).unwrap();
    p.write(
        "nested/forgecheck.toml",
        "[tiers]\nouter=[['forgecheck','--version']]\n",
    );
    p.run(&["check", "--tier", "outer"], 0);
    // The cycle can also pass through a second project.
    p.write(
        "nested/forgecheck.toml",
        "[tiers]\nouter=[['forgecheck','--root','..','check','--tier','outer']]\n",
    );
    p.run(&["check", "--tier", "outer"], 1);
}

#[test]
fn python_requirements_do_not_need_rust_measurements() {
    let p = Project::new("python-coverage");
    p.write(
        "forgecheck.toml",
        "[verification]\nmutation=true\n[policy]\nprevent_regression=true\n",
    );
    let test = "import forgecheck\ndef add(a, b): return a + b\n@forgecheck.verifies('R1')\ndef test_add():\n    assert add(1, 2) == 3\n";
    p.write("test_add.py", test);
    let report = p.run(&["verify"], 0);
    assert!(
        report.contains("coverage and mutation do not measure Python tests"),
        "{report}"
    );
    p.run(&["report"], 0);
    p.write("test_add.py", &test.replace("== 3", "== 4"));
    p.run(&["verify"], 1);
    p.write("test_add.py", "");
    assert!(p.run(&["verify"], 1).contains("no linked tests"));
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn mixed_requirements_still_need_rust_measurements() {
    let p = module_user("mixed", "code");
    p.write("src/code.rs", MODULE);
    p.write(
        "test_mixed.py",
        "import forgecheck\n@forgecheck.verifies('R1')\ndef test_mixed():\n    assert min(1, 2) == 1\n",
    );
    p.write("forgecheck.toml", "[verification]\nmutation=true\n");
    assert!(p.run(&["verify"], 0).contains("1/1 detected"));
    let source = fs::read_to_string(p.0.join("src/lib.rs")).unwrap();
    p.write(
        "src/lib.rs",
        &source.replace("assert!(!code::over(1));", ""),
    );
    assert!(p.run(&["verify"], 1).contains("survived"));
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn a_reviewed_mutant_is_accepted_until_its_function_changes() {
    let p = Project::new("accept");
    p.rust();
    // Moving the boundary cannot change the result.
    let source = "pub fn cap(a:u32)->u32 { if a > 5 { 5 } else { a } }\n// spec: R1\n#[test] fn caps(){assert_eq!((cap(3),cap(5),cap(9)),(3,5,5));}\n";
    let base = "[verification]\nmutation=true\n";
    p.write("src/lib.rs", source);
    p.write("forgecheck.toml", base);
    let report = p.run(&["verify"], 1);
    let id = report
        .lines()
        .find(|l| l.contains("survived"))
        .and_then(|l| l.rsplit_once("(id "))
        .and_then(|(_, tail)| tail.strip_suffix(')'))
        .unwrap();
    let accept = format!(
        "{base}[[verification.accept]]\nid='{id}'\nreason='both branches return 5 at the boundary'\n"
    );
    p.write("forgecheck.toml", &accept);
    let report = p.run(&["verify"], 0).replace('\\', "/");
    assert!(
        report.contains("accepted survived src/lib.rs:1:")
            && report.contains("both branches return 5 at the boundary")
            && report.contains("0/0 detected, 0 unbuildable, 0 inconclusive, 1 accepted"),
        "{report}"
    );
    // Moving the function keeps the review. Editing it does not.
    p.write("src/lib.rs", &format!("//! Moved.\n\n{source}"));
    p.run(&["verify"], 0);
    p.write("src/lib.rs", &source.replace("{ a }", "{ a + 0 }"));
    assert!(p.run(&["verify"], 1).contains("  survived"));
}

#[test]
fn accepted_mutants_need_an_id_and_a_reason() {
    let p = Project::new("accept-config");
    p.rust();
    p.write("src/lib.rs", RUST);
    let entry = |body: &str| format!("[[verification.accept]]\n{body}\n");
    let valid = entry("id='0123456789abcdef'\nreason='equivalent'");
    p.write("forgecheck.toml", &valid);
    p.run(&["verify"], 0);
    for invalid in [
        entry("id='0123456789abcdef'"),
        entry("id='0123456789abcdef'\nreason=' '"),
        entry("id='src/lib.rs:1:2'\nreason='equivalent'"),
        entry("id='0123456789abcdef'\nreason='equivalent'\nline=1"),
        "[verification]\naccept='0123456789abcdef'\n".into(),
        format!("{valid}{valid}"),
    ] {
        p.write("forgecheck.toml", &invalid);
        p.run(&["verify"], 2);
    }
}
