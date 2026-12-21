#![forbid(unsafe_code)]
//! Shared syntax and outcome rules for requirement verification.
#![no_std]

/// Portable IDs double as keys in reports and evidence files.
pub fn valid_id(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c))
}

/// Strongest adverse outcome wins when evidence is combined.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Status {
    /// Every configured check passed.
    Verified,
    /// Evidence is missing or stale.
    Incomplete,
    /// A check failed.
    Failed,
}

impl Status {
    /// Stable text for machine and human reports.
    pub fn label(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Incomplete => "incomplete",
            Self::Failed => "failed",
        }
    }
}
