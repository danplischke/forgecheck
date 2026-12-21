//! `provenance-scan`: compares our source with a reference tree and reports
//! what looks copied. Phase plan E0, 2.8 and 6.11; CLAUDE.md, rule 5 and
//! "Code provenance". The scanner is a tripwire; rule 5 itself remains the
//! control.
#![forbid(unsafe_code)]

pub mod allow;
pub mod classes;
pub mod cli;
pub mod index;
pub mod numeric;
pub mod raw;
pub mod scan;
pub mod shingle;
pub mod winnow;
