//! SHA-256, written from FIPS 180-4 (`specs/crypto/FIPS-180-4_SHA.pdf`):
//! the functions of section 4.1.2, the constants of 4.2.2, the padding of
//! 5.1.1, the initial hash value of 5.3.3 and the hash computation of 6.2.2,
//! step by step as printed. The tools use it for corpus manifests, pinned
//! downloads and trace hashes (phase plan E0, 2.2).
//!
//! Page numbers in comments are the printed ones, with the page of the PDF
//! in parentheses.

use std::fmt;

/// The longest message, in bytes: 2^61 − 1. FIPS 180-4, 6.2, p. 21 (PDF
/// page 26), allows a length of less than 2^64 bits, and the tools hash
/// whole bytes.
pub const MAX_MESSAGE_BYTES: u64 = (1 << 61) - 1;

/// The message would be longer than [`MAX_MESSAGE_BYTES`], which SHA-256
/// does not define a digest for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageTooLong;

impl fmt::Display for MessageTooLong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the message is longer than SHA-256 allows (2^64 bits or more)")
    }
}

impl std::error::Error for MessageTooLong {}

/// Sees the intermediate values of the computation. Production code uses
/// [`NoObserver`], whose methods are empty; the tests record the values and
/// compare them with those the NIST examples document prints.
trait Observer {
    /// The initial hash value H(0), when a computation begins.
    // mutant-equivalent: the default body is empty, so returning at once does the same; only
    // the tests' observer overrides it
    fn initial(&mut self, _hash: &[u32; 8]) {}
    /// A block of the padded message, before it is processed.
    // mutant-equivalent: the default body is empty, so returning at once does the same; only
    // the tests' observer overrides it
    fn block(&mut self, _block: &[u8; 64]) {}
    /// The message schedule W[0] to W[63] of the block (6.2.2 step 1).
    // mutant-equivalent: the default body is empty, so returning at once does the same; only
    // the tests' observer overrides it
    fn schedule(&mut self, _w: &[u32; 64]) {}
    /// The working variables a to h after round `t` (6.2.2 step 3).
    // mutant-equivalent: the default body is empty, so returning at once does the same; only
    // the tests' observer overrides it
    fn round(&mut self, _t: usize, _variables: &[u32; 8]) {}
    /// The hash value before the block, the working variables after round
    /// 63, and the hash value after the additions of 6.2.2 step 4.
    // mutant-equivalent: the default body is empty, so returning at once does the same; only
    // the tests' observer overrides it
    fn step4(&mut self, _before: &[u32; 8], _variables: &[u32; 8], _after: &[u32; 8]) {}
}

/// Observes nothing.
#[derive(Debug, Clone, Copy, Default)]
struct NoObserver;

impl Observer for NoObserver {}

/// The streaming computation, with its observer.
#[derive(Debug, Clone)]
struct Core<O> {
    /// H(i−1): the hash value after the blocks processed so far.
    hash: [u32; 8],
    /// The bytes of the block that is not yet complete: the first
    /// `length mod 64` are meaningful.
    buffer: [u8; 64],
    /// The number of message bytes accepted, at most [`MAX_MESSAGE_BYTES`].
    length: u64,
    observer: O,
}

/// Computes a digest from a message that arrives in pieces.
///
/// ```
/// use testkit::sha256::{Hasher, digest, hex};
/// let mut hasher = Hasher::new();
/// hasher.update(b"ab")?;
/// hasher.update(b"c")?;
/// assert_eq!(hasher.finish(), digest(b"abc")?);
/// assert_eq!(
///     hex(&digest(b"abc")?),
///     "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
/// );
/// # Ok::<(), testkit::sha256::MessageTooLong>(())
/// ```
#[derive(Debug, Clone)]
pub struct Hasher {
    core: Core<NoObserver>,
}

impl Default for Hasher {
    fn default() -> Hasher {
        Hasher::new()
    }
}

impl Hasher {
    /// A hasher that has seen no bytes.
    pub fn new() -> Hasher {
        Hasher {
            core: Core::new(NoObserver),
        }
    }

    /// Appends `data` to the message. When the message would become longer
    /// than [`MAX_MESSAGE_BYTES`], nothing is appended and the hasher stays
    /// usable.
    pub fn update(&mut self, data: &[u8]) -> Result<(), MessageTooLong> {
        self.core.update(data)
    }

    /// The digest of everything appended.
    pub fn finish(self) -> [u8; 32] {
        self.core.finish().0
    }
}

/// The SHA-256 digest of `message`.
pub fn digest(message: &[u8]) -> Result<[u8; 32], MessageTooLong> {
    let mut hasher = Hasher::new();
    hasher.update(message)?;
    Ok(hasher.finish())
}

/// `bytes` in hex digits, two per byte, lower case, the high four bits of
/// each byte first (FIPS 180-4, 3.1, p. 7 (PDF page 12)).
pub fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        for four_bits in [byte >> 4, byte & 0x0f] {
            // mutant-equivalent: `four_bits` is at most 15, and radix 17 gives the same digit
            // as radix 16 for every value below 16
            if let Some(digit) = char::from_digit(u32::from(four_bits), 16) {
                text.push(digit);
            }
        }
    }
    text
}

/// The constants K0 to K63 of 4.2.2, p. 11 (PDF page 16), in reading order.
/// A test compares them with the text of that page.
const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// The initial hash value H(0) of 5.3.3, p. 15 (PDF page 20). A test
/// compares it with the text of that page.
const H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// The word that four bytes represent, most significant first (3.1, item 2).
fn word(bytes: [u8; 4]) -> u32 {
    u32::from_be_bytes(bytes)
}

/// The four bytes of a word, most significant first.
fn word_bytes(word: u32) -> [u8; 4] {
    word.to_be_bytes()
}

/// A 64-bit integer Z = 2^32 X + Y as the pair of words (x, y) (3.1, item
/// 3).
fn length_words(bits: u64) -> [u32; 2] {
    let high = u32::try_from(bits >> 32).unwrap_or(u32::MAX);
    let low = u32::try_from(bits & 0xffff_ffff).unwrap_or(u32::MAX);
    [high, low]
}

/// Addition modulo 2^32 (3.2, item 2).
fn add(x: u32, y: u32) -> u32 {
    x.wrapping_add(y)
}

/// SHR n(x) = x >> n, for n below 32 (3.2, item 3).
fn shr(x: u32, n: u32) -> u32 {
    x >> n
}

/// ROTR n(x) = (x >> n) | (x << 32 - n), for n below 32 (3.2, item 4).
fn rotr(x: u32, n: u32) -> u32 {
    x.rotate_right(n)
}

/// Formula (4.2).
fn ch(x: u32, y: u32, z: u32) -> u32 {
    // mutant-equivalent: `x & y` and `!x & z` share no set bit, so `^` and `|` give the same
    // word (`ch_and_maj_with_or_in_place_of_xor_agree`)
    (x & y) ^ (!x & z)
}

/// Formula (4.3).
fn maj(x: u32, y: u32, z: u32) -> u32 {
    // mutant-equivalent: (the second `^` only) where a bit of `y & z` is 1, the bits of `x & y`
    // and `x & z` are equal and cancel, so `^` and `|` agree; where it is 0 they agree anyway
    (x & y) ^ (x & z) ^ (y & z)
}

/// Formula (4.4).
fn big_sigma0(x: u32) -> u32 {
    rotr(x, 2) ^ rotr(x, 13) ^ rotr(x, 22)
}

/// Formula (4.5).
fn big_sigma1(x: u32) -> u32 {
    rotr(x, 6) ^ rotr(x, 11) ^ rotr(x, 25)
}

/// Formula (4.6).
fn small_sigma0(x: u32) -> u32 {
    rotr(x, 7) ^ rotr(x, 18) ^ shr(x, 3)
}

/// Formula (4.7).
fn small_sigma1(x: u32) -> u32 {
    rotr(x, 17) ^ rotr(x, 19) ^ shr(x, 10)
}

/// `words[index]`. Every caller passes an index inside the array, so the
/// zero is never produced; it stands in place of a panic.
fn at(words: &[u32; 64], index: usize) -> u32 {
    // mutant-equivalent: every caller passes an index below 64, so the default is never
    // produced
    words.get(index).copied().unwrap_or(0)
}

/// 6.2.2, pp. 22-23 (PDF pages 27-28), steps 1 to 4 for one block: `hash`
/// is H(i-1) on entry and H(i) on return.
fn compress<O: Observer>(hash: &mut [u32; 8], block: &[u8; 64], observer: &mut O) {
    observer.block(block);

    // Step 1: W[t] = M[t] for t below 16, and
    // s1(W[t-2]) + W[t-7] + s0(W[t-15]) + W[t-16] from 16 to 63.
    // mutant-equivalent: step 1 writes all 64 words before any is read: 16 from the block, then
    // 16 to 63 in order, each computed only from earlier ones
    let mut w = [0u32; 64];
    let (message_words, _) = block.as_chunks::<4>();
    for (slot, bytes) in w.iter_mut().zip(message_words) {
        *slot = word(*bytes);
    }
    // mutant-equivalent: (`64` to `65` only) at t = 64 the reads stay inside the array and
    // `get_mut(64)` is None, so nothing more is written
    for t in 16..64 {
        let value = add(
            add(small_sigma1(at(&w, t - 2)), at(&w, t - 7)),
            add(small_sigma0(at(&w, t - 15)), at(&w, t - 16)),
        );
        if let Some(slot) = w.get_mut(t) {
            *slot = value;
        }
    }
    observer.schedule(&w);

    // Step 2: the working variables start as the hash value.
    let before = *hash;
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = before;

    // Step 3.
    for (t, (k, w)) in K.iter().zip(&w).enumerate() {
        let t1 = add(add(add(h, big_sigma1(e)), add(ch(e, f, g), *k)), *w);
        let t2 = add(big_sigma0(a), maj(a, b, c));
        h = g;
        g = f;
        f = e;
        e = add(d, t1);
        d = c;
        c = b;
        b = a;
        a = add(t1, t2);
        observer.round(t, &[a, b, c, d, e, f, g, h]);
    }

    // Step 4.
    let variables = [a, b, c, d, e, f, g, h];
    for (value, variable) in hash.iter_mut().zip(variables) {
        *value = add(variable, *value);
    }
    observer.step4(&before, &variables, hash);
}

impl<O: Observer> Core<O> {
    /// 6.2.1, step 1: the hash value is set to H(0).
    fn new(mut observer: O) -> Core<O> {
        observer.initial(&H0);
        Core {
            hash: H0,
            // mutant-equivalent: the bytes of `buffer` past `fill` are never read: `finish`
            // takes `fill` of them, `update` compresses it only when full
            buffer: [0; 64],
            length: 0,
            observer,
        }
    }

    /// The number of bytes waiting in `buffer`.
    fn fill(&self) -> usize {
        // mutant-equivalent: `length % 64` is below 64 and always fits a usize, so the default
        // is never produced
        usize::try_from(self.length % 64).unwrap_or(0)
    }

    fn update(&mut self, data: &[u8]) -> Result<(), MessageTooLong> {
        let total = u64::try_from(data.len())
            .ok()
            .and_then(|added| self.length.checked_add(added))
            .filter(|total| *total <= MAX_MESSAGE_BYTES)
            .ok_or(MessageTooLong)?;
        let fill = self.fill();
        let mut rest = data;
        // mutant-equivalent: (`>` to `>=` only) with fill 0 the branch copies the first block
        // into `buffer` and compresses it when it is full, as the block loop would, and copies
        // a shorter rest that the remainder loop then copies again
        if fill > 0 {
            // Complete the open block first.
            let space = self.buffer.get_mut(fill..).unwrap_or_default();
            let taken = space.len().min(rest.len());
            let (head, tail) = rest.split_at_checked(taken).unwrap_or((rest, &[]));
            for (slot, byte) in space.iter_mut().zip(head) {
                *slot = *byte;
            }
            rest = tail;
            if fill + taken == 64 {
                compress(&mut self.hash, &self.buffer, &mut self.observer);
            }
        }
        let (blocks, remainder) = rest.as_chunks::<64>();
        for block in blocks {
            compress(&mut self.hash, block, &mut self.observer);
        }
        for (slot, byte) in self.buffer.iter_mut().zip(remainder) {
            *slot = *byte;
        }
        self.length = total;
        Ok(())
    }

    /// Pads as 5.1.1, p. 13 (PDF page 18), says, processes what is left
    /// and returns H0 to H7 of the last block as 32 bytes.
    fn finish(mut self) -> ([u8; 32], O) {
        let fill = self.fill();
        // After the message and the one bit (with the seven zero bits that
        // complete its byte) come zero bytes up to 8 bytes before the end
        // of a block: of this block when the 9 bytes still fit, otherwise
        // of the next.
        let (zeros, count) = if fill < 56 {
            (55 - fill, 1)
        } else {
            // mutant-equivalent: (`2` to `3` only) `padded` is two blocks, so taking three
            // takes the same two
            (119 - fill, 2)
        };
        let bits = self.length << 3;
        let tail = self
            .buffer
            .iter()
            .copied()
            .take(fill)
            .chain(std::iter::once(0x80))
            .chain(std::iter::repeat_n(0, zeros))
            .chain(length_words(bits).into_iter().flat_map(word_bytes));
        // mutant-equivalent: with one block compressed the second is never read; with two,
        // `tail` writes all 128 bytes (fill + 1 + zeros + 8 = 128)
        let mut padded = [0u8; 128];
        for (slot, byte) in padded.iter_mut().zip(tail) {
            *slot = byte;
        }
        let (blocks, _) = padded.as_chunks::<64>();
        for block in blocks.iter().take(count) {
            compress(&mut self.hash, block, &mut self.observer);
        }
        // mutant-equivalent: the loop writes all 32 bytes, eight words of four
        let mut digest = [0u8; 32];
        for (slot, byte) in digest
            .iter_mut()
            .zip(self.hash.into_iter().flat_map(word_bytes))
        {
            *slot = byte;
        }
        (digest, self.observer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prng::Xoshiro256ss;
    use crate::tsv;

    /// The registered text of the standard, pages marked `<!-- page N -->`.
    static DOCUMENT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

    /// One line per row of `spec-coverage/SHA256-examples.tsv`: the row ID,
    /// the kind of value, the block, the index, and the values as the
    /// examples document prints them. Written by a program from
    /// `specs-text/crypto/NIST-SHA256-examples.md`, never from the output
    /// of this module.
    const EXAMPLES: &str = include_str!("../tests/data/sha256-examples.tsv");

    fn fips_page(page: u32) -> &'static str {
        let text = DOCUMENT.get_or_init(|| {
            let path = std::path::PathBuf::from(std::env::var_os("FORGECHECK_FIXTURES").unwrap());
            std::fs::read_to_string(path.join("specs-text/crypto/FIPS-180-4_SHA.md")).unwrap()
        });
        let start = text.find(&format!("<!-- page {page} -->")).unwrap();
        let end = text.find(&format!("<!-- page {} -->", page + 1)).unwrap();
        &text[start..end]
    }

    // ----- recording the computation -------------------------------------

    #[derive(Debug, Clone, PartialEq)]
    enum Event {
        Initial([u32; 8]),
        Block([u8; 64]),
        Schedule([u32; 64]),
        Round(usize, [u32; 8]),
        Step4([u32; 8], [u32; 8], [u32; 8]),
    }

    #[derive(Debug, Default)]
    struct Recorder(Vec<Event>);

    impl Observer for Recorder {
        fn initial(&mut self, hash: &[u32; 8]) {
            self.0.push(Event::Initial(*hash));
        }
        fn block(&mut self, block: &[u8; 64]) {
            self.0.push(Event::Block(*block));
        }
        fn schedule(&mut self, w: &[u32; 64]) {
            self.0.push(Event::Schedule(*w));
        }
        fn round(&mut self, t: usize, variables: &[u32; 8]) {
            self.0.push(Event::Round(t, *variables));
        }
        fn step4(&mut self, before: &[u32; 8], variables: &[u32; 8], after: &[u32; 8]) {
            self.0.push(Event::Step4(*before, *variables, *after));
        }
    }

    struct BlockTrace {
        bytes: [u8; 64],
        w: [u32; 64],
        rounds: Vec<[u32; 8]>,
        before: [u32; 8],
        variables: [u32; 8],
        after: [u32; 8],
    }

    struct Trace {
        initial: [u32; 8],
        blocks: Vec<BlockTrace>,
        digest: [u8; 32],
    }

    impl Trace {
        fn padded(&self) -> Vec<u8> {
            self.blocks.iter().flat_map(|b| b.bytes).collect()
        }
    }

    /// Finishes the computation and sorts what was recorded. The events
    /// must come as: the initial hash value once; then for every block the
    /// block, its schedule, rounds 0 to 63 in order, and step 4.
    fn trace_of(core: Core<Recorder>) -> Trace {
        let (digest, Recorder(events)) = core.finish();
        let mut events = events.into_iter();
        let Some(Event::Initial(initial)) = events.next() else {
            panic!("the first event is not the initial hash value");
        };
        let mut blocks = Vec::new();
        while let Some(event) = events.next() {
            let Event::Block(bytes) = event else {
                panic!("expected a block, found {event:?}");
            };
            let Some(Event::Schedule(w)) = events.next() else {
                panic!("no schedule after the block");
            };
            let mut rounds = Vec::new();
            for t in 0..64 {
                match events.next() {
                    Some(Event::Round(n, variables)) if n == t => rounds.push(variables),
                    other => panic!("round {t}: found {other:?}"),
                }
            }
            let Some(Event::Step4(before, variables, after)) = events.next() else {
                panic!("no step 4 after round 63");
            };
            blocks.push(BlockTrace {
                bytes,
                w,
                rounds,
                before,
                variables,
                after,
            });
        }
        Trace {
            initial,
            blocks,
            digest,
        }
    }

    fn trace(message: &[u8]) -> Trace {
        let mut core = Core::new(Recorder::default());
        core.update(message).unwrap();
        trace_of(core)
    }

    // ----- the examples data file ----------------------------------------

    struct Case {
        number: u32,
        kind: &'static str,
        block: usize,
        index: usize,
        values: &'static str,
    }

    /// The lines of the data file whose ID is `SHA256-examples:<name>:<n>`.
    fn cases(name: &str) -> Vec<Case> {
        let prefix = format!("SHA256-examples:{name}:");
        let number = |field: &str| {
            if field == "-" {
                0
            } else {
                field.parse().unwrap()
            }
        };
        tsv::rows_strict(EXAMPLES, 5)
            .unwrap()
            .into_iter()
            .filter_map(|row| {
                Some(Case {
                    number: row.fields[0].strip_prefix(&prefix)?.parse().unwrap(),
                    kind: row.fields[1],
                    block: number(row.fields[2]),
                    index: number(row.fields[3]),
                    values: row.fields[4],
                })
            })
            .collect()
    }

    fn words(values: &str) -> Vec<u32> {
        values
            .split(' ')
            .map(|word| {
                assert_eq!(word.len(), 8, "{values}");
                u32::from_str_radix(word, 16).unwrap()
            })
            .collect()
    }

    fn message_of(cases: &[Case]) -> &'static [u8] {
        let mut messages = cases.iter().filter(|case| case.kind == "message");
        let message = messages.next().unwrap().values.as_bytes();
        assert!(messages.next().is_none());
        message
    }

    /// Hashes the message of the example and compares every line of the
    /// data file for it with what the computation produced. The example
    /// must have exactly the lines numbered 1 to `last`.
    fn check_example(name: &str, last: u32) {
        let cases = cases(name);
        let mut numbers: Vec<u32> = cases.iter().map(|case| case.number).collect();
        numbers.sort_unstable();
        assert_eq!(numbers, (1..=last).collect::<Vec<u32>>());

        let message = message_of(&cases);
        let trace = trace(message);
        for case in &cases {
            let id = case.number;
            let block = || &trace.blocks[case.block - 1];
            match case.kind {
                "message" => assert_eq!(digest(message), Ok(trace.digest), "{name}:{id}"),
                "length" => {
                    let bits: usize = case.values.parse().unwrap();
                    assert_eq!(trace.digest.len() * 8, bits, "{name}:{id}");
                }
                "h0" => assert_eq!([trace.initial[case.index]][..], words(case.values)),
                "w" => assert_eq!(
                    [block().w[case.index]][..],
                    words(case.values),
                    "{name}:{id}"
                ),
                "round" => assert_eq!(
                    block().rounds[case.index][..],
                    words(case.values),
                    "{name}:{id}"
                ),
                "add" => assert_eq!(
                    [
                        block().before[case.index],
                        block().variables[case.index],
                        block().after[case.index]
                    ][..],
                    words(case.values),
                    "{name}:{id}"
                ),
                "digest" => {
                    let expected: Vec<u8> = words(case.values)
                        .into_iter()
                        .flat_map(u32::to_be_bytes)
                        .collect();
                    assert_eq!(trace.digest[..], expected, "{name}:{id}");
                    assert_eq!(
                        hex(&digest(message).unwrap()),
                        case.values.replace(' ', "").to_lowercase(),
                        "{name}:{id}"
                    );
                }
                other => panic!("{name}:{id}: unknown kind {other}"),
            }
        }
    }

    // spec: SHA256-examples:abc:1..99
    // NIST, "Secure Hash Algorithm, Message Digest Length = 256", One Block
    // Message Sample, pp. 1-3: every value line the document prints for
    // "abc" (initial hash value, block contents, the working variables
    // after each round, the additions, the digest and its length).
    #[test]
    fn sha256_abc_example_matches_every_printed_value() {
        check_example("abc", 99);
    }

    // spec: SHA256-examples:two-block:1..186
    // NIST, "Secure Hash Algorithm, Message Digest Length = 256", Two Block
    // Message Sample, pp. 3-6: every value line the document prints for
    // the 56-byte message, whose padding makes a second block.
    #[test]
    fn sha256_two_block_example_matches_every_printed_value() {
        check_example("two-block", 186);
    }

    // spec: FIPS180-4:6.2.2:1 FIPS180-4:6.2.2:2 FIPS180-4:6.2.2:3 FIPS180-4:6.2.2:4 FIPS180-4:6.2.2:5 FIPS180-4:6.2.2:6 FIPS180-4:6.2.2:7 FIPS180-4:6.2.2:8 FIPS180-4:6.2.2:9 FIPS180-4:6.2.2:10 FIPS180-4:6.2.2:11 FIPS180-4:6.2.2:12 FIPS180-4:6.2.2:13 FIPS180-4:6.2.2:14 FIPS180-4:6.2.2:15 FIPS180-4:6.2.2:16 FIPS180-4:6.2.2:17 FIPS180-4:6.2.2:18 FIPS180-4:6.2.2:19 FIPS180-4:6.2.2:20 FIPS180-4:6.2.2:21 FIPS180-4:6.2.2:22 FIPS180-4:6.2.2:23 FIPS180-4:6.2.2:24 FIPS180-4:6.2.2:25 FIPS180-4:6.2.2:26 FIPS180-4:6.2.2:27 FIPS180-4:6.2.2:28 FIPS180-4:6.2.2:29 FIPS180-4:6.2.2:30 FIPS180-4:6.2.2:31 FIPS180-4:6.2.2:32 FIPS180-4:6.2.2:33 FIPS180-4:6.2.2:34 FIPS180-4:6.2.2:35 FIPS180-4:6.2.2:36 FIPS180-4:6.2.2:37 FIPS180-4:6.2.2:38 FIPS180-4:6:1
    // FIPS 180-4, 6.2.2 "SHA-256 Hash Computation", pp. 22-23 (PDF pages
    // 27-28): the schedule, the eight initialisations, the 64 rounds with
    // their eight assignments, the eight additions of step 4, the blocks in
    // order and the digest as the concatenation of the final hash words.
    // 6 "Secure Hash Algorithms", p. 18 (PDF page 23): alternate methods
    // "may" be used; this is the method as written, which is why the state
    // after every round can be compared with the printed one. The printed
    // values are those of the NIST examples document, read from the data
    // file; a wrong assignment in a round changes a compared value in that
    // round or the next.
    #[test]
    fn sha256_round_state_follows_6_2_2() {
        let (mut rounds, mut additions, mut wrapped) = (0, 0, 0);
        for (name, block_count) in [("abc", 1), ("two-block", 2)] {
            let cases = cases(name);
            let trace = trace(message_of(&cases));
            // "For i=1 to N": N blocks, each with exactly rounds 0 to 63
            // (`trace_of` refuses any other sequence).
            assert_eq!(trace.blocks.len(), block_count, "{name}");
            // Step 2: the working variables start from H(i-1), which for
            // the first block is H(0) and afterwards the result of step 4.
            assert_eq!(trace.blocks[0].before, trace.initial, "{name}");
            for pair in trace.blocks.windows(2) {
                assert_eq!(pair[1].before, pair[0].after, "{name}");
            }
            for case in &cases {
                let id = case.number;
                match case.kind {
                    "round" => {
                        let found = trace.blocks[case.block - 1].rounds[case.index];
                        assert_eq!(found[..], words(case.values), "{name}:{id}");
                        rounds += 1;
                    }
                    "add" => {
                        let block = &trace.blocks[case.block - 1];
                        let printed = words(case.values);
                        let found = [
                            block.before[case.index],
                            block.variables[case.index],
                            block.after[case.index],
                        ];
                        assert_eq!(found[..], printed, "{name}:{id}");
                        // The variables added are those after round 63.
                        assert_eq!(block.variables, block.rounds[63], "{name}:{id}");
                        // "Addition (+) is performed modulo 2^32": the
                        // printed sums wrap, checked in 64-bit integers.
                        let sum = u64::from(printed[0]) + u64::from(printed[1]);
                        assert_eq!(sum % (1 << 32), u64::from(printed[2]), "{name}:{id}");
                        wrapped += usize::from(sum >= 1 << 32);
                        additions += 1;
                    }
                    "digest" => {
                        // H0 to H7 of the last block, each big-endian.
                        let last = trace.blocks.last().unwrap();
                        assert_eq!(last.after[..], words(case.values), "{name}:{id}");
                        let bytes: Vec<u8> =
                            last.after.into_iter().flat_map(u32::to_be_bytes).collect();
                        assert_eq!(trace.digest[..], bytes, "{name}:{id}");
                    }
                    _ => {}
                }
            }
        }
        // Three blocks of 64 rounds and 8 additions were compared.
        assert_eq!((rounds, additions), (192, 24));
        assert!(wrapped >= 1, "no printed addition wraps");

        // Step 1 by hand for "abc". The block is 61 62 63 80, zeros, and
        // the length 24 = 0x18, so W[0] = 61626380, W[1..15] = 0 and
        // W[15] = 00000018. W[16] = s1(W[14]) + W[9] + s0(W[1]) + W[0]
        // = 0 + 0 + 0 + 61626380. W[17] = s1(W[15]) + W[10] + s0(W[2]) +
        // W[1] = s1(0x18), and s1(x) = ROTR17(x) ^ ROTR19(x) ^ SHR10(x):
        // bits 3 and 4 go to 18 and 19 (000c0000) and to 16 and 17
        // (00030000), the shift gives 0; together 000f0000.
        let w = trace(b"abc").blocks[0].w;
        assert_eq!(w[0], 0x61626380);
        assert_eq!(w[1..15], [0; 14]);
        assert_eq!(w[15], 0x18);
        assert_eq!(w[16], 0x61626380);
        assert_eq!(w[17], 0x000f0000);
    }

    // spec: FIPS180-4:6.2.2:2 FIPS180-4:6.2.2:17
    // FIPS 180-4, 6.2.2, p. 22 (PDF page 27): "Each message block ... is
    // processed in order", "For i=1 to N". A message of 64 "a" then 64 "b"
    // and the same two blocks the other way round have different digests.
    // Expected values from another implementation, shasum 6.02 (Perl
    // Digest::SHA) on macOS:
    //   perl -e 'print "a" x 64, "b" x 64' | shasum -a 256
    //   perl -e 'print "b" x 64, "a" x 64' | shasum -a 256
    #[test]
    fn swapping_two_blocks_changes_the_digest() {
        let mut ab = vec![b'a'; 64];
        ab.extend_from_slice(&[b'b'; 64]);
        let mut ba = vec![b'b'; 64];
        ba.extend_from_slice(&[b'a'; 64]);
        assert_eq!(
            hex(&digest(&ab).unwrap()),
            "fa0dafbf43f1f551e536353e9d1a942a8e86e41a0b58dfeaf264ef217f6b862a"
        );
        assert_eq!(
            hex(&digest(&ba).unwrap()),
            "85bd847f072a1a7c2d0a0497416c0d823b478aeb77dccddadbb37bd0f51c47a2"
        );
    }

    // spec: none - phase plan E0, 4.1: "empty message and one million "a"
    // as `// spec: none` against digests from `shasum`, command in the
    // comment"; the other lengths are those of the padding and split tests.
    // shasum 6.02 (Perl Digest::SHA) on macOS, 2026-12-07:
    //   printf '' | shasum -a 256
    //   perl -e 'print "a" x 1000000' | shasum -a 256
    //   perl -e 'print pack("C*", 0..129)' | shasum -a 256
    //   perl -e 'print "a" x N' | shasum -a 256   for N = 55, 56, 63, 64,
    //                                              119, 120
    #[test]
    fn digests_agree_with_shasum() {
        let a = |n: usize| vec![b'a'; n];
        let counting: Vec<u8> = (0..130).collect();
        let cases: [(Vec<u8>, &str); 9] = [
            (
                Vec::new(),
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                a(1_000_000),
                "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
            ),
            (
                counting,
                "8d39b60b9c767c58975b270c1d6b13c9b4507e5aee7ad496a3528e4c7f880721",
            ),
            (
                a(55),
                "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318",
            ),
            (
                a(56),
                "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a",
            ),
            (
                a(63),
                "7d3e74a05d7db15bce4ad9ec0658ea98e3f06eeecf16b4c6fff2da457ddc2f34",
            ),
            (
                a(64),
                "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb",
            ),
            (
                a(119),
                "31eba51c313a5c08226adf18d4a359cfdfd8d2e816b13f4af952f7ea6584dcfb",
            ),
            (
                a(120),
                "2f3d335432c70b580af0e8e1b3674a7c020d683aa5f73aaaedfdc55af904c21c",
            ),
        ];
        for (message, expected) in &cases {
            let length = message.len();
            assert_eq!(hex(&digest(message).unwrap()), *expected, "{length} bytes");
        }
        // The million "a" once more, in pieces of 1000 bytes.
        let mut hasher = Hasher::new();
        for _ in 0..1000 {
            hasher.update(&[b'a'; 1000]).unwrap();
        }
        assert_eq!(hex(&hasher.finish()), cases[1].1);
        assert_eq!(hex(&Hasher::default().finish()), cases[0].1);
    }

    // ----- 3.1 Bit strings and integers ----------------------------------

    // spec: none - the cheap case of `digests_agree_with_shasum` (the
    // digest of 55 "a" from `shasum -a 256`, as there, and again from
    // Python's hashlib), small enough to run for every mutant of `update`
    // and `finish`: 55 bytes are the longest message whose padding fits
    // one block.
    #[test]
    fn fifty_five_bytes_are_padded_into_one_block() {
        assert_eq!(
            hex(&digest(&[b'a'; 55]).unwrap()),
            "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318"
        );
    }

    // spec: none - the cheap case of
    // `every_split_of_a_message_gives_the_digest_of_the_whole`: "abc"
    // given as "a" and "bc" completes an open block of one byte. The abc
    // digest is the one NIST's One Block Message Sample prints, p. 3.
    #[test]
    fn abc_given_in_two_parts_gives_the_digest_of_abc() {
        let mut hasher = Hasher::new();
        hasher.update(b"a").unwrap();
        hasher.update(b"bc").unwrap();
        assert_eq!(
            hex(&hasher.finish()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    // spec: none - the cheap case of
    // `every_split_of_a_message_gives_the_digest_of_the_whole` where the
    // second part fills the open block exactly: 64 bytes "a" given as 1 and
    // 63. The digest is that of `shasum -a 256` on the 64 bytes.
    #[test]
    fn a_second_part_that_fills_the_open_block_completes_it() {
        let mut hasher = Hasher::new();
        hasher.update(b"a").unwrap();
        hasher.update(&[b'a'; 63]).unwrap();
        assert_eq!(
            hex(&hasher.finish()),
            "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb"
        );
    }

    // spec: none - doc of `hex`: two digits per byte; the string is
    // allocated once at that length, 2 * 3 = 6 for three bytes.
    #[test]
    fn hex_allocates_two_digits_per_byte_once() {
        let text = hex(&[1, 2, 3]);
        assert_eq!((text.as_str(), text.capacity()), ("010203", 6));
    }

    // spec: none - the boundary of
    // `the_length_counter_stops_at_2_to_the_61_minus_1_bytes` alone, small
    // enough to be among the cheapest tests of `update`: 2^61 - 2 bytes and
    // one more are the longest message (FIPS 180-4, 6.2, p. 21, PDF page
    // 26: l < 2^64 bits), and one byte beyond it is refused.
    #[test]
    fn the_byte_after_the_longest_message_is_refused() {
        let mut core = Core::with_accounted_bytes(2_305_843_009_213_693_950);
        assert_eq!(core.update(&[0]), Ok(()));
        assert_eq!(core.update(&[0]), Err(MessageTooLong));
    }

    // spec: FIPS180-4:3.1:6 FIPS180-4:3.1:7 FIPS180-4:3.1:8
    // FIPS 180-4, 3.1 "Bit Strings and Integers", item 1, p. 7 (PDF page
    // 12): a hex digit is one of 0-9, a-f and stands for four bits; "7" is
    // 0111 and "a" is 1010.
    #[test]
    fn hex_digits_are_the_sixteen_of_3_1() {
        let all: Vec<u8> = (0..=255).collect();
        let text = hex(&all);
        assert_eq!(text.len(), 512);
        for digit in "0123456789abcdef".chars() {
            assert_eq!(text.matches(digit).count(), 32, "{digit}");
        }
        // Four bits per digit: 32 bytes are 64 digits.
        assert_eq!(hex(&[0; 32]), "0".repeat(64));
        assert_eq!(hex(&[0b0111_1010]), "7a");
        assert_eq!(hex(&[]), "");
    }

    // spec: FIPS180-4:3.1:9 FIPS180-4:3.1:10 FIPS180-4:3.1:11 FIPS180-4:3.1:15 FIPS180-4:3.1:16
    // FIPS 180-4, 3.1, items 2 and 3, p. 7 (PDF page 12): a word is written
    // as hex digits, four bits at a time; the 32-bit string 1010 0001 0000
    // 0011 1111 1110 0010 0011 is "a103fe23", followed by 0011 0010 1110
    // 1111 0011 0000 0001 1010 it is "a103fe2332ef301a"; the integer 291 is
    // the hex word "00000123", its low four bits the right-most digit.
    #[test]
    fn hex_of_words_follows_the_examples_of_3_1() {
        let first = [0b1010_0001, 0b0000_0011, 0b1111_1110, 0b0010_0011];
        let second = [0b0011_0010, 0b1110_1111, 0b0011_0000, 0b0001_1010];
        assert_eq!(hex(&first), "a103fe23");
        assert_eq!(hex(&[first, second].concat()), "a103fe2332ef301a");
        assert_eq!(hex(&word_bytes(291)), "00000123");
        assert_eq!(hex(&word_bytes(0xf)), "0000000f");
        assert_eq!(hex(&word_bytes(0xf000_0000)), "f0000000");
    }

    // spec: FIPS180-4:3.1:1 FIPS180-4:3.1:2 FIPS180-4:3.1:14
    // FIPS 180-4, 3.1, items 2 and 3, p. 7 (PDF page 12): "the
    // "big-endian" convention is used", the most significant bit left-most;
    // an integer between 0 and 2^32 - 1 is a 32-bit word.
    #[test]
    fn words_are_big_endian() {
        let cases: [(u32, [u8; 4]); 5] = [
            (0, [0, 0, 0, 0]),
            (1, [0, 0, 0, 1]),
            (2_147_483_648, [0x80, 0, 0, 0]),
            (4_294_967_295, [0xff, 0xff, 0xff, 0xff]),
            (0x1234_5678, [0x12, 0x34, 0x56, 0x78]),
        ];
        for (integer, bytes) in cases {
            assert_eq!(word(bytes), integer);
            assert_eq!(word_bytes(integer), bytes);
        }
    }

    // spec: FIPS180-4:3.1:3 FIPS180-4:3.1:18
    // FIPS 180-4, 3.1, item 3, p. 7 (PDF page 12): "If Z is an integer,
    // 0 <= Z < 2^64, then Z = 2^32 X + Y" with X and Y below 2^32, and Z
    // "can be represented as the pair of words (x, y)".
    #[test]
    fn a_length_is_a_pair_of_words_high_word_first() {
        assert_eq!(length_words(0), [0, 0]);
        assert_eq!(length_words(24), [0, 24]);
        assert_eq!(length_words(0xffff_ffff), [0, 0xffff_ffff]);
        assert_eq!(length_words(0x1_0000_0000), [1, 0]);
        assert_eq!(
            length_words(0x0123_4567_89ab_cdef),
            [0x0123_4567, 0x89ab_cdef]
        );
        assert_eq!(length_words(u64::MAX), [0xffff_ffff, 0xffff_ffff]);
        // Against the definition, in 128-bit integers.
        let mut generator = Xoshiro256ss::from_seed(31);
        for _ in 0..1000 {
            let z = generator.next_u64() >> (generator.next_u64() % 64);
            let [x, y] = length_words(z);
            assert_eq!((1u128 << 32) * u128::from(x) + u128::from(y), u128::from(z));
        }
    }

    // spec: FIPS180-4:3.1:4 FIPS180-4:3.1:5 FIPS180-4:5.2:1 FIPS180-4:5.2.1:1 FIPS180-4:5.2.1:2 FIPS180-4:1:2 FIPS180-4:1:3
    // FIPS 180-4, 3.1, item 4a, p. 8 (PDF page 13): a block "has 512 bits,
    // which are represented as a sequence of sixteen 32-bit words"; 5.2 and
    // 5.2.1, p. 14 (PDF page 19): the padded message is parsed into N
    // 512-bit blocks, "the first 32 bits of message block i are denoted"
    // M0, the next M1, up to M15; Figure 1, p. 3 (PDF page 8): block size
    // 512, word size 32.
    #[test]
    fn a_block_is_sixteen_big_endian_words() {
        let message: Vec<u8> = (0..64).collect();
        let trace = trace(&message);
        // 64 bytes fill one block of 512 bits; the padding makes a second.
        assert_eq!(trace.blocks.len(), 2);
        assert_eq!(trace.blocks[0].bytes[..], message[..]);
        let w = trace.blocks[0].w;
        assert_eq!(w[0], 0x0001_0203);
        assert_eq!(w[1], 0x0405_0607);
        assert_eq!(w[14], 0x3839_3a3b);
        assert_eq!(w[15], 0x3c3d_3e3f);
        for (t, word) in w.iter().take(16).enumerate() {
            let first = u32::try_from(4 * t).unwrap();
            let expected = (first << 24) | ((first + 1) << 16) | ((first + 2) << 8) | (first + 3);
            assert_eq!(*word, expected, "{t}");
        }
        assert_eq!(16 * u32::BITS, 512);
    }

    // ----- 3.2 Operations on words ---------------------------------------

    // spec: FIPS180-4:3.2:1 FIPS180-4:3.2:8
    // FIPS 180-4, 3.2 "Operations on Words", p. 8 (PDF page 13): SHA-256
    // operates on 32-bit words; item 1, the bitwise logical operations and,
    // or, exclusive or and complement. The operators the functions of this
    // module are written with are those operations: each on the four pairs
    // of one bit (as the lowest bit of a word) and on two full words.
    #[test]
    fn bitwise_word_operations() {
        let pairs: [(u32, u32); 4] = [(0, 0), (0, 1), (1, 0), (1, 1)];
        assert_eq!(pairs.map(|(x, y)| x & y), [0, 0, 0, 1]);
        assert_eq!(pairs.map(|(x, y)| x | y), [0, 1, 1, 1]);
        assert_eq!(pairs.map(|(x, y)| x ^ y), [0, 1, 1, 0]);
        assert_eq!([!0u32, !1u32], [0xffff_ffff, 0xffff_fffe]);
        let (x, y): (u32, u32) = (0x0f0f_0f0f, 0x00ff_00ff);
        assert_eq!(x & y, 0x000f_000f);
        assert_eq!(x | y, 0x0fff_0fff);
        assert_eq!(x ^ y, 0x0ff0_0ff0);
        assert_eq!(!x, 0xf0f0_f0f0);
        // The same through the module's own functions: Ch(x, y, 0) is
        // x and y, Ch(x, 0, all ones) is the complement of x, and
        // Maj(x, y, all ones) is x or y.
        assert_eq!(ch(x, y, 0), 0x000f_000f);
        assert_eq!(ch(x, 0, 0xffff_ffff), 0xf0f0_f0f0);
        assert_eq!(maj(x, y, 0xffff_ffff), 0x0fff_0fff);
    }

    // spec: FIPS180-4:3.2:2 FIPS180-4:3.2:3 FIPS180-4:3.2:9 FIPS180-4:3.2:10 FIPS180-4:3.2:12
    // FIPS 180-4, 3.2, item 2, p. 8 (PDF page 13): "Addition modulo 2^w":
    // the words x and y represent integers X and Y, Z = (X + Y) mod 2^w
    // where U mod V is the remainder, and Z is converted back to a word.
    #[test]
    fn add_mod_2w_matches_integer_definition() {
        assert_eq!(add(0, 0), 0);
        assert_eq!(add(1, 2), 3);
        assert_eq!(add(0xffff_ffff, 1), 0);
        assert_eq!(add(0xffff_ffff, 0xffff_ffff), 0xffff_fffe);
        assert_eq!(add(0x8000_0000, 0x8000_0000), 0);
        assert_eq!(add(0x7fff_ffff, 1), 0x8000_0000);
        let by_definition = |x: u32, y: u32| {
            let z = (u64::from(x) + u64::from(y)) % 4_294_967_296;
            u32::try_from(z).unwrap()
        };
        let mut generator = Xoshiro256ss::from_seed(32);
        for _ in 0..1000 {
            let x = u32::try_from(generator.next_u64() >> 32).unwrap();
            let y = u32::try_from(generator.next_u64() >> 32).unwrap();
            assert_eq!(add(x, y), by_definition(x, y), "{x:08x} + {y:08x}");
        }
    }

    // spec: FIPS180-4:3.2:4 FIPS180-4:3.2:5
    // FIPS 180-4, 3.2, item 3, p. 8 (PDF page 13): "SHR n(x) = x >> n" for
    // 0 <= n < w.
    #[test]
    fn shr_shifts_right_and_fills_with_zeros() {
        assert_eq!(shr(0x1234_5678, 0), 0x1234_5678);
        assert_eq!(shr(0x1234_5678, 8), 0x0012_3456);
        assert_eq!(shr(0xffff_ffff, 4), 0x0fff_ffff);
        assert_eq!(shr(0x8000_0000, 31), 1);
        assert_eq!(shr(0x7fff_ffff, 31), 0);
    }

    // spec: FIPS180-4:3.2:6 FIPS180-4:3.2:7 FIPS180-4:3.2:14
    // FIPS 180-4, 3.2, item 4, pp. 8-9 (PDF pages 13-14): "ROTR n(x) =
    // (x >> n) | (x << w - n)", "equivalent to a circular shift (rotation)
    // of x by n positions to the right". The model moves each of the 32
    // bits on its own, from position i to position (i - n) mod 32.
    #[test]
    fn rotr_matches_a_model_that_moves_each_bit() {
        assert_eq!(rotr(1, 1), 0x8000_0000);
        assert_eq!(rotr(0x1234_5678, 4), 0x8123_4567);
        assert_eq!(rotr(0x1234_5678, 0), 0x1234_5678);
        assert_eq!(rotr(0x8000_0000, 31), 1);
        let model = |x: u32, n: u32| {
            let mut result = 0u32;
            for i in 0..32u32 {
                if (x >> i) & 1 == 1 {
                    let to = (i + 32 - n) % 32;
                    result |= 1 << to;
                }
            }
            result
        };
        let mut generator = Xoshiro256ss::from_seed(33);
        let mut inputs = vec![0, 1, 0x8000_0000, 0xffff_ffff, 0x1234_5678];
        inputs.extend((0..50).map(|_| u32::try_from(generator.next_u64() >> 32).unwrap()));
        for x in inputs {
            for n in 0..32 {
                assert_eq!(rotr(x, n), model(x, n), "ROTR {n} of {x:08x}");
                // The formula itself, in 64 bits: of x followed by 32
                // zeros shifted right by n, the high half is x >> n and
                // the low half is x << (32 - n).
                let wide = (u64::from(x) << 32) >> n;
                let formula = (wide >> 32) | (wide & 0xffff_ffff);
                assert_eq!(u64::from(rotr(x, n)), formula, "{n} {x:08x}");
            }
        }
    }

    // ----- 4.1 Functions -------------------------------------------------

    // spec: FIPS180-4:4.1.2:1 FIPS180-4:4.1.2:2 FIPS180-4:4.1.2:3 FIPS180-4:4.1.2:4
    // FIPS 180-4, 4.1.2 "SHA-224 and SHA-256 Functions", p. 10 (PDF page
    // 15): functions of 32-bit words whose result is a 32-bit word;
    // Ch(x, y, z) = (x and y) xor (not x and z), formula (4.2);
    // Maj(x, y, z) = (x and y) xor (x and z) xor (y and z), formula (4.3).
    // By hand: Ch takes y where x is 1 and z where x is 0; Maj is the
    // value two of the three agree on.
    #[test]
    fn ch_and_maj_on_values_computed_by_hand() {
        // The eight combinations of one bit, x y z from 000 to 111, one
        // combination per bit position.
        let (x, y, z): (u32, u32, u32) = (0b0000_1111, 0b0011_0011, 0b0101_0101);
        assert_eq!(ch(x, y, z), 0b0101_0011);
        assert_eq!(maj(x, y, z), 0b0001_0111);
        // Full words. Ch: the high half from y, the low half from z. Maj:
        // where x is 1 it is y or z (1234 | 9abc = 9abc), where x is 0 it
        // is y and z (5678 & def0 = 5670).
        let (x, y, z): (u32, u32, u32) = (0xffff_0000, 0x1234_5678, 0x9abc_def0);
        assert_eq!(ch(x, y, z), 0x1234_def0);
        assert_eq!(maj(x, y, z), 0x9abc_5670);
        assert_eq!(ch(0xffff_ffff, 0xffff_ffff, 0), 0xffff_ffff);
        assert_eq!(maj(0xffff_ffff, 0, 0xffff_ffff), 0xffff_ffff);
    }

    // spec: FIPS180-4:4.1:1
    // FIPS 180-4, 4.1 "Functions", p. 10 (PDF page 15): the exclusive or
    // "in these functions may be replaced" by a bitwise or, with identical
    // results. Both forms agree with the functions as implemented.
    #[test]
    fn ch_and_maj_with_or_in_place_of_xor_agree() {
        let mut generator = Xoshiro256ss::from_seed(41);
        let mut draw = || u32::try_from(generator.next_u64() >> 32).unwrap();
        let mut triples = vec![(0, 0, 0), (0xffff_ffff, 0xffff_ffff, 0xffff_ffff)];
        triples.push((0b0000_1111, 0b0011_0011, 0b0101_0101));
        triples.extend((0..1000).map(|_| (draw(), draw(), draw())));
        for (x, y, z) in triples {
            assert_eq!(ch(x, y, z), (x & y) | (!x & z), "{x:08x} {y:08x} {z:08x}");
            assert_eq!(
                maj(x, y, z),
                (x & y) | (x & z) | (y & z),
                "{x:08x} {y:08x} {z:08x}"
            );
        }
        assert_eq!(ch(0b0000_1111, 0b0011_0011, 0b0101_0101), 0b0101_0011);
    }

    // spec: FIPS180-4:4.1.2:5 FIPS180-4:4.1.2:6 FIPS180-4:4.1.2:7 FIPS180-4:4.1.2:8
    // FIPS 180-4, 4.1.2, p. 10 (PDF page 15), formulas (4.4) to (4.7):
    // SIGMA0 = ROTR2 ^ ROTR13 ^ ROTR22, SIGMA1 = ROTR6 ^ ROTR11 ^ ROTR25,
    // sigma0 = ROTR7 ^ ROTR18 ^ SHR3, sigma1 = ROTR17 ^ ROTR19 ^ SHR10.
    // By hand on words with one bit set: rotating bit 0 right by n puts it
    // at bit 32 - n, rotating bit 31 puts it at bit 31 - n; shifting bit 0
    // right loses it, shifting bit 31 by n puts it at bit 31 - n.
    #[test]
    fn sigma_functions_on_values_computed_by_hand() {
        // Bit 0: SIGMA0 gives bits 30, 19, 10; SIGMA1 bits 26, 21, 7;
        // sigma0 bits 25, 14 and nothing; sigma1 bits 15, 13 and nothing.
        assert_eq!(big_sigma0(1), 0x4008_0400);
        assert_eq!(big_sigma1(1), 0x0420_0080);
        assert_eq!(small_sigma0(1), 0x0200_4000);
        assert_eq!(small_sigma1(1), 0x0000_a000);
        // Bit 31: SIGMA0 gives bits 29, 18, 9; SIGMA1 bits 25, 20, 6;
        // sigma0 bits 24, 13, 28; sigma1 bits 14, 12, 21.
        assert_eq!(big_sigma0(0x8000_0000), 0x2004_0200);
        assert_eq!(big_sigma1(0x8000_0000), 0x0210_0040);
        assert_eq!(small_sigma0(0x8000_0000), 0x1100_2000);
        assert_eq!(small_sigma1(0x8000_0000), 0x0020_5000);
        // Exclusive or, not or: with all bits set every term is all ones;
        // three of them give all ones, and two with a shift give the bits
        // the shift cleared.
        assert_eq!(big_sigma0(0xffff_ffff), 0xffff_ffff);
        assert_eq!(big_sigma1(0xffff_ffff), 0xffff_ffff);
        assert_eq!(small_sigma0(0xffff_ffff), 0x1fff_ffff);
        assert_eq!(small_sigma1(0xffff_ffff), 0x003f_ffff);
    }

    // ----- 4.2.2 Constants and 5.3.3 initial hash value -------------------

    /// The first `count` primes, by trial division.
    fn primes(count: usize) -> Vec<u128> {
        let mut found: Vec<u128> = Vec::new();
        let mut candidate = 2;
        while found.len() < count {
            if found.iter().all(|p| candidate % p != 0) {
                found.push(candidate);
            }
            candidate += 1;
        }
        found
    }

    /// The largest r with r^power <= n, by bisection in integers.
    fn integer_root(n: u128, power: u32) -> u128 {
        let (mut low, mut high) = (0u128, 1u128 << 40);
        while low < high {
            let middle = (low + high).div_ceil(2);
            if middle.pow(power) <= n {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        low
    }

    // The eight lines of constants as the registered text of page 16 has
    // them (copied from the text by a script, not typed).
    const PAGE_16_CONSTANTS: [&str; 8] = [
        "428a2f98 71374491 b5c0fbcf e9b5dba5 3956c25b 59f111f1 923f82a4 ab1c5ed5",
        "d807aa98 12835b01 243185be 550c7dc3 72be5d74 80deb1fe 9bdc06a7 c19bf174",
        "e49b69c1 efbe4786 0fc19dc6 240ca1cc 2de92c6f 4a7484aa 5cb0a9dc 76f988da",
        "983e5152 a831c66d b00327c8 bf597fc7 c6e00bf3 d5a79147 06ca6351 14292967",
        "27b70a85 2e1b2138 4d2c6dfc 53380d13 650a7354 766a0abb 81c2c92e 92722c85",
        "a2bfe8a1 a81a664b c24b8b70 c76c51a3 d192e819 d6990624 f40e3585 106aa070",
        "19a4c116 1e376c08 2748774c 34b0bcb5 391c0cb3 4ed8aa4a 5b9cca4f 682e6ff3",
        "748f82ee 78a5636f 84c87814 8cc70208 90befffa a4506ceb bef9a3f7 c67178f2",
    ];

    // spec: FIPS180-4:4.2.2:1 FIPS180-4:4.2.2:3 FIPS180-4:4.2.2:4 FIPS180-4:4.2.2:5 FIPS180-4:4.2.2:6 FIPS180-4:4.2.2:7 FIPS180-4:4.2.2:8 FIPS180-4:4.2.2:9 FIPS180-4:4.2.2:10
    // FIPS 180-4, 4.2.2 "SHA-224 and SHA-256 Constants", p. 11 (PDF page
    // 16): "sixty-four constant 32-bit words ... In hex, these constant
    // words are (from left to right)", eight lines of eight words. The
    // constants of the module equal the words parsed from the text of that
    // page, in reading order.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with the reference text"]
    fn constants_equal_the_words_on_page_16() {
        let page = fips_page(16);
        let is_word =
            |token: &str| token.len() == 8 && token.bytes().all(|b| b.is_ascii_hexdigit());
        let lines: Vec<&str> = page
            .lines()
            .filter(|line| line.split(' ').count() == 8 && line.split(' ').all(is_word))
            .collect();
        assert_eq!(lines, PAGE_16_CONSTANTS);
        let after = page.find("to right)").unwrap();
        assert!(page.find(PAGE_16_CONSTANTS[0]).unwrap() > after);
        let parsed: Vec<u32> = lines
            .iter()
            .flat_map(|line| line.split(' '))
            .map(|token| u32::from_str_radix(token, 16).unwrap())
            .collect();
        assert_eq!(parsed.len(), 64);
        assert_eq!(K[..], parsed);
    }

    // spec: FIPS180-4:4.2.2:2
    // FIPS 180-4, 4.2.2, p. 11 (PDF page 16): the constants "represent the
    // first thirty-two bits of the fractional parts of the cube roots of
    // the first sixty-four prime numbers". In integers: the first 32
    // fraction bits of the cube root of p are the low 32 bits of
    // floor(cbrt(p * 2^96)), since cbrt(p * 2^96) = cbrt(p) * 2^32.
    #[test]
    fn constants_are_the_cube_roots_of_the_first_64_primes() {
        let primes = primes(64);
        assert_eq!(primes[..8], [2, 3, 5, 7, 11, 13, 17, 19]);
        assert_eq!(primes[63], 311);
        let derived: Vec<u32> = primes
            .iter()
            .map(|p| u32::try_from(integer_root(p << 96, 3) % (1 << 32)).unwrap())
            .collect();
        assert_eq!(K[..], derived);
        // The root finder itself, on cubes and squares known by hand.
        assert_eq!(integer_root(27, 3), 3);
        assert_eq!(integer_root(26, 3), 2);
        assert_eq!(integer_root(1 << 96, 3), 1 << 32);
        assert_eq!(integer_root(99, 2), 9);
        assert_eq!(integer_root(100, 2), 10);
    }

    // spec: FIPS180-4:5.3:1 FIPS180-4:5.3:2 FIPS180-4:5.3.3:1 FIPS180-4:5.3.3:2 FIPS180-4:5.3.3:3 FIPS180-4:5.3.3:4 FIPS180-4:5.3.3:5 FIPS180-4:5.3.3:6 FIPS180-4:5.3.3:7 FIPS180-4:5.3.3:8 FIPS180-4:5.3.3:9 FIPS180-4:6.2:4 FIPS180-4:6.2.1:1
    // FIPS 180-4, 5.3 "Setting the Initial Hash Value", p. 14 (PDF page
    // 19): H(0) "must be set" before the computation begins, its size and
    // number of words depend on the digest size; 5.3.3 "SHA-256", p. 15
    // (PDF page 20): "the following eight 32-bit words, in hex"; 6.2, p. 21
    // (PDF page 26): "a hash value of eight 32-bit words"; 6.2.1, p. 22
    // (PDF page 27): "Set the initial hash value, H(0), as specified in
    // Sec. 5.3.3". The computation starts from the words parsed from the
    // text of page 20.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with the reference text"]
    fn initial_hash_value_equals_the_words_on_page_20() {
        let page = fips_page(20);
        let start = page.find("5.3.3 SHA-256").unwrap();
        let end = page.find("5.3.4 SHA-384").unwrap();
        let parsed: Vec<u32> = page[start..end]
            .lines()
            .filter_map(|line| line.strip_prefix("H (0) = "))
            .map(|token| {
                assert_eq!(token.len(), 8, "{token}");
                u32::from_str_radix(token, 16).unwrap()
            })
            .collect();
        assert_eq!(parsed.len(), 8);
        assert_eq!((parsed[0], parsed[7]), (0x6a09_e667, 0x5be0_cd19));
        assert_eq!(H0[..], parsed);
        // That value is what a computation begins with, before any block.
        let trace = trace(b"");
        assert_eq!(trace.initial[..], parsed);
        assert_eq!(trace.blocks[0].before[..], parsed);
        let words: [u32; 8] = trace.initial;
        assert_eq!(
            (words.len(), words[0], words[7]),
            (8, 0x6a09_e667, 0x5be0_cd19)
        );
    }

    // spec: FIPS180-4:5.3.3:10
    // FIPS 180-4, 5.3.3, p. 15 (PDF page 20): "These words were obtained by
    // taking the first thirty-two bits of the fractional parts of the
    // square roots of the first eight prime numbers" (the word "square" is
    // missing from the extracted text; the row's note has it). In
    // integers: the low 32 bits of floor(sqrt(p * 2^64)).
    #[test]
    fn initial_hash_value_is_the_square_roots_of_the_first_8_primes() {
        let derived: Vec<u32> = primes(8)
            .iter()
            .map(|p| u32::try_from(integer_root(p << 64, 2) % (1 << 32)).unwrap())
            .collect();
        assert_eq!(H0[..], derived);
    }

    // ----- 5 Preprocessing -----------------------------------------------

    /// The padded message by the letter of 5.1.1, in bits: the message, a
    /// one, k zeros with k the smallest non-negative solution of
    /// l + 1 + k = 448 mod 512, and l as 64 bits. Returns k and the bytes.
    fn padding_by_the_rule(message: &[u8]) -> (usize, Vec<u8>) {
        let l = message.len() * 8;
        let mut k = 0;
        while (l + 1 + k) % 512 != 448 {
            k += 1;
        }
        let mut bits: Vec<bool> = message
            .iter()
            .flat_map(|byte| (0..8).rev().map(move |i| (byte >> i) & 1 == 1))
            .collect();
        bits.push(true);
        bits.extend(std::iter::repeat_n(false, k));
        bits.extend((0..64).rev().map(|i| (l >> i) & 1 == 1));
        let bytes = bits
            .chunks(8)
            .map(|chunk| {
                chunk
                    .iter()
                    .fold(0u8, |byte, bit| (byte << 1) | u8::from(*bit))
            })
            .collect();
        (k, bytes)
    }

    fn patterned(length: usize) -> Vec<u8> {
        (0..length)
            .map(|i| u8::try_from(i * 7 % 251 + 1).unwrap())
            .collect()
    }

    // spec: FIPS180-4:5.1.1:1 FIPS180-4:5.1.1:2 FIPS180-4:5.1.1:3 FIPS180-4:5.1.1:5 FIPS180-4:6.2.1:2
    // FIPS 180-4, 5.1.1 "SHA-1, SHA-224 and SHA-256", p. 13 (PDF page 18):
    // append "1", then k zero bits, "k is the smallest, non-negative
    // solution to the equation l + 1 + k = 448 mod 512", then the 64-bit
    // block equal to l; the padded length "should now be a multiple of 512
    // bits". 6.2.1, p. 22 (PDF page 27): "The message is padded and parsed
    // as specified in Section 5." k by hand: 55 bytes are 440 bits, and
    // 440 + 1 + 7 = 448; 56 bytes are 448 bits, 449 + 511 = 960 = 448 +
    // 512; 63: 505 + 455 = 960; 64: 513 + 447 = 960; 119: 953 + 7 = 960;
    // 120: 961 + 511 = 1472 = 448 + 2 * 512.
    #[test]
    fn padding_at_the_boundary_lengths() {
        let by_hand = [
            (0, 447, 1),
            (55, 7, 1),
            (56, 511, 2),
            (63, 455, 2),
            (64, 447, 2),
            (119, 7, 2),
            (120, 511, 3),
        ];
        for (length, zeros, blocks) in by_hand {
            let message = patterned(length);
            let (k, expected) = padding_by_the_rule(&message);
            assert_eq!(k, zeros, "{length}");
            assert_eq!(expected.len(), blocks * 64, "{length}");
            let trace = trace(&message);
            assert_eq!(trace.blocks.len(), blocks, "{length}");
            assert_eq!(trace.padded(), expected, "{length}");
        }
        // And every length around them.
        for length in 0..=130 {
            let message = patterned(length);
            assert_eq!(
                trace(&message).padded(),
                padding_by_the_rule(&message).1,
                "{length}"
            );
        }
    }

    // spec: FIPS180-4:5.1.1:4
    // FIPS 180-4, 5.1.1, p. 13 (PDF page 18), the worked example: "abc" has
    // 8 * 3 = 24 bits, "so the message is padded with a one bit, then
    // 448 - (24 + 1) = 423 zero bits, and then the message length": 61 62
    // 63, the byte 80 (the one bit and 7 zeros), 52 zero bytes (416 more
    // zeros), and 00 00 00 00 00 00 00 18.
    #[test]
    fn abc_is_padded_as_the_example_of_5_1_1() {
        let mut expected = vec![0x61, 0x62, 0x63, 0x80];
        expected.extend_from_slice(&[0; 52]);
        expected.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0x18]);
        assert_eq!(expected.len(), 64);
        assert_eq!(trace(b"abc").padded(), expected);
    }

    // spec: FIPS180-4:5.1:2
    // FIPS 180-4, 5.1 "Padding the Message", p. 13 (PDF page 18): "The
    // purpose of this padding is to ensure that the padded message is a
    // multiple of 512 or 1024 bits" (512 for SHA-256). For every length
    // from 0 to 1,096 bits in whole bytes the padded message is the
    // smallest number of 512-bit blocks that holds l + 1 + 64 bits.
    #[test]
    fn the_padded_length_is_a_multiple_of_512_bits() {
        for length in 0..=137usize {
            let trace = trace(&patterned(length));
            let bits = trace.padded().len() * 8;
            assert_eq!(bits % 512, 0, "{length}");
            assert_eq!(bits, (length * 8 + 65).div_ceil(512) * 512, "{length}");
        }
    }

    // spec: FIPS180-4:5:1
    // FIPS 180-4, 5 "Preprocessing", p. 13 (PDF page 18): "Preprocessing
    // consists of three steps: padding the message, M (Sec. 5.1), parsing
    // the message into message blocks (Sec. 5.2), and setting the initial
    // hash value, H(0) (Sec. 5.3)", all before the hash computation. For a
    // 3-byte message the recorded events are: the initial hash value; one
    // block, which is the padded message of 512 bits; and only then the
    // schedule, the 64 rounds and step 4.
    #[test]
    fn preprocessing_comes_before_the_first_block_is_processed() {
        let mut core = Core::new(Recorder::default());
        core.update(b"abc").unwrap();
        let (_, Recorder(events)) = core.finish();
        assert_eq!(events.len(), 1 + 1 + 1 + 64 + 1);
        assert_eq!(
            events[0],
            Event::Initial([
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19
            ])
        );
        let Event::Block(block) = &events[1] else {
            panic!("the second event is {:?}", events[1]);
        };
        assert_eq!(block[..4], [0x61, 0x62, 0x63, 0x80]);
        assert_eq!(block[63], 24);
        assert!(matches!(events[2], Event::Schedule(_)));
        assert!(matches!(events[3], Event::Round(0, _)));
        assert!(matches!(events[66], Event::Round(63, _)));
        assert!(matches!(events[67], Event::Step4(..)));
        let blocks = events
            .iter()
            .filter(|e| matches!(e, Event::Block(_)))
            .count();
        assert_eq!(blocks, 1);
    }

    // spec: FIPS180-4:5.1:1 FIPS180-4:6:2
    // FIPS 180-4, 5.1, p. 13 (PDF page 18): "Padding can be inserted before
    // hash computation begins on a message, or at any other time during
    // the hash computation prior to processing the block(s) that will
    // contain the padding"; 6, p. 18 (PDF page 23): alternate methods that
    // yield identical results "may be implemented". The streaming interface
    // pads at `finish`; for every split of a 130-byte message into three
    // `update` calls (which includes every split into two and into one)
    // and for 130 calls of one byte the digest is that of the one-shot
    // function. (`digests_agree_with_shasum` pins that digest.)
    #[test]
    fn every_split_of_a_message_gives_the_digest_of_the_whole() {
        let message: Vec<u8> = (0..130).collect();
        let whole = digest(&message).unwrap();
        for first in 0..=130 {
            for second in first..=130 {
                let mut hasher = Hasher::new();
                hasher.update(&message[..first]).unwrap();
                hasher.update(&message[first..second]).unwrap();
                hasher.update(&message[second..]).unwrap();
                assert_eq!(hasher.finish(), whole, "{first} {second}");
            }
        }
        let mut hasher = Hasher::new();
        for byte in &message {
            hasher.update(std::slice::from_ref(byte)).unwrap();
        }
        assert_eq!(hasher.finish(), whole);
        assert_ne!(whole, [0; 32]);
    }

    // ----- 1 and 6.2: sizes and the length limit --------------------------

    // spec: FIPS180-4:1:4 FIPS180-4:6.2:2 FIPS180-4:6.2:3
    // FIPS 180-4, Figure 1, p. 3 (PDF page 8): message digest size 256
    // bits; 6.2 "SHA-256", p. 21 (PDF page 26): "a message schedule of
    // sixty-four 32-bit words", "eight working variables of 32 bits each",
    // "The final result of SHA-256 is a 256-bit message digest".
    #[test]
    fn sizes_of_schedule_variables_and_digest() {
        let trace = trace(b"abc");
        let schedule: &[u32] = &trace.blocks[0].w;
        let variables: &[u32] = &trace.blocks[0].rounds[0];
        assert_eq!(schedule.len(), 64);
        assert_eq!(variables.len(), 8);
        assert_eq!(digest(b"abc").unwrap().len() * 8, 256);
        assert_eq!(hex(&digest(b"abc").unwrap()).len() * 4, 256);
    }

    impl Core<Recorder> {
        /// A computation that has accepted `length` bytes, without the
        /// bytes: the counter is set and nothing was processed. For the
        /// arithmetic of the counter only.
        fn with_accounted_bytes(length: u64) -> Core<Recorder> {
            let mut core = Core::new(Recorder::default());
            core.length = length;
            core
        }
    }

    // spec: FIPS180-4:1:1 FIPS180-4:6.2:1
    // FIPS 180-4, Figure 1, p. 3 (PDF page 8): message size below 2^64
    // bits; 6.2, p. 21 (PDF page 26): "SHA-256 may be used to hash a
    // message, M, having a length of l bits, where 0 <= l < 2^64". In
    // whole bytes the longest message has 2^61 - 1 = 2,305,843,009,213,
    // 693,951 bytes, which is 2^64 - 8 bits (ffffffff fffffff8); one byte
    // more would be 2^64 bits and is refused. Counter arithmetic only: the
    // bytes themselves are not hashed.
    #[test]
    fn the_length_counter_stops_at_2_to_the_61_minus_1_bytes() {
        assert_eq!(MAX_MESSAGE_BYTES, 2_305_843_009_213_693_951);
        let mut core = Core::with_accounted_bytes(MAX_MESSAGE_BYTES - 1);
        assert_eq!(core.update(&[0, 0]), Err(MessageTooLong));
        assert_eq!(core.update(&[0]), Ok(()));
        assert_eq!(core.update(&[0]), Err(MessageTooLong));
        assert_eq!(core.update(&[]), Ok(()));
        // The refused calls changed nothing: the length that is written
        // into the padding is that of the longest message.
        let trace = trace_of(core);
        let last = trace.blocks.last().unwrap();
        assert_eq!(
            last.bytes[56..],
            [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xf8]
        );
        // 2^61 - 1 is 63 mod 64: the one bit fills the open block, and the
        // length goes into a block of its own.
        assert_eq!(trace.blocks.len(), 2);
        assert_eq!(trace.blocks[0].bytes[63], 0x80);

        let mut full = Core::with_accounted_bytes(MAX_MESSAGE_BYTES);
        assert_eq!(full.update(&[0]), Err(MessageTooLong));
        assert_eq!(
            MessageTooLong.to_string(),
            "the message is longer than SHA-256 allows (2^64 bits or more)"
        );
    }

    // spec: FIPS180-4:5.1:1 FIPS180-4:6:2
    // FIPS 180-4, 5.1, p. 13 (PDF page 18): "Padding can be inserted before
    // hash computation begins on a message, or at any other time during
    // the hash computation prior to processing the block(s) that will
    // contain the padding"; 6, p. 18 (PDF page 23): alternate methods that
    // yield identical results "may be implemented". Phase plan E0, 4.6:
    // "SHA-256 split invariance". A generated message of up to 200 bytes
    // (more than three blocks) is handed to `update` in generated pieces of
    // up to 70 bytes, the rest in a last piece; the digest is that of the
    // one-shot function, which `digests_agree_with_shasum` pins.
    #[test]
    fn split_invariance_holds_for_generated_messages() {
        crate::prop::check(
            "sha256_split_invariance",
            crate::prop::cases(),
            |source| {
                let message = source.bytes(200);
                let pieces = source.list(12, |s| s.size(70));
                (message, pieces)
            },
            |(message, pieces)| {
                let whole = digest(message).map_err(|error| error.to_string())?;
                let mut hasher = Hasher::new();
                let mut rest = message.as_slice();
                for piece in pieces {
                    let (head, tail) = rest.split_at((*piece).min(rest.len()));
                    hasher.update(head).map_err(|error| error.to_string())?;
                    rest = tail;
                }
                hasher.update(rest).map_err(|error| error.to_string())?;
                let split = hasher.finish();
                if split == whole {
                    Ok(())
                } else {
                    Err(format!("in pieces {}, whole {}", hex(&split), hex(&whole)))
                }
            },
        );
    }
}
