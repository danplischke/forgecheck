//! Fonts in an sfnt wrapper: one alone or several in a collection, and the
//! tables that say how many glyphs there are (OpenType 1.9.1; L is a line of
//! `specs-text/fonts/opentype/`, of `otff.md` where no page is named).

/// A font as its tables.
#[derive(Debug, Clone, Default)]
pub struct Sfnt {
    /// The version: 00010000, `OTTO`, `true`.
    pub version: [u8; 4],
    /// The tables by their tags, in any order.
    pub tables: Vec<([u8; 4], Vec<u8>)>,
}

/// The sum of a table as words, the last one filled up with 0 (L214-L232).
pub fn checksum(table: &[u8]) -> u32 {
    table.chunks(4).fold(0, |sum, bytes| {
        let mut word = [0; 4];
        for (to, from) in word.iter_mut().zip(bytes) {
            *to = *from;
        }
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

/// The directories of `fonts` one after another from byte `base` of a file
/// on, then their tables, and where each directory begins. A table that two
/// fonts have alike is written once.
fn lay(fonts: &[Sfnt], base: usize) -> (Vec<u32>, Vec<u8>) {
    let directory = |font: &Sfnt| 12 + 16 * font.tables.len();
    let mut at = base + fonts.iter().map(directory).sum::<usize>();
    let (mut starts, mut out, mut data) = (Vec::new(), Vec::new(), Vec::new());
    let mut placed: Vec<(&[u8], usize)> = Vec::new();
    for font in fonts {
        starts.push((base + out.len()) as u32);
        out.extend(font.version);
        // L138-L140.
        let count = font.tables.len() as u16;
        let selector = count.checked_ilog2().unwrap_or(0) as u16;
        let range = 16 << selector;
        for field in [count, range, selector, (16 * count).saturating_sub(range)] {
            out.extend(field.to_be_bytes());
        }
        let mut tables: Vec<_> = font.tables.iter().collect();
        tables.sort_by_key(|(tag, _)| *tag);
        for (tag, table) in tables {
            let shared = placed.iter().find(|(other, _)| other == table);
            let offset = shared.map_or(at, |&(_, offset)| offset);
            if shared.is_none() {
                placed.push((table, at));
                data.extend(table);
                data.resize(data.len().next_multiple_of(4), 0);
                at += table.len().next_multiple_of(4);
            }
            out.extend(tag);
            for field in [checksum(table), offset as u32, table.len() as u32] {
                out.extend(field.to_be_bytes());
            }
        }
    }
    out.extend(data);
    (starts, out)
}

impl Sfnt {
    /// The font alone in its file, with the checksums of L236 to L242.
    pub fn write(&self) -> Vec<u8> {
        let mut font = self.clone();
        for (tag, table) in &mut font.tables {
            if let (b"head", Some(adjustment)) = (&*tag, table.get_mut(8..12)) {
                adjustment.fill(0);
            }
        }
        let (_, mut out) = lay(std::slice::from_ref(&font), 0);
        let adjustment = 0xB1B0_AFBA_u32.wrapping_sub(checksum(&out));
        let records = out.get(12..).unwrap_or_default().as_chunks::<16>().0;
        let head = records.iter().take(font.tables.len()).find_map(|record| {
            let (b"head", [_, _, _, _, a, b, c, d, length @ ..]) = record.split_first_chunk()?
            else {
                return None;
            };
            // A shorter table ends before the field.
            let has_field = u32::from_be_bytes(*length.first_chunk()?) >= 12;
            has_field.then_some(u32::from_be_bytes([*a, *b, *c, *d]) as usize)
        });
        if let Some(place) = head.and_then(|at| out.get_mut(at + 8..at + 12)) {
            place.copy_from_slice(&adjustment.to_be_bytes());
        }
        out
    }
}

/// A collection with a header of version `major`.0 (L310-L336). That of
/// version 2 ends with three fields for a signature, which are 0.
pub fn collection(major: u16, fonts: &[Sfnt]) -> Vec<u8> {
    let signature = if major == 2 { 12 } else { 0 };
    let (starts, body) = lay(fonts, 12 + 4 * fonts.len() + signature);
    let mut out = b"ttcf".to_vec();
    out.extend(major.to_be_bytes());
    out.extend([0, 0]);
    out.extend((fonts.len() as u32).to_be_bytes());
    out.extend(starts.iter().flat_map(|start| start.to_be_bytes()));
    out.resize(out.len() + signature, 0);
    out.extend(body);
    out
}

/// A `maxp` of version 1.0 (`maxp.md` L20-L34) whose maxima are all
/// `maximum`.
pub fn maxp(glyphs: u16, maximum: u16) -> Vec<u8> {
    let mut out = vec![0, 1, 0, 0];
    out.extend(glyphs.to_be_bytes());
    out.extend([maximum.to_be_bytes(); 13].concat());
    out
}

/// A `maxp` of version 0.5 (`maxp.md` L13-L14).
pub fn maxp_half(glyphs: u16) -> Vec<u8> {
    let [high, low] = glyphs.to_be_bytes();
    vec![0, 0, 0x50, 0, high, low]
}

/// An `hhea` (`hhea.md` L12-L29) with `metrics` records in `hmtx`. The
/// fields that a reader of PDF does not need are 0.
pub fn hhea(metrics: u16) -> Vec<u8> {
    let mut out = vec![0, 1];
    out.resize(34, 0);
    out.extend(metrics.to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: none - phase plan E2b, 4.2, "The font writer".
    // A `head` that ends before its field for the sum, which begins at byte 8
    // (`head.md`), has none, and the table after it stays as it was given:
    // 12 + 2 x 16 = 44, and the second table at 44 + 8 = 52.
    #[test]
    fn a_short_head_gets_no_sum() {
        let font = Sfnt {
            version: [0, 1, 0, 0],
            tables: vec![(*b"head", vec![7; 5]), (*b"hhea", vec![9; 8])],
        };
        let tables = [7, 7, 7, 7, 7, 0, 0, 0, 9, 9, 9, 9, 9, 9, 9, 9];
        assert_eq!(font.write()[44..], tables);
    }

    // spec: none - phase plan E2b, 4.2, "The font writer".
    // `otff` L133-L177: two tables, so searchRange 32, entrySelector 1 and
    // rangeShift 0, the records in the order of the tags, the tables from
    // byte 12 + 2 x 16 = 44 on, each at a multiple of four. FFFFFFFF + 2 is 1
    // in 32 bits, and 00000001 + 02000000 is the sum of five bytes.
    #[test]
    fn a_font_is_written_as_its_page_says() {
        let font = Sfnt {
            version: *b"OTTO",
            tables: vec![
                (*b"zz  ", vec![0, 0, 0, 1, 2]),
                (*b"CFF ", vec![0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 2]),
            ],
        };
        let expected = [
            &b"OTTO\0\x02\0\x20\0\x01\0\0"[..],
            b"CFF \0\0\0\x01\0\0\0\x2C\0\0\0\x08",
            b"zz  \x02\0\0\x01\0\0\0\x34\0\0\0\x05",
            b"\xFF\xFF\xFF\xFF\0\0\0\x02\0\0\0\x01\x02\0\0\0",
        ]
        .concat();
        assert_eq!(font.write(), expected);
    }

    // spec: none - phase plan E2b, 4.2, "The font writer".
    // `otff` L236-L242: checksumAdjustment is what the words of the whole file
    // lack to B1B0AFBA, and the sum of `head` in its record is the one with 0
    // in this field. Here: version 00010000, fields 00010010 and 00000000,
    // "head" 68656164, sum 00010000, offset 0000001C, length 0000000C, and
    // the table 00010000 make 6869619C; B1B0AFBA - 6869619C = 49474E1E.
    #[test]
    fn the_sum_of_the_whole_file_is_settled_in_head() {
        let font = Sfnt {
            version: [0, 1, 0, 0],
            tables: vec![(*b"head", vec![0, 1, 0, 0, 0, 0, 0, 0, 9, 9, 9, 9])],
        };
        let expected = [
            &b"\0\x01\0\0\0\x01\0\x10\0\0\0\0"[..],
            b"head\0\x01\0\0\0\0\0\x1C\0\0\0\x0C",
            b"\0\x01\0\0\0\0\0\0\x49\x47\x4E\x1E",
        ]
        .concat();
        assert_eq!(font.write(), expected);
    }

    // spec: none - phase plan E2b, 4.2, "The font writer".
    // `otff` L252, L273-L278, L314-L336: the header, one directory for each
    // font, offsets from the start of the file, and a table that both have once.
    // Version 1.0: the directories of 12 + 2 x 16 = 44 bytes at 12 + 2 x 4 =
    // 20 and at 64, the tables from 108 on.
    // Version 2.0 has 12 bytes more before the first directory.
    #[test]
    fn a_collection_shares_what_its_fonts_have_alike() {
        let font = |own: u8| Sfnt {
            version: [0, 1, 0, 0],
            tables: vec![(*b"glyf", vec![7; 4]), (*b"maxp", vec![own; 4])],
        };
        let data = collection(1, &[font(1), font(2)]);
        let directories = 20 + 2 * (12 + 2 * 16);
        assert_eq!(data[..20], *b"ttcf\0\x01\0\0\0\0\0\x02\0\0\0\x14\0\0\0\x40");
        assert_eq!(data[20 + 12 + 8..][..4], [0, 0, 0, directories]);
        assert_eq!(data[64 + 12 + 8..][..4], [0, 0, 0, directories]);
        let tables = [7, 7, 7, 7, 1, 1, 1, 1, 2, 2, 2, 2];
        assert_eq!(data[usize::from(directories)..], tables);

        let data = collection(2, &[font(1)]);
        assert_eq!(data[..16], *b"ttcf\0\x02\0\0\0\0\0\x01\0\0\0\x1C");
        assert_eq!(data[16..28], [0; 12]);
        assert_eq!(data[28..32], [0, 1, 0, 0]);
    }

    // spec: none - phase plan E2b, 4.2, "The font writer".
    // `maxp` L11-L34: 4 + 14 x 2 = 32 bytes, or 6; `hhea` L10-L29: 18 fields
    // of two bytes, the last one numberOfHMetrics.
    #[test]
    fn the_tables_have_the_lengths_of_their_pages() {
        let long = maxp(0x0102, 0x0304);
        assert_eq!(long.len(), 32);
        assert_eq!(long[..8], [0, 1, 0, 0, 1, 2, 3, 4]);
        assert_eq!(long[30..], [3, 4]);
        assert_eq!(maxp_half(0x0102), [0, 0, 0x50, 0, 1, 2]);
        let table = hhea(0x0102);
        assert_eq!(table.len(), 36);
        assert_eq!(table[..2], [0, 1]);
        assert_eq!(table[2..34], [0; 32]);
        assert_eq!(table[34..], [1, 2]);
    }
}
