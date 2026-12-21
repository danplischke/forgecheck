#![forbid(unsafe_code)]
//! Requirement verification for the current trusted workspace.
//! The caller selects the working directory before entering the engine.
//! Do not change the process directory or environment while a run is active.
pub use evidence::run;
pub use forgecheck_core::Status;
use forgecheck_syntax::toml;
use std::{fs, path::Path};
mod analysis;
mod context;
mod evidence;
mod execution;
mod impact;
mod legacy;
mod registry;
mod runner;
mod store;

/// Operations supported by the evidence engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request<'a> {
    /// Execute all requirements or one selected ID.
    Verify(Option<&'a str>),
    /// Run only the locally affected rows.
    VerifyImpacted,
    /// Read all results.
    Report,
    /// Read results for one requirement.
    Explain(&'a str),
    /// Preview affected rows across targets.
    Impact,
    /// Find the first failing or incomplete requirement.
    Next,
}

/// One requirement aggregated across configured targets.
#[derive(Debug)]
pub struct Row {
    /// Stable registry identifier.
    pub id: String,
    /// Claim as provided by the registry adapter.
    pub description: String,
    /// Optional location in a source document.
    pub source: Option<String>,
    /// Worst outcome across targets.
    pub status: Status,
    /// Human-readable diagnostics and observations.
    pub details: Vec<String>,
}

/// Results before CLI formatting or exit-code mapping.
#[derive(Debug)]
pub struct Report {
    /// Selected requirements in registry ID order.
    pub rows: Vec<Row>,
    /// Ephemeral test runner output, excluded from saved records.
    pub diagnostics: Vec<String>,
    /// Whether this operation failed its configured gate.
    pub failed: bool,
}

/// Check registry expectations before dispatching workspace gates.
pub fn check_registry() -> Result<(), String> {
    if !Path::new("requirements.toml").is_file()
        && (Path::new("target/forgecheck/native-registry").exists()
            || (!Path::new("spec-coverage/documents.tsv").is_file()
                && Path::new("forgecheck.toml").exists()
                && registry::Policy::load()?.ratchet))
    {
        return Err("required requirements.toml is missing".into());
    }
    Ok(())
}

/// Read the workspace configuration shared with command tiers.
pub fn config() -> Result<toml::Table, String> {
    let text =
        fs::read_to_string("forgecheck.toml").map_err(|e| format!("forgecheck.toml: {e}"))?;
    let config = toml::parse(&text).map_err(|e| e.to_string())?;
    // A misspelled section must not silently disable the checks it configures.
    for entry in &config.entries {
        if !matches!(
            entry.key.as_str(),
            "lint" | "platforms" | "policy" | "tiers" | "verification"
        ) {
            return Err(format!(
                "forgecheck.toml:{}: unknown section {}",
                entry.line, entry.key
            ));
        }
    }
    Ok(config)
}
