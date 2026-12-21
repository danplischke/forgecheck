//! The error type of `xtask` and the exit code each error maps to.

use std::fmt;

/// One finding of a gate: a stable code, a place, and one line of text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Stable code, for example `TC001`. Demos assert on it.
    pub code: &'static str,
    /// `file:line` relative to the repository root.
    pub location: String,
    /// One line of text for a person.
    pub text: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}: {}", self.code, self.location, self.text)
    }
}

/// Why a command did not pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XtaskError {
    /// The command line is wrong. Exit code 2.
    Usage(String),
    /// Something the command needs is missing or unusable (a program, a
    /// file, a toolchain). Exit code 2.
    Environment(String),
    /// The gate ran and rejected something. Exit code 1.
    Findings(Vec<Finding>),
    /// A gate step exited with a code other than 0. Exit code 1.
    StepFailed(String),
}

impl XtaskError {
    /// The process exit code for this error.
    pub fn exit_code(&self) -> u8 {
        match self {
            XtaskError::Findings(_) | XtaskError::StepFailed(_) => 1,
            XtaskError::Usage(_) | XtaskError::Environment(_) => 2,
        }
    }
}

impl fmt::Display for XtaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            XtaskError::Usage(text) => write!(f, "usage: {text}"),
            XtaskError::Environment(text) => write!(f, "environment: {text}"),
            XtaskError::StepFailed(text) => write!(f, "failed: {text}"),
            XtaskError::Findings(findings) => {
                for (i, finding) in findings.iter().enumerate() {
                    if i > 0 {
                        writeln!(f)?;
                    }
                    write!(f, "{finding}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for XtaskError {}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: none - phase plan E0, section 2, conventions for every tool:
    // "exit 0 = pass, 1 = findings, 2 = usage or environment error".
    #[test]
    fn exit_codes_are_1_for_findings_and_2_for_usage_or_environment() {
        assert_eq!(XtaskError::Findings(Vec::new()).exit_code(), 1);
        assert_eq!(XtaskError::StepFailed(String::new()).exit_code(), 1);
        assert_eq!(XtaskError::Usage(String::new()).exit_code(), 2);
        assert_eq!(XtaskError::Environment(String::new()).exit_code(), 2);
    }

    // spec: none - phase plan E0, section 2: "Every finding has a stable
    // code, a `file:line` and one line of text".
    #[test]
    fn finding_prints_code_place_and_text_on_one_line() {
        let finding = Finding {
            code: "TC001",
            location: "rust-toolchain.toml:5".to_string(),
            text: "compiler is 1.99.0".to_string(),
        };
        assert_eq!(
            finding.to_string(),
            "TC001 rust-toolchain.toml:5: compiler is 1.99.0"
        );
    }
}
