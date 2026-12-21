//! The bit order of RFC 1951, written for the tests: the hand-built
//! vectors of the unit tests, the test encoder of [`crate::deflate`]
//! and the benchmark input of `pdf-filters`. Nothing that ships uses it.

/// Bytes written element by element in the order of RFC 1951, 3.1.1:
/// data elements from their least significant bit, Huffman codes from
/// their most significant bit, both into bytes from bit 0 up.
#[derive(Debug, Default)]
pub struct BitWriter {
    bytes: Vec<u8>,
    acc: u64,
    count: u32,
}

impl BitWriter {
    /// An empty writer.
    pub fn new() -> Self {
        Self::default()
    }

    /// A data element: the low `n` bits of `value` (n at most 32),
    /// least significant bit first.
    pub fn bits(&mut self, value: u32, n: u32) -> &mut Self {
        let mask = (1u64 << n) - 1;
        self.acc |= (u64::from(value) & mask) << self.count;
        self.count += n;
        while self.count >= 8 {
            self.bytes.push(self.acc as u8);
            self.acc >>= 8;
            self.count -= 8;
        }
        self
    }

    /// A Huffman code of `len` bits, most significant bit first.
    pub fn code(&mut self, code: u32, len: u32) -> &mut Self {
        for shift in (0..len).rev() {
            self.bits(code >> shift, 1);
        }
        self
    }

    /// Zero bits up to the next byte boundary.
    pub fn align(&mut self) -> &mut Self {
        let rest = (8 - self.count % 8) % 8;
        self.bits(0, rest)
    }

    /// Whole bytes, after aligning.
    pub fn bytes(&mut self, data: &[u8]) -> &mut Self {
        self.align();
        self.bytes.extend_from_slice(data);
        self
    }

    /// The offset of the byte that holds the next bit to be written.
    pub fn position(&self) -> u64 {
        self.bytes.len() as u64
    }

    /// The bytes written, the last one padded with zero bits.
    pub fn finish(&mut self) -> Vec<u8> {
        self.align();
        core::mem::take(&mut self.bytes)
    }
}

/// The codes RFC 1951, 3.2.2 assigns to the code lengths `lengths`
/// (steps 1 to 3); a symbol of length 0 gets 0 and is never written.
pub fn canonical(lengths: &[u8]) -> Vec<u32> {
    let mut count = [0u32; 16];
    for &length in lengths {
        if let Some(slot) = count.get_mut(usize::from(length)) {
            *slot += 1;
        }
    }
    // Step 2: bl_count[0] = 0; next_code[bits] from the counts below it.
    let mut next = [0u32; 16];
    let mut code = 0;
    for (bits, slot) in next.iter_mut().enumerate().skip(1) {
        let below = if bits == 1 {
            0
        } else {
            count.get(bits - 1).copied().unwrap_or(0)
        };
        code = (code + below) << 1;
        *slot = code;
    }
    lengths
        .iter()
        .map(|&length| match next.get_mut(usize::from(length)) {
            Some(slot) if length > 0 => {
                *slot += 1;
                *slot - 1
            }
            _ => 0,
        })
        .collect()
}
