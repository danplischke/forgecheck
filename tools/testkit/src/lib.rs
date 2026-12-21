//! `testkit`: what the project's tools and tests share, written here so that
//! nothing has to be fetched (rules, "Dependencies"). Phase plan E0, 2.2.
//!
//! No dependencies, no `unsafe`, and no access to the file system, the clock
//! or threads: every function works on what the caller hands it.
#![forbid(unsafe_code)]

pub mod args;
pub mod bench;
pub mod bits;
pub mod deflate;
pub mod fontgen;
pub mod inputs;
pub mod json;
pub mod ppm;
pub mod prng;
pub mod prop;
pub mod rustlex;
pub mod sha256;
pub mod tsv;
