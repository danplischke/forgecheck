//! `gen:big-1g` (phase plan E1, 4.8, `info/big-1g`, and test PR16 of
//! 4.11): a PDF of exactly 1 GiB whose bytes are produced on demand, with
//! no 1 GiB buffer. Made without randomness, so its bytes never change.
//!
//! Objects: 1 the catalog, 2 the page tree root with one kid, 3 the page,
//! 4 a stream with `/Filter /FlateDecode` and a direct `/Length` whose
//! data, the byte `x` repeated, fills the file up to the classic
//! cross-reference table and trailer at its end. Nothing but the stream's
//! data lies between the first and the last chunk, so a reader that does
//! not decode the stream needs only the two.

/// The length of the file: 1 GiB.
pub const LEN: u64 = 1 << 30;

/// The byte the stream's data is made of.
const FILL: u8 = b'x';

/// The file: its first bytes up to the stream's data, and its last bytes
/// from the end of the data; between them, `FILL`.
#[derive(Debug, Clone)]
pub struct Big1g {
    head: Vec<u8>,
    tail: Vec<u8>,
}

impl Big1g {
    /// The file.
    pub fn new() -> Big1g {
        let mut head = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        // mutant-equivalent: (0 to 1) each of the four offsets is written
        // below before the tail reads it.
        let mut offsets = [0u64; 4];
        let bodies = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
        ];
        for ((n, body), offset) in bodies.iter().enumerate().zip(&mut offsets) {
            *offset = head.len() as u64;
            head.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", n + 1).as_bytes());
        }
        offsets[3] = head.len() as u64;
        head.extend_from_slice(b"4 0 obj\n<< /Filter /FlateDecode /Length ");
        // The tail names the offset of the table, the head the length of
        // the data; both are numbers of 10 digits, for the file is of
        // 2^30 bytes, so the lengths of head and tail are known first.
        let tail_of = |xref: u64| {
            let mut tail = b"\nendstream\nendobj\nxref\n0 5\n0000000000 65535 f \n".to_vec();
            for offset in offsets {
                tail.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
            }
            tail.extend_from_slice(
                format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n")
                    .as_bytes(),
            );
            tail
        };
        // mutant-equivalent: (1_000_000_000 to 1_000_000_001) any number of
        // 10 digits gives a tail of the same length, which is all that is read.
        let tail_len = tail_of(1_000_000_000).len() as u64;
        let head_len = head.len() as u64 + 10 + b" >>\nstream\n".len() as u64;
        let length = LEN - head_len - tail_len;
        head.extend_from_slice(format!("{length} >>\nstream\n").as_bytes());
        let tail = tail_of(LEN - tail_len + b"\nendstream\nendobj\n".len() as u64);
        Big1g { head, tail }
    }

    /// The bytes before the stream's data, which ends the head.
    pub fn head(&self) -> &[u8] {
        &self.head
    }

    /// The bytes after the stream's data, which begins the tail.
    pub fn tail(&self) -> &[u8] {
        &self.tail
    }

    /// Writes the bytes from `offset` on into `buf`; those past the end
    /// of the file are left as they are.
    pub fn fill(&self, offset: u64, buf: &mut [u8]) {
        let tail_at = LEN - self.tail.len() as u64;
        for (at, byte) in (offset..LEN).zip(buf.iter_mut()) {
            let head = usize::try_from(at).ok().and_then(|i| self.head.get(i));
            let tail = at
                .checked_sub(tail_at)
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| self.tail.get(i));
            *byte = *head.or(tail).unwrap_or(&FILL);
        }
    }
}

impl Default for Big1g {
    fn default() -> Big1g {
        Big1g::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes `offset..offset + n` of the file.
    fn bytes(big: &Big1g, offset: u64, n: usize) -> Vec<u8> {
        let mut buf = vec![0; n];
        big.fill(offset, &mut buf);
        buf
    }

    /// The decimal number at the start of `text`.
    fn number(text: &[u8]) -> u64 {
        let digits: String = text
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .map(|&b| char::from(b))
            .collect();
        digits.parse().unwrap()
    }

    // spec: none - phase plan E1, 4.8: `gen:big-1g` is "a synthetic 1 GiB
    // source whose bytes are produced on demand".
    #[test]
    fn the_file_is_one_gib_and_begins_with_the_objects() {
        let big = Big1g::new();
        // The file ends at 2^30 = 1,073,741,824 bytes: the last bytes are
        // the end-of-file marker, and those past it are left as they are.
        let mut end = [0u8; 8];
        big.fill(1_073_741_824 - 6, &mut end);
        assert_eq!(&end, b"%%EOF\n\0\0");
        let head = "%PDF-1.7\n%\u{e2}\u{e3}\u{cf}\u{d3}\n\
            1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
            2 0 obj\n<< /Type /Pages /Count 1 /Kids [3 0 R] >>\nendobj\n\
            3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>\nendobj\n\
            4 0 obj\n<< /Filter /FlateDecode /Length ";
        let head: Vec<u8> = head.chars().map(|c| c as u8).collect();
        assert_eq!(bytes(&big, 0, head.len()), head);
    }

    // spec: none - phase plan E1, 4.8: the file is a PDF that `info` opens
    // without repair: every offset of its cross-reference table, and the
    // one after `startxref`, points at what it names, and the stream's
    // `/Length` ends its data where `endstream` begins.
    #[test]
    fn the_offsets_and_the_length_point_at_what_they_name() {
        let big = Big1g::new();
        let len = LEN;
        let tail = bytes(&big, len - 4096, 4096);
        let text = String::from_utf8_lossy(&tail).into_owned();
        let at = text.rfind("startxref\n").unwrap();
        let xref = number(&tail[at + 10..]);
        assert!(text[at..].ends_with("\n%%EOF\n"), "{:?}", &text[at..]);
        assert_eq!(bytes(&big, xref, 12), b"xref\n0 5\n000");
        let mut offsets = Vec::new();
        for n in 1..=4u64 {
            let entry = bytes(&big, xref + 9 + 20 * n, 20);
            assert_eq!(&entry[10..], b" 00000 n \n");
            offsets.push(number(&entry));
            let obj = format!("{n} 0 obj\n");
            assert_eq!(
                bytes(&big, offsets[n as usize - 1], obj.len()),
                obj.as_bytes()
            );
        }
        assert_eq!(bytes(&big, xref + 9, 20), b"0000000000 65535 f \n");
        let trailer = bytes(&big, xref + 109, 39);
        assert_eq!(trailer, b"trailer\n<< /Size 5 /Root 1 0 R >>\nstart");
        // The stream: `/Length` and its data.
        let dict = bytes(&big, offsets[3], 64);
        let key = b"/Length ";
        let k = dict.windows(key.len()).position(|w| w == key).unwrap();
        let length = number(&dict[k + key.len()..]);
        let rest = &dict[k + key.len()..];
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        assert_eq!(&rest[digits..digits + 11], b" >>\nstream\n");
        let data = offsets[3] + (k + key.len() + digits + 11) as u64;
        assert_eq!(bytes(&big, data - 8, 8), b"\nstream\n");
        assert_eq!(bytes(&big, data, 4), b"xxxx");
        assert_eq!(bytes(&big, data + length - 1, 18), b"x\nendstream\nendobj");
        assert_eq!(data + length + 18, xref);
        // Head and tail are the bytes around the data.
        assert_eq!(big.head().len() as u64, data);
        assert_eq!(big.tail().len() as u64, len - data - length);
        assert_eq!(bytes(&big, 0, big.head().len()), big.head());
        assert_eq!(bytes(&big, data + length, big.tail().len()), big.tail());
    }

    // spec: none - `Default` is the file of `new`, as clippy's
    // `new_without_default` asks of a type with `new()`.
    #[test]
    fn the_default_is_the_file() {
        let (big, default) = (Big1g::new(), Big1g::default());
        assert_eq!((default.head(), default.tail()), (big.head(), big.tail()));
        assert_eq!(&default.head()[..9], b"%PDF-1.7\n");
    }

    // spec: none - the bytes do not depend on how they are asked for: any
    // window equals the same bytes of two windows that split it.
    #[test]
    fn a_window_equals_its_two_halves() {
        let big = Big1g::new();
        let len = LEN;
        for (offset, n) in [
            (0, 70_000),
            (len - 70_000, 70_000),
            (100, 300),
            (len / 2, 1000),
        ] {
            let whole = bytes(&big, offset, n);
            for cut in [0, 1, n / 3, n - 1, n] {
                let mut parts = bytes(&big, offset, cut);
                parts.extend(bytes(&big, offset + cut as u64, n - cut));
                assert_eq!(parts, whole, "{offset} {n} {cut}");
            }
        }
    }
}
