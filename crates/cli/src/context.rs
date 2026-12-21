//! Host-local build inputs. Evidence contains only a digest, never environment values.
use crate::{
    registry::{Policy, Registry, Result},
    runner,
};
use std::{collections::BTreeSet, env, path::Path, process::Command};
use testkit::sha256;

pub fn discover(source: &str, names: &mut BTreeSet<String>) {
    if !source.contains("env") || !source.contains('!') {
        return;
    }
    let tokens = xtask::mutants::schema::code(source);
    for window in tokens.windows(4) {
        if let [name, bang, open, key] = window
            && matches!(name.span.text(source), Some("env" | "option_env"))
            && bang.span.text(source) == Some("!")
            && matches!(open.span.text(source), Some("(" | "[" | "{"))
            && let Some(literal) = key.span.text(source)
            && let Some((_, tail)) = literal.split_once('"')
            && let Some((key, _)) = tail.rsplit_once('"')
            && !key.contains(['=', '\\', '\0'])
        {
            names.insert(key.into());
        }
    }
}

pub struct Context {
    pub host: String,
    digest: String,
}

impl Context {
    pub fn capture(registry: &Registry, policy: &Policy) -> Result<Self> {
        let mut bytes = Vec::new();
        let mut add = |value: &[u8]| {
            bytes.extend_from_slice(&(value.len() as u64).to_le_bytes());
            bytes.extend_from_slice(value);
        };
        let mut names = registry.environment.clone();
        names.extend(policy.environment.iter().cloned());
        let host = if Path::new("Cargo.toml").exists() {
            let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
            let version = runner::output(Command::new(rustc).arg("-vV"))?;
            add(version.as_bytes());
            add(runner::output(Command::new("cargo").arg("--version"))?.as_bytes());
            names.extend(
                [
                    "RUSTC",
                    "RUSTUP_TOOLCHAIN",
                    "RUSTC_WRAPPER",
                    "RUSTC_WORKSPACE_WRAPPER",
                    "CARGO_BUILD_TARGET",
                    "CARGO_ENCODED_RUSTFLAGS",
                    "RUSTFLAGS",
                    "CARGO_BUILD_RUSTFLAGS",
                    "LLVM_BIN",
                ]
                .map(String::from),
            );
            names.extend(
                env::vars_os()
                    .filter_map(|(name, _)| name.into_string().ok())
                    .filter(|n| {
                        n.starts_with("CARGO_PROFILE_")
                            || (n.starts_with("CARGO_TARGET_") && n.ends_with("_RUSTFLAGS"))
                    }),
            );
            version
                .lines()
                .find_map(|s| s.strip_prefix("host: ").map(String::from))
                .ok_or("unknown rustc host")?
        } else {
            format!("{}-{}", env::consts::ARCH, env::consts::OS)
        };
        if registry
            .requirements
            .values()
            .flat_map(|r| &r.links)
            .any(|l| l.file.extension().is_some_and(|s| s == "py"))
        {
            names.extend(["PYTHON", "PYTHONPATH", "PYTHONOPTIMIZE"].map(String::from));
            let python = env::var_os("PYTHON").unwrap_or_else(|| "python3".into());
            add(runner::output(Command::new(python).args([
                "-B",
                "-c",
                "import sys; print(sys.executable,sys.version)",
            ]))?
            .as_bytes());
        }
        for name in names {
            add(name.as_bytes());
            if let Some(value) = env::var_os(name) {
                add(&[1]);
                add(value.as_encoded_bytes());
            } else {
                add(&[0]);
            }
        }
        let digest = sha256::hex(&sha256::digest(&bytes).map_err(|_| "build context too large")?);
        Ok(Self { host, digest })
    }

    pub fn stamp(&self) -> &str {
        &self.digest
    }

    pub fn accepts(&self, target: &str, stamp: &str) -> bool {
        // Imported target records describe the producing host's environment.
        target != self.host || self.digest == stamp
    }
}
