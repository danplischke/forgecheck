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
        "import forgecheck\n@forgecheck.verifies('R1')\ndef test_range():\n    assert 1 < 2\n",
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
    p.write("test_range.py","import forgecheck, unittest\nclass Case(unittest.TestCase):\n    @forgecheck.verifies('R1')\n    def test_range(self):\n        self.fail()\n");
    assert!(p.run(&["verify", "R1"], 1).contains("failed"));
}

#[test]
#[ignore = "requires llvm-cov and llvm-profdata matching rustc"]
fn mutation_evidence_needs_a_discriminating_test() {
    let p = Project::new("mutation");
    p.rust();
    p.write("forgecheck.toml", "[verification]\nmutation=true\n");
    p.write("src/lib.rs", RUST);
    assert!(p.run(&["check"], 0).contains("1/1 detected"));
    let weak = RUST.replace("2,2", "1,2");
    p.write("src/lib.rs", &weak);
    assert!(p.run(&["check"], 1).contains("survived"));
    assert_eq!(fs::read_to_string(p.0.join("src/lib.rs")).unwrap(), weak);
}
