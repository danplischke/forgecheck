//! `gen:repair-100m` (phase plan E1, 4.8): a PDF of at least 100,000,000
//! bytes with no cross-reference table and no `startxref`, so that only
//! the repair scan can find its objects. Made without randomness, so the
//! file and its hash never change.
//!
//! Objects: 1 the catalog, 2 the page tree root, then from 3 on four kinds
//! in turn by the number modulo 4: 0 a content stream of `DATA` bytes with
//! a direct `/Length`, 1 an annotation dictionary, 2 an array, 3 a stream
//! of `SEARCHED` bytes whose `/Length` is an indirect reference, so that
//! the scan searches for its `endstream`. The file ends with a trailer
//! whose `Root` is object 1.

/// The chunk size the file is read in: that of the document cache (phase
/// plan E1, 2.5).
pub const CHUNK: usize = 64 * 1024;

/// The length the file reaches before its trailer is written.
// mutant-equivalent: (`100_000_000` to `100000001`) the file is still of
// at least 100,000,000 bytes, which is all the plan asks.
const SIZE: usize = 100_000_000;

// Phase plan E1, 4.8: "at least 100,000,000 bytes".
const _: () = assert!(SIZE >= 100_000_000);

/// The data of a stream with a direct `/Length`.
const DATA: usize = 4_000;

/// The data of a stream whose `/Length` is a reference.
const SEARCHED: usize = 400;

/// The file, and the number of each kind of object: all objects, streams
/// with a direct `/Length`, and streams searched.
pub fn file() -> (Vec<u8>, Counts) {
    file_of(SIZE)
}

/// The file with objects added while it is shorter than `size`.
fn file_of(size: usize) -> (Vec<u8>, Counts) {
    // mutant-equivalent: (`+` to `*` or `-`, `8_192` to any other number)
    // the capacity only spares the copies of a growing vector; the bytes
    // are the same.
    let mut out = Vec::with_capacity(size + 8_192);
    out.extend_from_slice(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n");
    out.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    out.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Count 0 /Kids [] >>\nendobj\n");
    let line = b"BT /F1 12 Tf 72 712 Td (A line of text) Tj ET\n";
    let mut counts = Counts {
        objects: 2,
        by_length: 0,
        searched: 0,
    };
    let mut number: u64 = 2;
    while out.len() < size {
        number += 1;
        counts.objects += 1;
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        match number % 4 {
            0 => {
                counts.by_length += 1;
                out.extend_from_slice(format!("<< /Length {DATA} >>\nstream\n").as_bytes());
                out.extend(line.iter().copied().cycle().take(DATA));
                out.extend_from_slice(b"\nendstream");
            }
            1 => out.extend_from_slice(
                format!(
                    "<< /Type /Annot /Subtype /Link /Rect [0 0 {number} 10] /Border [0 0 0] >>"
                )
                .as_bytes(),
            ),
            2 => out.extend_from_slice(b"[1 2.5 -3 (a string) /Name 4 0 R true null]"),
            _ => {
                counts.searched += 1;
                out.extend_from_slice(b"<< /Length 2 0 R >>\nstream\r\n");
                out.extend(line.iter().copied().cycle().take(SEARCHED));
                out.extend_from_slice(b"\r\nendstream");
            }
        }
        out.extend_from_slice(b"\nendobj\n");
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\n%%EOF\n", number + 1).as_bytes(),
    );
    (out, counts)
}

/// What the file holds.
#[derive(Clone, Copy, Debug)]
pub struct Counts {
    /// All objects, numbered 1 to `objects`.
    pub objects: u64,
    /// Streams with a direct and correct `/Length`.
    pub by_length: u64,
    /// Streams whose `/Length` is a reference.
    pub searched: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "%PDF-1.7\n%\u{e2}\u{e3}\u{cf}\u{d3}\n";

    /// The text of the file as the module's comment describes it, for the
    /// objects 3 to `last`, worked out by hand.
    fn expected(last: u64) -> Vec<u8> {
        // The line of text is 46 bytes: 4,000 = 86 x 46 + 44, and
        // 400 = 8 x 46 + 32.
        let line = "BT /F1 12 Tf 72 712 Td (A line of text) Tj ET\n";
        let data = format!(
            "{}BT /F1 12 Tf 72 712 Td (A line of text) Tj E",
            line.repeat(86)
        );
        let searched = format!("{}BT /F1 12 Tf 72 712 Td (A line o", line.repeat(8));
        let objects = [
            format!("3 0 obj\n<< /Length 2 0 R >>\nstream\r\n{searched}\r\nendstream\nendobj\n"),
            format!("4 0 obj\n<< /Length 4000 >>\nstream\n{data}\nendstream\nendobj\n"),
            "5 0 obj\n<< /Type /Annot /Subtype /Link /Rect [0 0 5 10] /Border [0 0 0] >>\nendobj\n"
                .to_string(),
            "6 0 obj\n[1 2.5 -3 (a string) /Name 4 0 R true null]\nendobj\n".to_string(),
        ];
        let mut text: Vec<u8> = HEADER.chars().map(|c| c as u8).collect();
        text.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
        text.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Count 0 /Kids [] >>\nendobj\n");
        for object in objects.iter().take(usize::try_from(last).unwrap() - 2) {
            text.extend_from_slice(object.as_bytes());
        }
        text
    }

    fn trailer(size: u64) -> String {
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\n%%EOF\n")
    }

    // spec: none - phase plan E1, 4.8, `gen:repair-100m`, and the module's
    // comment: objects 3 on in turn by the number modulo 4, a stream of
    // 4,000 bytes with a direct `/Length`, an annotation, an array, a
    // stream of 400 bytes whose `/Length` is a reference; objects are added
    // while the file is shorter than the size, then the trailer.
    #[test]
    fn the_objects_follow_in_turn_until_the_file_has_its_size() {
        for (last, by_length, searched) in [(2, 0, 0), (3, 0, 1), (4, 1, 1), (5, 1, 1)] {
            let before = expected(last);
            let (file, counts) = file_of(before.len());
            let mut whole = before;
            whole.extend_from_slice(trailer(last + 1).as_bytes());
            assert_eq!(
                String::from_utf8_lossy(&file),
                String::from_utf8_lossy(&whole),
                "{last}"
            );
            assert_eq!(
                (counts.objects, counts.by_length, counts.searched),
                (last, by_length, searched),
                "{last}"
            );
            // One byte more takes one object more.
            let (file, counts) = file_of(expected(last).len() + 1);
            let mut whole = expected(last + 1);
            whole.extend_from_slice(trailer(last + 2).as_bytes());
            assert_eq!(file, whole, "{last} + 1");
            assert_eq!(counts.objects, last + 1, "{last} + 1");
        }
    }
}
