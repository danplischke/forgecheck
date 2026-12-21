//! The packages and targets of the workspace, read from the output of
//! `cargo metadata --format-version 1 --no-deps`. Phase plan E0, 6.10,
//! "The switch": "every crate root that cargo metadata names as the root
//! of a target (`lib.rs`, `main.rs`, `bin/*.rs`, test, bench and fuzz
//! roots, including those outside their package's directory such as
//! `tools/fuzz`'s binaries) gets a module `__mutants`".

use super::files::{self, Root};
use testkit::json::{self, Document, Node, Value};

/// One target of a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Its kinds (`lib`, `bin`, `test`, `bench`, `example`,
    /// `custom-build`, ...).
    pub kinds: Vec<String>,
    /// The path of its root in the workspace, without `.` or `..`.
    pub path: String,
}

/// One package of the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// Its name.
    pub name: String,
    /// Its directory in the workspace.
    pub dir: String,
    /// Its targets, in the order of the metadata.
    pub targets: Vec<Target>,
    /// The directories of the packages of the workspace it depends on.
    pub depends: Vec<String>,
    /// The `CARGO_PKG_*` variables that `cargo test` gives its test
    /// processes, in the order of their names.
    pub variables: Vec<(String, String)>,
}

/// The packages of the workspace in `text`.
///
/// # Errors
///
/// `text` is not the metadata of format version 1, or a path lies outside
/// the workspace root.
pub fn packages(text: &[u8]) -> Result<Vec<Package>, String> {
    let fail = |what: String| format!("cargo metadata: {what}");
    let value = json::parse(text).map_err(|_| fail("not JSON".to_string()))?;
    let document = Document::strict(value).map_err(|_| fail("a name twice".to_string()))?;
    let workspace = string(document.get("workspace_root"))
        .ok_or_else(|| fail("no `workspace_root`".to_string()))?;
    match document.get("version").map(|node| node.value()) {
        Some(Value::Number(json::Number::Int(1))) => {}
        Some(Value::Number(json::Number::Int(other))) => {
            return Err(fail(format!("format version {other}, not 1")));
        }
        _ => return Err(fail("no `version`".to_string())),
    }
    let inside = |path: &str, name: &str| {
        let outside =
            || format!("the target root {path} of {name} lies outside the workspace {workspace}");
        let relative = path
            .strip_prefix(workspace)
            .and_then(|rest| rest.strip_prefix('/'))
            .ok_or_else(outside)?;
        let normal = files::normal(relative);
        if normal.split('/').next() == Some("..") {
            return Err(outside());
        }
        Ok(normal)
    };
    let mut found = Vec::new();
    let list = document
        .get("packages")
        .and_then(|node| node.elements())
        .ok_or_else(|| fail("no `packages`".to_string()))?;
    for package in list {
        let name = string(package.get("name"))
            .ok_or_else(|| fail("a package without a name".to_string()))?;
        let manifest = string(package.get("manifest_path"))
            .ok_or_else(|| fail(format!("package {name} has no `manifest_path`")))?;
        let dir = files::folder(&inside(manifest, name)?).to_string();
        let mut targets = Vec::new();
        let list = package
            .get("targets")
            .and_then(|node| node.elements())
            .ok_or_else(|| fail(format!("package {name} has no `targets`")))?;
        for target in list {
            let path = string(target.get("src_path"))
                .ok_or_else(|| fail(format!("a target of {name} has no `src_path`")))?;
            let kinds = target
                .get("kind")
                .and_then(|node| node.elements())
                .ok_or_else(|| fail(format!("a target of {name} has no `kind`")))?
                .filter_map(|kind| string(Some(kind)).map(str::to_string))
                .collect();
            targets.push(Target {
                kinds,
                path: inside(path, name)?,
            });
        }
        let mut depends = Vec::new();
        for dependency in package
            .get("dependencies")
            .and_then(|node| node.elements())
            .into_iter()
            .flatten()
        {
            if let Some(path) = string(dependency.get("path")) {
                let dir = inside(path, name).map_err(|_| {
                    format!(
                        "the dependency {path} of {name} lies outside the workspace {workspace}"
                    )
                })?;
                if !depends.contains(&dir) {
                    depends.push(dir);
                }
            }
        }
        found.push(Package {
            name: name.to_string(),
            dir,
            targets,
            depends,
            variables: variables(package, name).map_err(fail)?,
        });
    }
    Ok(found)
}

/// The `CARGO_PKG_*` variables of the package `name`, sorted by name.
fn variables(package: Node<'_, '_>, name: &str) -> Result<Vec<(String, String)>, String> {
    let field = |key: &str| string(package.get(key)).unwrap_or_default().to_string();
    let version = field("version");
    // `major.minor.patch[-pre][+build]`; the build metadata is in no part.
    let without_build = version.split('+').next().unwrap_or_default();
    let (release, pre) = without_build.split_once('-').unwrap_or((without_build, ""));
    let parts: Vec<&str> = release.split('.').collect();
    let [major, minor, patch] = parts.as_slice() else {
        return Err(format!(
            "package {name} has the version {version:?}, not major.minor.patch"
        ));
    };
    let authors: Vec<&str> = package
        .get("authors")
        .and_then(|node| node.elements())
        .into_iter()
        .flatten()
        .filter_map(|author| string(Some(author)))
        .collect();
    Ok([
        ("AUTHORS", authors.join(":")),
        ("DESCRIPTION", field("description")),
        ("HOMEPAGE", field("homepage")),
        ("LICENSE", field("license")),
        ("LICENSE_FILE", field("license_file")),
        ("NAME", name.to_string()),
        ("README", field("readme")),
        ("REPOSITORY", field("repository")),
        ("RUST_VERSION", field("rust_version")),
        ("VERSION", version.clone()),
        ("VERSION_MAJOR", (*major).to_string()),
        ("VERSION_MINOR", (*minor).to_string()),
        ("VERSION_PATCH", (*patch).to_string()),
        ("VERSION_PRE", pre.to_string()),
    ]
    .into_iter()
    .map(|(key, value)| (format!("CARGO_PKG_{key}"), value))
    .collect())
}

/// The roots of the targets of `packages` that the build compiles, each
/// marked as test code when its target is a test, bench or example. A
/// build script (`custom-build`) is compiled for the host by itself and
/// never reaches the code under test, so it is left out.
pub fn roots(packages: &[Package]) -> Vec<Root> {
    let is = |target: &Target, kinds: &[&str]| {
        target
            .kinds
            .iter()
            .any(|kind| kinds.contains(&kind.as_str()))
    };
    packages
        .iter()
        .flat_map(|package| &package.targets)
        .filter(|target| !is(target, &["custom-build"]))
        .map(|target| Root {
            path: target.path.clone(),
            test: is(target, &["test", "bench", "example"]),
        })
        .collect()
}

/// The text of a string value.
fn string<'d>(node: Option<Node<'d, '_>>) -> Option<&'d str> {
    match node?.value() {
        Value::String(text) => Some(text),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A member: `(name, manifest, [(kind, src_path)])`.
    type Member<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);

    /// Metadata with the members `packages` below the root `/w`.
    fn metadata(packages: &[Member<'_>]) -> String {
        let packages: Vec<String> = packages
            .iter()
            .map(|(name, manifest, targets)| {
                let targets: Vec<String> = targets
                    .iter()
                    .map(|(kind, path)| {
                        format!(
                            r#"{{"kind":["{kind}"],"crate_types":["{kind}"],"name":"t","src_path":"{path}","edition":"2024","doctest":false,"test":true,"doc":true}}"#
                        )
                    })
                    .collect();
                format!(
                    r#"{{"name":"{name}","version":"0.0.0","id":"path+file:///w#{name}@0.0.0","manifest_path":"{manifest}","dependencies":[],"targets":[{}],"features":{{}},"edition":"2024"}}"#,
                    targets.join(",")
                )
            })
            .collect();
        format!(
            r#"{{"packages":[{}],"workspace_members":[],"workspace_default_members":[],"resolve":null,"target_directory":"/w/target","build_directory":"/w/target","version":1,"workspace_root":"/w","metadata":null}}"#,
            packages.join(",")
        )
    }

    fn root(path: &str, test: bool) -> Root {
        Root {
            path: path.to_string(),
            test,
        }
    }

    // spec: none - phase plan E0, 6.10, "The switch": every root that cargo metadata names gets the module; test and bench roots are test code; a fuzz root outside its package is found by its path.
    #[test]
    fn every_target_root_is_found_with_its_kind() {
        let text = metadata(&[
            (
                "a",
                "/w/crates/a/Cargo.toml",
                &[
                    ("lib", "/w/crates/a/src/lib.rs"),
                    ("bin", "/w/crates/a/src/main.rs"),
                    ("test", "/w/crates/a/tests/main.rs"),
                    ("bench", "/w/crates/a/benches/b.rs"),
                    ("example", "/w/crates/a/examples/e.rs"),
                    ("custom-build", "/w/crates/a/build.rs"),
                ],
            ),
            (
                "fuzz",
                "/w/tools/fuzz/Cargo.toml",
                &[("bin", "/w/tools/fuzz/../testkit/fuzz/json_parse.rs")],
            ),
        ]);
        let packages = packages(text.as_bytes()).unwrap();
        assert_eq!(packages.len(), 2);
        assert_eq!(packages[0].name, "a");
        assert_eq!(packages[0].dir, "crates/a");
        assert_eq!(packages[1].dir, "tools/fuzz");
        assert_eq!(
            packages[1].targets,
            [Target {
                kinds: vec!["bin".to_string()],
                path: "tools/testkit/fuzz/json_parse.rs".to_string(),
            }]
        );
        assert_eq!(
            roots(&packages),
            [
                root("crates/a/src/lib.rs", false),
                root("crates/a/src/main.rs", false),
                root("crates/a/tests/main.rs", true),
                root("crates/a/benches/b.rs", true),
                root("crates/a/examples/e.rs", true),
                root("tools/testkit/fuzz/json_parse.rs", false),
            ]
        );
    }

    // spec: none - phase plan E0, 6.10, "The build loop": the hash of a
    // crate in the cache of unviable mutants covers "the crate's own files
    // and those of every crate it depends on"; a dependency of the
    // workspace is one with a `path`, named by its directory.
    #[test]
    fn path_dependencies_are_named_by_their_directory() {
        let text = metadata(&[("a", "/w/crates/a/Cargo.toml", &[("lib", "/w/crates/a/src/lib.rs")])])
            .replace(
                r#""dependencies":[]"#,
                r#""dependencies":[{"name":"b","source":null,"req":"*","kind":null,"optional":false,"uses_default_features":true,"features":[],"target":null,"path":"/w/crates/b"},{"name":"c","source":"registry+https://x","req":"1","kind":"dev","optional":false,"uses_default_features":true,"features":[],"target":null}]"#,
            );
        let found = packages(text.as_bytes()).unwrap();
        assert_eq!(found[0].depends, ["crates/b"]);
        let text = metadata(&[("a", "/w/a/Cargo.toml", &[("lib", "/w/a/lib.rs")])]).replace(
            r#""dependencies":[]"#,
            r#""dependencies":[{"name":"b","path":"/x/b"}]"#,
        );
        assert_eq!(
            packages(text.as_bytes()),
            Err("the dependency /x/b of a lies outside the workspace /w".to_string())
        );
    }

    // spec: none - phase plan E0, 6.10, "Two trees": the copies hold the workspace only, so a root outside it cannot be rewritten and is an error, not a silent omission.
    #[test]
    fn a_root_outside_the_workspace_is_an_error() {
        let text = metadata(&[("a", "/w/a/Cargo.toml", &[("lib", "/elsewhere/lib.rs")])]);
        assert_eq!(
            packages(text.as_bytes()),
            Err("the target root /elsewhere/lib.rs of a lies outside the workspace /w".to_string())
        );
        let text = metadata(&[("a", "/w/a/Cargo.toml", &[("lib", "/w/a/../../x/lib.rs")])]);
        assert_eq!(
            packages(text.as_bytes()),
            Err(
                "the target root /w/a/../../x/lib.rs of a lies outside the workspace /w"
                    .to_string()
            )
        );
        // A root that only begins with the name of the workspace root.
        let text = metadata(&[("a", "/w/a/Cargo.toml", &[("lib", "/wx/lib.rs")])]);
        assert!(packages(text.as_bytes()).is_err());
    }

    // spec: none - phase plan E0, 6.10, "The environment of a test":
    // `CARGO_PKG_NAME`, `CARGO_PKG_VERSION` "and the other `CARGO_PKG_*`
    // values" as `cargo test` sets them. The values were read from the
    // environment of a unit test and an integration test under cargo
    // 1.100.1: authors joined by `:`, a field the manifest lacks as the
    // empty text, the pre-release without the build metadata.
    #[test]
    fn the_package_variables_are_those_cargo_test_sets() {
        let text = metadata(&[("a", "/w/a/Cargo.toml", &[("lib", "/w/a/lib.rs")])]).replace(
            r#""version":"0.0.0","#,
            r#""version":"1.20.3-beta.1+build.5","authors":["A <a@x>","B"],"description":null,"homepage":"https://h","license":"MIT","license_file":null,"readme":"README.md","repository":null,"rust_version":"1.80","#,
        );
        let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
        assert_eq!(
            packages(text.as_bytes()).unwrap()[0].variables,
            [
                pair("CARGO_PKG_AUTHORS", "A <a@x>:B"),
                pair("CARGO_PKG_DESCRIPTION", ""),
                pair("CARGO_PKG_HOMEPAGE", "https://h"),
                pair("CARGO_PKG_LICENSE", "MIT"),
                pair("CARGO_PKG_LICENSE_FILE", ""),
                pair("CARGO_PKG_NAME", "a"),
                pair("CARGO_PKG_README", "README.md"),
                pair("CARGO_PKG_REPOSITORY", ""),
                pair("CARGO_PKG_RUST_VERSION", "1.80"),
                pair("CARGO_PKG_VERSION", "1.20.3-beta.1+build.5"),
                pair("CARGO_PKG_VERSION_MAJOR", "1"),
                pair("CARGO_PKG_VERSION_MINOR", "20"),
                pair("CARGO_PKG_VERSION_PATCH", "3"),
                pair("CARGO_PKG_VERSION_PRE", "beta.1"),
            ]
        );
        // A plain version; the helper's package has no other field.
        let plain = metadata(&[("b", "/w/b/Cargo.toml", &[("lib", "/w/b/lib.rs")])]);
        let variables = &packages(plain.as_bytes()).unwrap()[0].variables;
        assert_eq!(variables.len(), 14);
        assert!(variables.contains(&pair("CARGO_PKG_VERSION_PATCH", "0")));
        assert!(variables.contains(&pair("CARGO_PKG_VERSION_PRE", "")));
        assert!(variables.contains(&pair("CARGO_PKG_AUTHORS", "")));
        // A version that is not major.minor.patch is an error.
        let wrong = plain.replace(r#""version":"0.0.0""#, r#""version":"1.2""#);
        assert_eq!(
            packages(wrong.as_bytes()),
            Err(
                "cargo metadata: package b has the version \"1.2\", not major.minor.patch"
                    .to_string()
            )
        );
    }

    // spec: none - phase plan E0, 6.10: a run that cannot read the metadata stops with an environment error naming what is missing.
    #[test]
    fn metadata_without_its_members_is_an_error() {
        assert_eq!(
            packages(b"not json"),
            Err("cargo metadata: not JSON".to_string())
        );
        assert_eq!(
            packages(br#"{"packages":[]}"#),
            Err("cargo metadata: no `workspace_root`".to_string())
        );
        assert_eq!(
            packages(br#"{"workspace_root":"/w","version":2,"packages":[]}"#),
            Err("cargo metadata: format version 2, not 1".to_string())
        );
        assert_eq!(
            packages(br#"{"workspace_root":"/w","version":1,"packages":[{"name":"a"}]}"#),
            Err("cargo metadata: package a has no `manifest_path`".to_string())
        );
    }
}
