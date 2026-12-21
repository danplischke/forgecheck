//! A deflate encoder for the tests (phase plan E1, 4.5; U3-E1), written
//! from RFC 1951: stored blocks (3.2.4), blocks with the fixed codes
//! (3.2.6) and with dynamic codes (3.2.7), matches found greedily with
//! one hash candidate per position (the LZ77 of 2 and 4, without the
//! search of a real compressor). It is meant to be plainly right, not
//! small or fast. The zlib wrapper of RFC 1950, 2.2 is added by [`zlib`].
//!
//! Used by the tests and the benchmark of `pdf-filters`, and by
//! `cargo xtask fontdata`, which packs data of `pdf-font`.

use crate::bits::{BitWriter, canonical};

/// The kind of a block (RFC 1951, 3.2.3, BTYPE).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 00: no compression.
    Stored,
    /// 01: the fixed codes.
    Fixed,
    /// 10: codes of its own.
    Dynamic,
}

/// An element of the compressed data (RFC 1951, 3.2.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    /// A literal byte.
    Literal(u8),
    /// <length, backward distance>: length 3 to 258, distance 1 to 32768.
    Match(u16, u16),
}

/// RFC 1951, 3.2.5: the first length of the codes 257 to 285, and their
/// extra bits.
const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
/// RFC 1951, 3.2.5: the first distance of the codes 0 to 29, and their
/// extra bits.
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// RFC 1951, 3.2.7: the order of the code-length code's lengths.
const CLEN_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// The code, its extra value and the number of extra bits of `value` in a
/// table of first values: the last entry not above it.
fn code_of(value: u16, base: &[u16], extra: &[u32]) -> (usize, u32, u32) {
    let index = base.iter().rposition(|&first| first <= value).unwrap_or(0);
    let first = base.get(index).copied().unwrap_or(0);
    let bits = extra.get(index).copied().unwrap_or(0);
    (index, u32::from(value - first), bits)
}

/// The code lengths of RFC 1951, 3.2.6.
pub fn fixed_lengths() -> (Vec<u8>, Vec<u8>) {
    let lit = (0..288)
        .map(|symbol| match symbol {
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        })
        .collect();
    (lit, vec![5; 30])
}

/// Huffman code lengths of at most `limit` bits for the frequencies
/// `freq` (0 for an unused symbol), from repeated merging of the two
/// lightest groups; frequencies are halved until the limit holds. Two or
/// more symbols must be used.
fn huffman_lengths(freq: &[u32], limit: u8) -> Vec<u8> {
    let mut freq = freq.to_vec();
    loop {
        let mut lengths = vec![0u8; freq.len()];
        let mut groups: Vec<(u64, Vec<usize>)> = freq
            .iter()
            .enumerate()
            .filter(|&(_, &f)| f > 0)
            .map(|(symbol, &f)| (u64::from(f), vec![symbol]))
            .collect();
        while groups.len() > 1 {
            groups.sort_by_key(|group| core::cmp::Reverse(group.0));
            let (Some(a), Some(b)) = (groups.pop(), groups.pop()) else {
                break;
            };
            let mut members = a.1;
            members.extend(b.1);
            for &symbol in &members {
                if let Some(length) = lengths.get_mut(symbol) {
                    *length += 1;
                }
            }
            groups.push((a.0 + b.0, members));
        }
        if lengths.iter().all(|&length| length <= limit) {
            return lengths;
        }
        for f in freq.iter_mut().filter(|f| **f > 0) {
            *f = f.div_ceil(2);
        }
    }
}

/// Writes `code` of `lengths` for `symbol`.
fn put(w: &mut BitWriter, codes: &[u32], lengths: &[u8], symbol: usize) {
    let length = lengths.get(symbol).copied().unwrap_or(0);
    w.code(codes.get(symbol).copied().unwrap_or(0), u32::from(length));
}

/// Writes `tokens` and the end code with the given code lengths.
fn put_tokens(w: &mut BitWriter, tokens: &[Token], lit: &[u8], dist: &[u8]) {
    let lit_codes = canonical(lit);
    let dist_codes = canonical(dist);
    for &token in tokens {
        match token {
            Token::Literal(byte) => put(w, &lit_codes, lit, usize::from(byte)),
            Token::Match(length, distance) => {
                let (index, value, bits) = code_of(length, &LENGTH_BASE, &LENGTH_EXTRA);
                put(w, &lit_codes, lit, 257 + index);
                w.bits(value, bits);
                let (index, value, bits) = code_of(distance, &DIST_BASE, &DIST_EXTRA);
                put(w, &dist_codes, dist, index);
                w.bits(value, bits);
            }
        }
    }
    put(w, &lit_codes, lit, 256);
}

/// The code lengths `all` written with the repeat codes 16, 17 and 18
/// (RFC 1951, 3.2.7): each a symbol and the value of its extra bits.
fn run_lengths(all: &[u8]) -> Vec<(u8, u32)> {
    let mut items = Vec::new();
    let mut rest = all;
    while let Some(&value) = rest.first() {
        let mut run = rest.iter().take_while(|&&length| length == value).count();
        rest = rest.get(run..).unwrap_or(&[]);
        if value == 0 {
            while run >= 11 {
                let n = run.min(138);
                items.push((18, (n - 11) as u32));
                run -= n;
            }
            if run >= 3 {
                items.push((17, (run - 3) as u32));
                run = 0;
            }
        } else {
            items.push((value, 0));
            run -= 1;
            while run >= 3 {
                let n = run.min(6);
                items.push((16, (n - 3) as u32));
                run -= n;
            }
        }
        items.extend(core::iter::repeat_n((value, 0), run));
    }
    items
}

/// Counts one use of `symbol`.
fn bump(freq: &mut [u32], symbol: usize) {
    if let Some(f) = freq.get_mut(symbol) {
        *f += 1;
    }
}

/// Writes a block of `tokens` with dynamic codes (RFC 1951, 3.2.7).
fn put_dynamic(w: &mut BitWriter, tokens: &[Token], last: bool) {
    let mut lit_freq = vec![0u32; 286];
    let mut dist_freq = vec![0u32; 30];
    for &token in tokens {
        match token {
            Token::Literal(byte) => bump(&mut lit_freq, usize::from(byte)),
            Token::Match(length, distance) => {
                bump(
                    &mut lit_freq,
                    257 + code_of(length, &LENGTH_BASE, &LENGTH_EXTRA).0,
                );
                bump(&mut dist_freq, code_of(distance, &DIST_BASE, &DIST_EXTRA).0);
            }
        }
    }
    bump(&mut lit_freq, 256);
    // A complete literal code needs two symbols; a lone end code gets a
    // partner that is never written.
    if lit_freq.iter().filter(|&&f| f > 0).count() < 2 {
        bump(&mut lit_freq, 0);
    }
    let lit = huffman_lengths(&lit_freq, 15);
    // 3.2.7, lines 713-719: no distance code is one length of 0; one
    // distance code has one bit.
    let dist = match dist_freq.iter().filter(|&&f| f > 0).count() {
        0 => vec![0],
        1 => dist_freq.iter().map(|&f| u8::from(f > 0)).collect(),
        _ => huffman_lengths(&dist_freq, 15),
    };
    let used = |lengths: &[u8], least: usize| {
        lengths
            .iter()
            .rposition(|&length| length > 0)
            .map_or(least, |last| (last + 1).max(least))
    };
    let hlit = used(&lit, 257);
    let hdist = used(&dist, 1);
    let mut all = lit.get(..hlit).unwrap_or(&[]).to_vec();
    all.extend(dist.get(..hdist).unwrap_or(&[]));
    let items = run_lengths(&all);

    let mut clen_freq = vec![0u32; 19];
    for &(symbol, _) in &items {
        bump(&mut clen_freq, usize::from(symbol));
    }
    // The code-length code must be complete too.
    if clen_freq.iter().filter(|&&f| f > 0).count() < 2 {
        let spare = if clen_freq.first() == Some(&0) { 0 } else { 1 };
        bump(&mut clen_freq, spare);
    }
    let clen = huffman_lengths(&clen_freq, 7);
    let hclen = CLEN_ORDER
        .iter()
        .rposition(|&symbol| clen.get(symbol).is_some_and(|&length| length > 0))
        .map_or(4, |last| (last + 1).max(4));

    w.bits(u32::from(last), 1).bits(2, 2);
    w.bits((hlit - 257) as u32, 5)
        .bits((hdist - 1) as u32, 5)
        .bits((hclen - 4) as u32, 4);
    for &symbol in CLEN_ORDER.iter().take(hclen) {
        w.bits(u32::from(clen.get(symbol).copied().unwrap_or(0)), 3);
    }
    let clen_codes = canonical(&clen);
    for &(symbol, extra) in &items {
        put(w, &clen_codes, &clen, usize::from(symbol));
        match symbol {
            16 => w.bits(extra, 2),
            17 => w.bits(extra, 3),
            18 => w.bits(extra, 7),
            _ => w,
        };
    }
    put_tokens(w, tokens, &lit, &dist);
}

/// Writes one block of `kind` holding `tokens`, which must decode to
/// `data` when the kind is [`Kind::Stored`].
fn put_block(w: &mut BitWriter, kind: Kind, data: &[u8], tokens: &[Token], last: bool) {
    match kind {
        Kind::Stored => {
            // 3.2.4: at most 65535 bytes a block.
            let mut parts = data.chunks(65535).peekable();
            if parts.peek().is_none() {
                put_stored(w, &[], last);
            }
            while let Some(part) = parts.next() {
                put_stored(w, part, last && parts.peek().is_none());
            }
        }
        Kind::Fixed => {
            let (lit, dist) = fixed_lengths();
            w.bits(u32::from(last), 1).bits(1, 2);
            put_tokens(w, tokens, &lit, &dist);
        }
        Kind::Dynamic => put_dynamic(w, tokens, last),
    }
}

fn put_stored(w: &mut BitWriter, part: &[u8], last: bool) {
    let len = part.len() as u16;
    w.bits(u32::from(last), 1).bits(0, 2);
    w.bytes(&len.to_le_bytes()).bytes(&(!len).to_le_bytes());
    w.bytes(part);
}

/// Greedy matching over the whole input, one hash candidate per
/// position, references reaching back into earlier blocks.
struct Matcher {
    head: Vec<usize>,
}

impl Matcher {
    const HASH: usize = 1 << 15;

    fn new() -> Self {
        Self {
            head: vec![0; Self::HASH],
        }
    }

    fn hash(data: &[u8], at: usize) -> Option<usize> {
        let three = data.get(at..at + 3)?;
        let mut h = 0usize;
        for &byte in three {
            h = (h << 5 ^ usize::from(byte)) & (Self::HASH - 1);
        }
        Some(h)
    }

    /// The tokens of `data[start..end]`.
    fn tokens(&mut self, data: &[u8], start: usize, end: usize) -> Vec<Token> {
        let mut tokens = Vec::new();
        let mut at = start;
        while at < end {
            let mut length = 0;
            let mut distance = 0;
            if let Some(h) = Self::hash(data, at).filter(|_| at + 3 <= end) {
                let slot = self.head.get_mut(h);
                if let Some(slot) = slot {
                    if let Some(from) = slot.checked_sub(1).filter(|&from| at - from <= 32768) {
                        let most = (end - at).min(258);
                        length = (0..most)
                            .take_while(|&i| data.get(from + i) == data.get(at + i))
                            .count();
                        distance = at - from;
                    }
                    *slot = at + 1;
                }
            }
            if length >= 3 {
                tokens.push(Token::Match(length as u16, distance as u16));
                for i in 1..length {
                    let h = Self::hash(data, at + i);
                    if let Some(slot) = h.and_then(|h| self.head.get_mut(h)) {
                        *slot = at + i + 1;
                    }
                }
                at += length;
            } else {
                tokens.push(Token::Literal(data.get(at).copied().unwrap_or(0)));
                at += 1;
            }
        }
        tokens
    }
}

/// Raw deflate data of `data`: blocks of the kinds and input sizes of
/// `blocks` (a size of 0 counts as 1), taken in turn and repeated until
/// the data end. Empty data make one empty block of the first kind.
pub fn deflate(data: &[u8], blocks: &[(Kind, usize)]) -> Vec<u8> {
    let mut w = BitWriter::new();
    let mut matcher = Matcher::new();
    let mut start = 0;
    let mut plan = blocks.iter().copied().cycle();
    loop {
        let (kind, size) = plan.next().unwrap_or((Kind::Fixed, data.len()));
        let end = (start + size.max(1)).min(data.len());
        let tokens = match kind {
            Kind::Stored => Vec::new(),
            _ => matcher.tokens(data, start, end),
        };
        let last = end == data.len();
        put_block(
            &mut w,
            kind,
            data.get(start..end).unwrap_or(&[]),
            &tokens,
            last,
        );
        if last {
            return w.finish();
        }
        start = end;
    }
}

/// Raw deflate data of one final block of `kind` (fixed or dynamic)
/// holding exactly `tokens`.
pub fn deflate_tokens(tokens: &[Token], kind: Kind) -> Vec<u8> {
    let mut w = BitWriter::new();
    put_block(&mut w, kind, &[], tokens, true);
    w.finish()
}

/// Raw deflate data of `blocks`, each of `kind` (fixed or dynamic) holding
/// exactly its tokens, whose references may reach into those before.
pub fn deflate_blocks(blocks: &[Vec<Token>], kind: Kind) -> Vec<u8> {
    let mut w = BitWriter::new();
    let mut rest = blocks.iter().peekable();
    while let Some(tokens) = rest.next() {
        put_block(&mut w, kind, &[], tokens, rest.peek().is_none());
    }
    w.finish()
}

/// Raw deflate data of `prefix` in stored blocks, then one final block of
/// `kind` (fixed or dynamic) holding exactly `tokens`, whose references
/// may reach into the prefix (RFC 1951, 3.2.3: a reference may cross
/// blocks).
pub fn deflate_after(prefix: &[u8], tokens: &[Token], kind: Kind) -> Vec<u8> {
    let mut w = BitWriter::new();
    put_block(&mut w, Kind::Stored, prefix, &[], false);
    put_block(&mut w, kind, &[], tokens, true);
    w.finish()
}

/// The Adler-32 checksum of RFC 1950, 2.2, a byte at a time.
pub fn adler32(data: &[u8]) -> u32 {
    let (mut s1, mut s2) = (1u32, 0u32);
    for &byte in data {
        s1 = (s1 + u32::from(byte)) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    s2 << 16 | s1
}

/// A zlib stream (RFC 1950, 2.2) of the deflate data `deflated` of
/// `data`: CMF 78 (deflate, 32K window), FLG 9C (default level, FCHECK),
/// then ADLER32, most significant byte first.
pub fn zlib(deflated: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x9C];
    out.extend_from_slice(deflated);
    out.extend(adler32(data).to_be_bytes());
    out
}
