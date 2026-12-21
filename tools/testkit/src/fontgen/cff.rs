//! CFF programs (Adobe Technical Note 5176, pages as there): the parts an
//! INDEX and a DICT are made of, and a font with one Top DICT around them.

/// An integer of a DICT in its shortest form (Table 3, p. 10).
pub fn number(value: i32) -> Vec<u8> {
    match value {
        -107..=107 => vec![(value + 139) as u8],
        108..=1131 => {
            let rest = value - 108;
            vec![(247 + (rest >> 8)) as u8, rest as u8]
        }
        -1131..=-108 => {
            let rest = -value - 108;
            vec![(251 + (rest >> 8)) as u8, rest as u8]
        }
        -32768..=32767 => {
            let [.., high, low] = value.to_be_bytes();
            vec![28, high, low]
        }
        _ => wide(value),
    }
}

/// An integer of a DICT in the form of five bytes, whatever its value, so
/// that an offset can be put in later without moving anything.
pub fn wide(value: i32) -> Vec<u8> {
    let mut out = vec![29];
    out.extend(value.to_be_bytes());
    out
}

/// An INDEX of `objects` (Table 7, p. 12) with the smallest offsets.
pub fn index(objects: &[Vec<u8>]) -> Vec<u8> {
    let last = 1 + objects.iter().map(Vec::len).sum::<usize>();
    index_with(objects, offset_size(last))
}

/// An INDEX of `objects` with offsets of `size` bytes, 1 to 4.
pub fn index_with(objects: &[Vec<u8>], size: u8) -> Vec<u8> {
    let mut out = (objects.len() as u16).to_be_bytes().to_vec();
    if objects.is_empty() {
        return out;
    }
    out.push(size);
    let mut offset = 1;
    let mut put = |offset: usize| {
        for byte in (0..size).rev() {
            out.push((offset >> (8 * u32::from(byte))) as u8);
        }
    };
    put(offset);
    for object in objects {
        offset += object.len();
        put(offset);
    }
    out.extend(objects.concat());
    out
}

/// The bytes that the number `offset` needs.
fn offset_size(offset: usize) -> u8 {
    match offset {
        0..=0xFF => 1,
        0x100..=0xFFFF => 2,
        0x1_0000..=0xFF_FFFF => 3,
        _ => 4,
    }
}

/// A font that stands alone in its set.
#[derive(Debug, Clone, Default)]
pub struct Cff {
    /// The name of the font.
    pub name: Vec<u8>,
    /// The entries of the Top DICT before CharStrings and Private, encoded.
    pub top: Vec<u8>,
    /// The strings from SID 391 on.
    pub strings: Vec<Vec<u8>>,
    /// The global subroutines.
    pub global_subrs: Vec<Vec<u8>>,
    /// The charstrings, the one of `.notdef` first.
    pub charstrings: Vec<Vec<u8>>,
    /// The entries of the Private DICT before Subrs, encoded.
    pub private: Vec<u8>,
    /// The local subroutines. Without one there is no Subrs operator.
    pub local_subrs: Vec<Vec<u8>>,
    /// Tables that the Top DICT names by their offset, such as a charset:
    /// the operator and the bytes.
    pub tables: Vec<(Vec<u8>, Vec<u8>)>,
    /// The font dictionaries of a CID-keyed font. With one there is no
    /// Private DICT of the font itself; `top` then begins with ROS.
    pub font_dicts: Vec<FontDict>,
}

/// One font dictionary of a CID-keyed font.
#[derive(Debug, Clone, Default)]
pub struct FontDict {
    /// The entries before Private, encoded.
    pub dict: Vec<u8>,
    /// The entries of the Private DICT before Subrs, encoded.
    pub private: Vec<u8>,
    /// The local subroutines. Without one there is no Subrs operator.
    pub local_subrs: Vec<Vec<u8>>,
}

/// A Private DICT with the local subroutines behind it, and how long it is
/// without them.
fn private(entries: &[u8], local_subrs: &[Vec<u8>]) -> (Vec<u8>, usize) {
    const SUBRS: u8 = 19;
    let mut dict = settle(|length| {
        let mut dict = entries.to_vec();
        if !local_subrs.is_empty() {
            dict.extend(number(length as i32));
            dict.push(SUBRS);
        }
        dict
    });
    let length = dict.len();
    if !local_subrs.is_empty() {
        dict.extend(index(local_subrs));
    }
    (dict, length)
}

/// The entry `Private` for a DICT of `length` bytes at `offset`.
fn private_entry(length: usize, offset: usize) -> Vec<u8> {
    const PRIVATE: u8 = 18;
    let mut entry = number(length as i32);
    entry.extend(number(offset as i32));
    entry.push(PRIVATE);
    entry
}

impl Cff {
    /// What follows the charstrings when they end at `start`, and the entries
    /// of the Top DICT that say where it is.
    fn tail(&self, start: usize) -> (Vec<u8>, Vec<u8>) {
        const FD_ARRAY: [u8; 2] = [12, 36];
        let mut entries = Vec::new();
        let mut out = Vec::new();
        if self.font_dicts.is_empty() {
            let (private, length) = private(&self.private, &self.local_subrs);
            entries.extend(private_entry(length, start));
            out.extend(private);
        }
        for (operator, table) in &self.tables {
            entries.extend(number((start + out.len()) as i32));
            entries.extend(operator);
            out.extend(table);
        }
        let mut dicts = Vec::new();
        for font in &self.font_dicts {
            let (private, length) = private(&font.private, &font.local_subrs);
            let mut dict = font.dict.clone();
            dict.extend(private_entry(length, start + out.len()));
            dicts.push(dict);
            out.extend(private);
        }
        if !dicts.is_empty() {
            entries.extend(number((start + out.len()) as i32));
            entries.extend(FD_ARRAY);
            out.extend(index(&dicts));
        }
        (entries, out)
    }

    /// The bytes of the font, in the order of Table 1 (p. 8) and then the
    /// tables and font dictionaries, without gaps and with the shortest form
    /// of each number.
    pub fn write(&self) -> Vec<u8> {
        const CHARSTRINGS: u8 = 17;
        let names = index(std::slice::from_ref(&self.name));
        let mut shared = index(&self.strings);
        shared.extend(index(&self.global_subrs));
        let charstrings = index(&self.charstrings);
        // Offsets count from the header, whose size is 4.
        let before = |top: usize| 4 + names.len() + top + shared.len();
        let top = settle(|length| {
            let glyphs = before(length);
            let mut dict = self.top.clone();
            dict.extend(number(glyphs as i32));
            dict.push(CHARSTRINGS);
            dict.extend(self.tail(glyphs + charstrings.len()).0);
            index(&[dict])
        });
        let (_, tail) = self.tail(before(top.len()) + charstrings.len());
        let mut out = vec![1, 0, 4, 0];
        for part in [&names, &top, &shared, &charstrings, &tail] {
            out.extend(part);
        }
        let size = offset_size(out.len());
        if let Some(place) = out.get_mut(3) {
            *place = size;
        }
        out
    }
}

/// What `build` makes of its own length. A longer length never makes it
/// shorter, so the search ends.
fn settle(build: impl Fn(usize) -> Vec<u8>) -> Vec<u8> {
    let mut length = 0;
    loop {
        let bytes = build(length);
        if bytes.len() == length {
            return bytes;
        }
        length = bytes.len();
    }
}

#[cfg(test)]
mod tests {
    use super::{Cff, FontDict, index, index_with, number, wide};

    /// A DICT from its numbers and operators as text: `-14 14 b6` is the
    /// numbers -14 and 14 and the operator 6, `b12.5` the operator `12 5`.
    fn dict(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .flat_map(|word| match word.strip_prefix('b') {
                Some(operator) => operator.split('.').map(|b| b.parse().unwrap()).collect(),
                None => number(word.parse().unwrap()),
            })
            .collect()
    }

    // spec: none - phase plan E2b, 4.2: the font writer is held against a
    // font it did not make, the 147 bytes of 5176, Appendix D, p. 51. The
    // values of its parts are those of the annotated dump, p. 52.
    #[test]
    fn the_example_font_of_the_specification_is_written_byte_for_byte() {
        let font = Cff {
            name: b"ABCDEF+Times-Roman".to_vec(),
            top: dict("391 b0 392 b2 393 b3 389 b4 28416 b13 -168 -218 1000 898 b5"),
            strings: vec![
                b"001.007".to_vec(),
                b"Times Roman".to_vec(),
                b"Times".to_vec(),
            ],
            charstrings: vec![vec![14], vec![14]],
            private: dict(
                "-14 14 662 14 -226 10 223 0 b6 262 8 -488 1 b7 -14 14 450 10 202 14 b8 \
                 -218 1 479 8 124 0 b9 28 b10 84 b11 250 b20",
            ),
            ..Cff::default()
        };
        let dump = "0100 0401 0001 0101 1341 4243 4445 462b \
                    5469 6d65 732d 526f 6d61 6e00 0101 011f \
                    f81b 00f8 1c02 f81d 03f8 1904 1c6f 000d \
                    fb3c fb6e fa7c fa16 05e9 11b8 f112 0003 \
                    0101 0813 1830 3031 2e30 3037 5469 6d65 \
                    7320 526f 6d61 6e54 696d 6573 0000 0002 \
                    0101 0203 0e0e 7d99 f92a 99fb 7695 f773 \
                    8b06 f79a 93fc 7c8c 077d 99f8 5695 f75e \
                    9908 fb6e 8cf8 7393 f710 8b09 a70a df0b \
                    f78e 14";
        let written: String = font.write().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(written, dump.replace(char::is_whitespace, ""));
    }

    // spec: none - the same for what the example font lacks: 5176, Table 4,
    // p. 10, and the bounds of the ranges of Table 3.
    #[test]
    fn numbers_take_the_shortest_form() {
        for (value, bytes) in [
            (107, &[0xF6][..]),
            (108, &[0xF7, 0x00]),
            (1131, &[0xFA, 0xFF]),
            (1132, &[0x1C, 0x04, 0x6C]),
            (-107, &[0x20]),
            (-108, &[0xFB, 0x00]),
            (-1131, &[0xFE, 0xFF]),
            (-1132, &[0x1C, 0xFB, 0x94]),
            (10_000, &[0x1C, 0x27, 0x10]),
            (-10_000, &[0x1C, 0xD8, 0xF0]),
            (32_767, &[0x1C, 0x7F, 0xFF]),
            (32_768, &[0x1D, 0x00, 0x00, 0x80, 0x00]),
            (-32_768, &[0x1C, 0x80, 0x00]),
            (100_000, &[0x1D, 0x00, 0x01, 0x86, 0xA0]),
            (-100_000, &[0x1D, 0xFF, 0xFE, 0x79, 0x60]),
        ] {
            assert_eq!(number(value), bytes, "{value}");
        }
        assert_eq!(wide(1), [0x1D, 0, 0, 0, 1]);
    }

    // spec: none - the same: 5176, Table 7, p. 12, with the bytes written
    // down by hand; 254 bytes of data end at offset 255, 255 at 256, 65,535
    // at 65,536 and 16,777,215 at 16,777,216.
    #[test]
    fn an_index_takes_the_smallest_offsets() {
        assert_eq!(index(&[]), [0, 0]);
        let two = [b"ab".to_vec(), b"c".to_vec()];
        assert_eq!(index(&two), b"\0\x02\x01\x01\x03\x04abc");
        assert_eq!(
            index_with(&two, 3),
            b"\0\x02\x03\0\0\x01\0\0\x03\0\0\x04abc"
        );
        for (length, size) in [
            (254, 1),
            (255, 2),
            (65_534, 2),
            (65_535, 3),
            (16_777_214, 3),
            (16_777_215, 4),
        ] {
            assert_eq!(index(&[vec![0; length]])[2], size, "{length}");
        }
    }

    // spec: none - the same for local subroutines: Subrs (19) counts from the
    // Private DICT (5176, p. 24). With the 105 bytes of `private` before it,
    // the DICT is 107 bytes long, and the number 107 still takes one byte;
    // with 106 it would be 108 long, which takes two, so it is 109.
    #[test]
    fn local_subroutines_follow_the_private_dict() {
        for (before, end) in [(105, vec![0xF6, 19]), (106, vec![0xF7, 0x01, 19])] {
            let font = Cff {
                charstrings: vec![vec![14]],
                private: vec![139; before],
                local_subrs: vec![vec![11]],
                ..Cff::default()
            };
            let mut want = vec![139; before];
            want.extend(end);
            want.extend([0, 1, 1, 1, 2, 11]);
            assert!(font.write().ends_with(&want), "{before}");
        }
    }

    // spec: none - the same for a CID-keyed font: 5176, 18, p. 28, and
    // Tables 1, 10 and 23, the bytes written down by hand. The Top DICT has
    // 12 bytes, its INDEX goes from 10 to 27; with the empty String and
    // Global Subr INDEX the glyphs lie at 31 and end at 37. Then the charset
    // of 3 bytes, the Private DICT of 4 at 40, its subroutines, and the
    // FDArray at 50.
    #[test]
    fn tables_and_font_dictionaries_follow_the_glyphs() {
        let font = Cff {
            name: vec![b'F'],
            top: vec![139, 139, 139, 12, 30],
            charstrings: vec![vec![14]],
            tables: vec![(vec![15], vec![0xAA, 0xBB, 0xCC])],
            font_dicts: vec![FontDict {
                dict: vec![140, 0],
                private: vec![140, 20],
                local_subrs: vec![vec![11]],
            }],
            ..Cff::default()
        };
        let parts: [&[u8]; 9] = [
            &[1, 0, 4, 1, 0, 1, 1, 1, 2, b'F'],
            &[0, 1, 1, 1, 13, 139, 139, 139, 12, 30],
            &[170, 17, 176, 15, 189, 12, 36],
            &[0; 4],
            &[0, 1, 1, 1, 2, 14],
            &[0xAA, 0xBB, 0xCC],
            &[140, 20, 143, 19],
            &[0, 1, 1, 1, 2, 11],
            &[0, 1, 1, 1, 6, 140, 0, 143, 179, 18],
        ];
        assert_eq!(font.write(), parts.concat());
    }
}
