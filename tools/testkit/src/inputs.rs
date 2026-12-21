//! The generated benchmark inputs of phase plan E1, 4.8 that more than one
//! crate reads: `gen:classic-10k` (the parser and xref benchmarks of
//! `pdf-syntax`, the open of `pdf-doc`, and `gen:objstm-10k`, which is
//! made from it), `gen:repair-100m` (the repair of `pdf-doc`) and
//! `gen:big-1g` (the test PR16 and the benchmark `info/big-1g` of
//! `example-cli`). Each is made without randomness, so its bytes and hash never change.

pub mod big_1g;
pub mod classic;
pub mod repair_100m;
