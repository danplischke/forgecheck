//! `gen:classic-10k` (phase plan E1, 4.8, rules:resources:12): a PDF of
//! 10,000 objects with 1,000 pages and a classic cross-reference table; no
//! object streams, no cross-reference stream, no filters. Made without
//! randomness, so the file and its hash never change.
//!
//! Objects: 1 the catalog, 2 the page tree root, 3 a font, 4 to 1,003 the
//! pages, 1,004 to 2,003 their content streams (each with `/Length`), and
//! 2,004 to 10,000 annotations, arrays and numbers referred to by nothing.

/// The chunk size the file is read in: that of the document cache (phase
/// plan E1, 2.5).
pub const CHUNK: usize = 64 * 1024;

/// The objects of the file, numbered 1 to `OBJECTS`.
pub const OBJECTS: u32 = 10_000;

/// The pages of the file.
pub const PAGES: u32 = 1_000;

/// The file, and the offset of each object (index 0 is object 1).
pub fn file() -> (Vec<u8>, Vec<u64>) {
    let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::with_capacity(OBJECTS as usize);
    for number in 1..=OBJECTS {
        offsets.push(out.len() as u64);
        let body = body(number);
        out.extend_from_slice(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", OBJECTS + 1).as_bytes());
    for offset in &offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            OBJECTS + 1
        )
        .as_bytes(),
    );
    (out, offsets)
}

/// The body of object `number` (1 to `OBJECTS`), between `obj` and
/// `endobj`.
pub fn body(number: u32) -> String {
    let first_page = 4;
    let first_content = first_page + PAGES;
    match number {
        1 => "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        2 => {
            let kids: Vec<String> = (first_page..first_content)
                .map(|page| format!("{page} 0 R"))
                .collect();
            format!(
                "<< /Type /Pages /Count {PAGES} /Kids [{}] >>",
                kids.join(" ")
            )
        }
        3 => "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        n if n < first_content => format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
             /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",
            n + PAGES
        ),
        n if n < first_content + PAGES => {
            let page = n - first_content + 1;
            let content = format!("BT /F1 12 Tf 72 720 Td (Page {page}) Tj ET\n");
            format!(
                "<< /Length {} >>\nstream\n{content}endstream",
                content.len()
            )
        }
        n if n % 3 == 0 => format!(
            "<< /Type /Annot /Subtype /Text /Rect [{} 10 {} 40.5] \
             /Contents (note {n}) /F 4 >>",
            n % 500,
            n % 500 + 30
        ),
        n if n % 3 == 1 => format!("[{} 0 R {} 0 R /Name {}.25 true null]", n - 1, n - 2, n),
        n => format!("{n}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: none - phase plan E1, 4.8, `gen:classic-10k`, and the module's
    // comment: 1 the catalog, 2 the page tree, 3 a font, 4 to 1,003 the
    // pages, 1,004 to 2,003 their content streams, then annotations,
    // arrays and numbers in turn; the bodies worked out by hand.
    #[test]
    fn each_object_has_the_body_of_its_place() {
        let page = |contents: u32| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
                 /Resources << /Font << /F1 3 0 R >> >> /Contents {contents} 0 R >>"
            )
        };
        assert_eq!(body(1), "<< /Type /Catalog /Pages 2 0 R >>");
        assert_eq!(
            body(3),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"
        );
        assert_eq!(body(4), page(1004));
        assert_eq!(body(1003), page(2003));
        // "BT /F1 12 Tf 72 720 Td (Page 1) Tj ET\n" is 38 bytes.
        assert_eq!(
            body(1004),
            "<< /Length 38 >>\nstream\nBT /F1 12 Tf 72 720 Td (Page 1) Tj ET\nendstream"
        );
        assert_eq!(
            body(2003),
            "<< /Length 41 >>\nstream\nBT /F1 12 Tf 72 720 Td (Page 1000) Tj ET\nendstream"
        );
        // 2,004 is divisible by 3, and 2,004 mod 500 is 4.
        assert_eq!(
            body(2004),
            "<< /Type /Annot /Subtype /Text /Rect [4 10 34 40.5] /Contents (note 2004) /F 4 >>"
        );
        assert_eq!(body(2005), "[2004 0 R 2003 0 R /Name 2005.25 true null]");
        assert_eq!(body(2006), "2006");
        assert_eq!(body(10_000), "[9999 0 R 9998 0 R /Name 10000.25 true null]");
        let kids = body(2);
        assert!(
            kids.starts_with("<< /Type /Pages /Count 1000 /Kids [4 0 R 5 0 R 6 0 R "),
            "{kids}"
        );
        assert!(kids.ends_with(" 1002 0 R 1003 0 R] >>"), "{kids}");
        assert_eq!(kids.matches(" 0 R").count(), 1000);
    }

    // spec: none - phase plan E1, 4.8, `gen:classic-10k`: a classic
    // cross-reference table of the 10,000 objects (ISO 32000-1, 7.5.4, is
    // the format; the parser's tests prove the reading of it).
    #[test]
    fn the_table_gives_the_offset_of_each_object() {
        let (file, offsets) = file();
        assert_eq!(offsets.len(), 10_000);
        for (number, offset) in (1_u32..).zip(&offsets) {
            let at = usize::try_from(*offset).unwrap();
            let object = format!("{number} 0 obj\n{}\nendobj\n", body(number));
            assert_eq!(
                file.get(at..at + object.len()),
                Some(object.as_bytes()),
                "{number}"
            );
        }
        let table = b"xref\n0 10001\n0000000000 65535 f \n";
        let xref = file.windows(table.len()).rposition(|w| w == table).unwrap();
        let trailer = format!("trailer\n<< /Size 10001 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n");
        assert!(file.ends_with(trailer.as_bytes()));
        let entries = file.windows(10).filter(|w| w == b" 00000 n \n").count();
        assert_eq!(entries, 10_000);
    }
}
