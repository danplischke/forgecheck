//! A writer of the table `cmap` (OpenType 1.9.1; L is a line of `cmap.md` in
//! `specs-text/fonts/opentype/`). It checks nothing, so it writes damage too.

/// A `cmap` of version 0 (L34-L56) with a record for each subtable, under its
/// platform and encoding, in this order.
pub fn cmap(subtables: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0, 0];
    out.extend((subtables.len() as u16).to_be_bytes());
    let mut offset = 4 + 8 * subtables.len();
    for (platform, encoding, subtable) in subtables {
        out.extend(platform.to_be_bytes());
        out.extend(encoding.to_be_bytes());
        out.extend((offset as u32).to_be_bytes());
        offset += subtable.len();
    }
    for (_, _, subtable) in subtables {
        out.extend(subtable);
    }
    out
}

/// The format, the length, the language 0, and then these bytes.
fn subtable(format: u16, rest: &[u8]) -> Vec<u8> {
    let head = [format, 6 + rest.len() as u16, 0];
    let mut out = head.map(u16::to_be_bytes).concat();
    out.extend(rest);
    out
}

fn words(format: u16, words: impl IntoIterator<Item = u16>) -> Vec<u8> {
    let rest: Vec<u8> = words.into_iter().flat_map(u16::to_be_bytes).collect();
    subtable(format, &rest)
}

/// A subtable of format 0 (L201-L206): the glyphs of the codes from 0 on.
pub fn bytes(glyphs: &[u8]) -> Vec<u8> {
    subtable(0, glyphs)
}

/// A segment of a subtable of format 4: startCode, endCode, idDelta and
/// idRangeOffset.
pub type Segment = (u16, u16, u16, u16);

/// A subtable of format 4 (L276-L290) of these segments and this glyphIdArray.
pub fn segments(segments: &[Segment], glyphs: &[u16]) -> Vec<u8> {
    let count = segments.len() as u16;
    let entry = count.checked_ilog2().unwrap_or(0);
    let range = 2 << entry;
    let mut out = vec![2 * count, range, entry as u16];
    out.push((2 * count).wrapping_sub(range));
    out.extend(segments.iter().map(|segment| segment.1));
    out.push(0);
    out.extend(segments.iter().map(|segment| segment.0));
    out.extend(segments.iter().map(|segment| segment.2));
    out.extend(segments.iter().map(|segment| segment.3));
    out.extend(glyphs);
    words(4, out)
}

/// A subtable of format 6 (L367-L374): the glyphs of the codes from `first` on.
pub fn trimmed(first: u16, glyphs: &[u16]) -> Vec<u8> {
    let head = [first, glyphs.len() as u16];
    words(6, head.into_iter().chain(glyphs.iter().copied()))
}

/// A subtable of format 12 (L468-L486) of these groups: startCharCode,
/// endCharCode and startGlyphID.
pub fn groups(groups: &[[u32; 3]]) -> Vec<u8> {
    let count = groups.len() as u32;
    let head = [0x000C_0000, 16 + 12 * count, 0, count];
    let numbers = head.iter().chain(groups.as_flattened());
    numbers.flat_map(|number| number.to_be_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: none - phase plan E2b, 4.2: the writer against its page, by hand.
    // `cmap` L34-L56: a header of 4 bytes, records of 8, then the subtables.
    #[test]
    fn a_table_is_written_as_its_page_says() {
        let table = cmap(&[(3, 1, bytes(&[7])), (0, 4, vec![9])]);
        let want = [
            &[0, 0, 0, 2][..],
            &[0, 3, 0, 1, 0, 0, 0, 20, 0, 0, 0, 4, 0, 0, 0, 27],
            &[0, 0, 0, 7, 0, 0, 7, 9],
        ];
        assert_eq!(table, want.concat());
    }

    // spec: none - the same. L345-L354: the example of the page, whose delta
    // values are -9, -18, -80 and 1; behind it one entry of glyphIdArray.
    #[test]
    fn segments_are_written_as_their_page_says() {
        let example = [
            (10, 20, 0xFFF7, 0),
            (30, 90, 0xFFEE, 0),
            (153, 480, 0xFFB0, 0),
            (0xFFFF, 0xFFFF, 1, 2),
        ];
        let want = [
            &[4, 50, 0, 8, 8, 2, 0][..],
            &[20, 90, 480, 0xFFFF, 0],
            &[10, 30, 153, 0xFFFF],
            &[0xFFF7, 0xFFEE, 0xFFB0, 1],
            &[0, 0, 0, 2, 5],
        ];
        let want = want.concat().into_iter().flat_map(u16::to_be_bytes);
        assert!(segments(&example, &[5]).into_iter().eq(want));
        // L299-L302: 39 segments have 78, 64, 5 and 14.
        let many = segments(&[(0, 0, 0, 0); 39], &[]);
        assert_eq!(many[6..14], [0, 78, 0, 64, 0, 5, 0, 14]);
    }

    // spec: none - the same. L367-L374 and L468-L486.
    #[test]
    fn ranges_and_groups_are_written_as_their_pages_say() {
        let want = [0, 6, 0, 14, 0, 0, 0, 30, 0, 2, 0, 8, 1, 0];
        assert_eq!(trimmed(30, &[8, 256]), want);
        let want = [
            &[0, 12, 0, 0, 0, 0, 0, 28, 0, 0, 0, 0, 0, 0, 0, 1][..],
            &[0, 1, 0xF6, 0, 0, 1, 0xF6, 2, 0, 0, 0, 7],
        ];
        assert_eq!(groups(&[[0x1F600, 0x1F602, 7]]), want.concat());
    }
}
