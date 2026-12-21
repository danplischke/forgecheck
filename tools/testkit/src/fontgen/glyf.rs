//! The glyphs of a TrueType font and the tables that lead to them (OpenType
//! 1.9.1; L is a line of the page of that name in
//! `specs-text/fonts/opentype/`).

use super::sfnt::{Sfnt, hhea, maxp};

/// A point: x, y, and whether it lies on the curve.
pub type Point = (i16, i16, bool);

/// A `head` (L11-L28) with this unitsPerEm and, with `long`, an
/// indexToLocFormat of 1. The box and the dates are 0.
pub fn head(units: u16, long: bool) -> Vec<u8> {
    let mut out = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0x5F, 0x0F, 0x3C, 0xF5];
    out.extend([0, 0]);
    out.extend(units.to_be_bytes());
    out.resize(46, 0);
    // lowestRecPPEM, fontDirectionHint, indexToLocFormat, glyphDataFormat.
    out.extend([0, 8, 0, 2, 0, long.into(), 0, 0]);
    out
}

/// An `hmtx` (L43-L44): advance and bearing of the first glyphs, then the
/// bearings of the others.
pub fn hmtx(metrics: &[(u16, i16)], bearings: &[i16]) -> Vec<u8> {
    let records = metrics.iter().flat_map(|(advance, bearing)| {
        let [a, b] = advance.to_be_bytes();
        let [c, d] = bearing.to_be_bytes();
        [a, b, c, d]
    });
    let bearings = bearings.iter().flat_map(|bearing| bearing.to_be_bytes());
    records.chain(bearings).collect()
}

/// A simple glyph (L33-L39, L64-L112): its contours with coordinates of 16
/// bits and a flag for each point, its box, and `instructions`.
pub fn simple(contours: &[&[Point]], instructions: &[u8]) -> Vec<u8> {
    let points = contours.concat();
    let bound = |value: fn(&Point) -> i16| {
        let values = points.iter().map(value);
        (values.clone().min().unwrap_or(0), values.max().unwrap_or(0))
    };
    let ((x0, x1), (y0, y1)) = (bound(|point| point.0), bound(|point| point.1));
    let mut words = vec![contours.len() as i16, x0, y0, x1, y1];
    let mut count = 0;
    for contour in contours {
        count += contour.len();
        words.push((count as u16).wrapping_sub(1).cast_signed());
    }
    words.push(instructions.len() as i16);
    let bytes = |words: &[i16]| words.iter().flat_map(|w| w.to_be_bytes()).collect();
    let mut out: Vec<u8> = bytes(&words);
    out.extend(instructions);
    out.extend(points.iter().map(|point| u8::from(point.2)));
    for value in [|point: &Point| point.0, |point: &Point| point.1] {
        let mut before = 0i16;
        for point in &points {
            out.extend(value(point).wrapping_sub(before).to_be_bytes());
            before = value(point);
        }
    }
    out
}

/// A component of a composite (L171-L275): its flags, to which the writer
/// adds bit 5, MORE_COMPONENTS, for all but the last; the glyph; the two
/// arguments, words with bit 0, else their low bytes; and the numbers of its
/// transformation.
#[derive(Debug, Clone, Default)]
pub struct Part {
    /// The flags of the component.
    pub flags: u16,
    /// The number of its glyph.
    pub glyph: u16,
    /// Its two arguments.
    pub args: [i16; 2],
    /// F2DOT14 numbers, as many as the flags ask for.
    pub scales: Vec<u16>,
}

/// A component at an offset in words.
pub fn at(glyph: u16, x: i16, y: i16) -> Part {
    Part {
        flags: 3,
        glyph,
        args: [x, y],
        scales: Vec::new(),
    }
}

/// A composite glyph with this xMin in its header; the rest of its box is 0.
pub fn composite(x_min: i16, parts: &[Part]) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFF];
    out.extend(x_min.to_be_bytes());
    out.extend([0; 6]);
    for (number, part) in parts.iter().enumerate() {
        let more = if number + 1 < parts.len() { 0x20 } else { 0 };
        out.extend((part.flags | more).to_be_bytes());
        out.extend(part.glyph.to_be_bytes());
        for arg in part.args.map(i16::to_be_bytes) {
            out.extend(if part.flags & 1 == 1 {
                &arg[..]
            } else {
                &arg[1..]
            });
        }
        out.extend(part.scales.iter().flat_map(|scale| scale.to_be_bytes()));
    }
    out
}

/// A `post` of this version (`post`, L19-L29), its other fields 0, and what
/// follows its header.
pub fn post(version: u32, rest: &[u8]) -> Vec<u8> {
    let mut out = version.to_be_bytes().to_vec();
    out.resize(32, 0);
    out.extend(rest);
    out
}

/// What follows the header of a `post` of version 2.0 (`post`, L61-L81): the
/// number of glyphs, the number of the name of each, and the strings.
pub fn post_names(numbers: &[u16], strings: &[&[u8]]) -> Vec<u8> {
    let mut out = (numbers.len() as u16).to_be_bytes().to_vec();
    out.extend(numbers.iter().flat_map(|number| number.to_be_bytes()));
    for string in strings {
        out.push(string.len() as u8);
        out.extend(*string);
    }
    out
}

/// A `loca` (L24-L34) of these offsets, in the long format or the short one.
pub fn loca(offsets: &[u32], long: bool) -> Vec<u8> {
    let entry = |&offset: &u32| match long {
        true => offset.to_be_bytes().to_vec(),
        false => ((offset / 2) as u16).to_be_bytes().to_vec(),
    };
    offsets.iter().flat_map(entry).collect()
}

/// A font of these glyphs, each an entry of `glyf`, with 1,000 units to the
/// em. The glyphs have an advance of 500 and a bearing that is the xMin of
/// their headers, so that none is moved.
pub fn truetype(glyphs: &[Vec<u8>]) -> Sfnt {
    let (mut glyf, mut offsets) = (Vec::new(), vec![0]);
    let mut metrics = Vec::new();
    for glyph in glyphs {
        let x_min = glyph.get(2..4).and_then(|bytes| bytes.try_into().ok());
        metrics.push((500, x_min.map_or(0, i16::from_be_bytes)));
        glyf.extend(glyph);
        glyf.resize(glyf.len().next_multiple_of(2), 0);
        offsets.push(glyf.len() as u32);
    }
    let count = glyphs.len() as u16;
    Sfnt {
        version: [0, 1, 0, 0],
        tables: vec![
            (*b"glyf", glyf),
            (*b"head", head(1000, true)),
            (*b"hhea", hhea(count)),
            (*b"hmtx", hmtx(&metrics, &[])),
            (*b"loca", loca(&offsets, true)),
            (*b"maxp", maxp(count, 0)),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: none - phase plan E2b, 4.2, "The font writer".
    // `glyf` L33-L39 and L64-L112: one contour, the box 1, -2, 3, 5; its last
    // point 2; one byte of instructions; the flags on, off, on; x 1, +2, -1;
    // y 5, -7, 0.
    #[test]
    fn a_glyph_is_written_as_its_page_says() {
        let glyph = simple(&[&[(1, 5, true), (3, -2, false), (2, -2, true)]], &[7]);
        let want = [
            &[0, 1, 0, 1, 0xFF, 0xFE, 0, 3, 0, 5, 0, 2, 0, 1, 7, 1, 0, 1][..],
            &[0, 1, 0, 2, 0xFF, 0xFF, 0, 5, 0xFF, 0xF9, 0, 0],
        ]
        .concat();
        assert_eq!(glyph, want);
        // Two contours: the points are numbered on (L72).
        let point = &[(0, 0, true)][..];
        assert_eq!(simple(&[point, point], &[])[10..16], [0, 0, 0, 1, 0, 0]);
    }

    // spec: none - the same. `head` L11-L28: 54 bytes, the magic number at 12,
    // unitsPerEm at 18, indexToLocFormat at 50. `loca` L28: half the offset.
    // `hmtx` L43 and L44.
    #[test]
    fn the_other_tables_are_written_as_their_pages_say() {
        for (long, format) in [(false, 0), (true, 1)] {
            let head = head(0x0102, long);
            assert_eq!(head.len(), 54);
            assert_eq!(head[..4], [0, 1, 0, 0]);
            assert_eq!(head[12..20], [0x5F, 0x0F, 0x3C, 0xF5, 0, 0, 1, 2]);
            assert_eq!(head[50..], [0, format, 0, 0]);
        }
        assert_eq!(loca(&[0, 0x0204], true), [0, 0, 0, 0, 0, 0, 2, 4]);
        assert_eq!(loca(&[0, 0x0204], false), [0, 0, 1, 2]);
        assert_eq!(hmtx(&[(0x0102, -1)], &[3]), [1, 2, 0xFF, 0xFF, 0, 3]);
    }

    // spec: none - the same. `loca` L8-L12: an entry for each glyph and one
    // more; a glyph of three bytes takes four, since offsets are even.
    #[test]
    fn a_font_has_its_glyphs_in_order() {
        let glyph = simple(&[&[(-5, 0, true)]], &[]);
        let font = truetype(&[vec![1, 2, 3], Vec::new(), glyph.clone()]);
        let table = |tag: &[u8; 4]| {
            let mut tables = font.tables.iter();
            tables.find(|(other, _)| other == tag).unwrap().1.clone()
        };
        assert_eq!(table(b"glyf"), [&[1, 2, 3, 0][..], &glyph, &[0]].concat());
        // 10 bytes of header, 2, 2, 1, 2 and 2 bytes, and one to fill up.
        assert_eq!(table(b"loca"), loca(&[0, 4, 4, 24], true));
        assert_eq!(table(b"hmtx"), hmtx(&[(500, 0), (500, 0), (500, -5)], &[]));
        assert_eq!(table(b"hhea"), hhea(3));
    }

    // spec: none - the same.
    // `glyf` L171-L186 and L222-L228: two components, the first with words and
    // one scale, 0.5; the second with the bytes -1 and 2.
    #[test]
    fn a_composite_is_written_as_its_page_says() {
        let first = Part {
            flags: 0x0B,
            scales: vec![0x2000],
            ..at(7, 258, -1)
        };
        let second = Part {
            flags: 2,
            ..at(8, -1, 2)
        };
        let want = [
            &[0xFF, 0xFF, 0xFF, 0xFB, 0, 0, 0, 0, 0, 0][..],
            &[0, 0x2B, 0, 7, 1, 2, 0xFF, 0xFF, 0x20, 0],
            &[0, 2, 0, 8, 0xFF, 2],
        ];
        assert_eq!(composite(-5, &[first, second]), want.concat());
    }

    // spec: none - the same. `post` L19-L29 and L61-L81.
    #[test]
    fn the_names_are_written_as_their_page_says() {
        let post = post(0x0002_0000, &post_names(&[3, 258], &[b"ab", b""]));
        assert_eq!(post[..5], [0, 2, 0, 0, 0]);
        assert_eq!(post[32..], [0, 2, 0, 3, 1, 2, 2, b'a', b'b', 0]);
    }
}
