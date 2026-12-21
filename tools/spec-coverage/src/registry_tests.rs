//! The unit tests of [`crate::registry`], cheap enough to run within the
//! cap of a mutant (U19-E1, U28-E1). Each reads a registry written by hand
//! and compares the documents and findings with those phase plan E0, 3.1,
//! and phase plan E1, 3.3, give for it.

use crate::registry::{Document, HEADER, Kind, number, parse};
use crate::text::Headings;

/// The documents and the findings, as `CODE file:line text`, of the
/// registry whose entries are `lines`.
fn read(lines: &[&str]) -> (Vec<Document>, Vec<String>) {
    let text = format!("{HEADER}\n{}\n", lines.join("\n"));
    let mut findings = Vec::new();
    let documents = parse(&text, &mut findings);
    let said = findings
        .iter()
        .map(|f| format!("{} {}:{} {}", f.code, f.file, f.line, f.text))
        .collect();
    (documents, said)
}

/// The finding of the one entry `line`, or `None` when it is accepted.
fn refused(line: &str) -> Option<String> {
    read(&[line]).1.first().cloned()
}

fn one(line: &str) -> Document {
    let (documents, findings) = read(&[line]);
    assert_eq!(findings, Vec::<String>::new(), "{line}");
    documents
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no document in {line}"))
}

// spec: none - phase plan E0, 3.1: the registry begins with its header; a
// file that does not is reported on its line 1.
#[test]
fn a_wrong_header_is_reported_on_line_1() {
    let mut findings = Vec::new();
    assert_eq!(parse("name\tkind\n", &mut findings), Vec::new());
    let said: Vec<String> = findings
        .iter()
        .map(|f| format!("{} {}:{} {}", f.code, f.file, f.line, f.text))
        .collect();
    assert_eq!(
        said,
        ["SC001 spec-coverage/documents.tsv:1 the header is not the registry's"]
    );
}

// spec: none - phase plan E0, 3.1: a name is registered once; the second
// entry is reported and left out.
#[test]
fn a_name_registered_twice_keeps_its_first_entry() {
    let (documents, findings) = read(&[
        "d\tpaged\ta.md\t-\t-\t-\t-\t-",
        "d\tpaged\tb.md\t-\t-\t-\t-\t-",
    ]);
    let texts: Vec<&str> = documents.iter().map(|d| d.text.as_str()).collect();
    assert_eq!(texts, ["a.md"]);
    assert_eq!(
        findings,
        ["SC001 spec-coverage/documents.tsv:3 document `d` is registered twice"]
    );
}

// spec: none - phase plan E0, 3.1: a name is letters, digits, `-` and `_`,
// and not empty; the hash is `-` or 64 lower-case hexadecimal digits.
#[test]
fn names_and_hashes_have_their_alphabets() {
    assert_eq!(one("a_b-1\tpaged\tt.md\t-\t-\t-\t-\t-").name, "a_b-1");
    for name in ["", "a.b"] {
        assert_eq!(
            refused(&format!("{name}\tpaged\tt.md\t-\t-\t-\t-\t-")),
            Some(format!(
                "SC001 spec-coverage/documents.tsv:2 `{name}` is not a document name"
            ))
        );
    }
    let lower = "a".repeat(64);
    assert_eq!(
        one(&format!("d\tpaged\tt.md\t{lower}\t-\t-\t-\t-")).sha256,
        Some(lower)
    );
    for hash in ["A".repeat(64), "a".repeat(63)] {
        assert_eq!(
            refused(&format!("d\tpaged\tt.md\t{hash}\t-\t-\t-\t-")),
            Some(
                "SC001 spec-coverage/documents.tsv:2 the hash is neither `-` nor 64 \
                 lower-case hexadecimal digits"
                    .to_string()
            ),
            "{hash}"
        );
    }
}

// spec: none - phase plan E0, 3.1, column `options`: `headings` takes
// `markdown`, and `printed` the offset of printed from physical pages.
#[test]
fn options_set_the_headings_and_the_printed_offset() {
    let document = one("d\tlines\tt.md\t-\t-\t-\t-\theadings: rfc; headings: markdown");
    assert_eq!(document.kind, Kind::Lines(Headings::Markdown));
    assert_eq!(
        one("d\tpaged\tt.md\t-\t-\t-\t-\tprinted: -2").printed,
        Some(-2)
    );
    assert_eq!(
        refused("d\tpaged\tt.md\t-\t-\t-\t-\tprinted: x"),
        Some("SC001 spec-coverage/documents.tsv:2 `x` is not a page offset".to_string())
    );
}

// spec: none - phase plan E1, 3.3: a paged document claims pages `p<a>` or
// ranges `p<a>-p<b>`, both ends included.
#[test]
fn a_paged_document_claims_its_page_ranges() {
    let document = one("d\tpaged\tt.md\t-\t-\t-\tp3-p5,p9\t-");
    let claimed: Vec<u64> = (1..=10)
        .filter(|&page| document.claims_page(page))
        .collect();
    assert_eq!(claimed, [3, 4, 5, 9]);
}

// spec: none - phase plan E0, 2.6, SC018: `partly` names pages of a paged
// document in the form of its claims, and claims none of them.
#[test]
fn partly_names_pages_and_claims_none() {
    let document = one("d\tpaged\tt.md\t-\t-\t-\tp2\tprinted: -2; partly: p3-p5,p9");
    assert_eq!(document.partly, [(3, 5), (9, 9)]);
    assert_eq!(document.pages, [(2, 2)]);
    for bad in ["p5-p3", "p0", "L1-L2", "-"] {
        assert_eq!(
            refused(&format!("d\tpaged\tt.md\t-\t-\t-\t-\tpartly: {bad}")),
            Some(format!(
                "SC001 spec-coverage/documents.tsv:2 `{bad}` is not a page `p<a>` or pages \
                 `p<a>-p<b>`"
            ))
        );
    }
    assert_eq!(
        refused("d\tlines\tt.md\t-\t-\t-\t-\tpartly: p3"),
        Some("SC001 spec-coverage/documents.tsv:2 only a paged document has `partly`".to_string())
    );
}

// spec: none - phase plan E0, 3.1: numbers are decimal, at least 1, with
// no sign and no leading zero.
#[test]
fn a_number_has_no_leading_zero() {
    for (digits, expected) in [
        ("12", Some(12)),
        ("0", None),
        ("07", None),
        ("", None),
        ("1x", None),
        ("+1", None),
    ] {
        assert_eq!(number(digits), expected, "{digits:?}");
    }
}
