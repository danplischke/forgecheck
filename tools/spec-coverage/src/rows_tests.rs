//! The unit tests of [`crate::rows`], cheap enough to run within the cap
//! of a mutant (U19-E1, U28-E1). Each reads a row file or a note written by
//! hand and compares the rows and findings with those phase plan E0, 3.3,
//! and phase plan E1, 6.13, give for it.

use crate::rows::{HEADER, Row, is_phase, parse};

/// The rows and the findings, as `CODE file:line text`, of the row file
/// `text` of the document `d`.
fn read(text: &str, numbered: bool) -> (Vec<Row<'_>>, Vec<String>) {
    let mut findings = Vec::new();
    let rows = parse("d", "p", text, numbered, &mut findings);
    let said = findings
        .iter()
        .map(|f| format!("{} {}:{} {}", f.code, f.file, f.line, f.text))
        .collect();
    (rows, said)
}

/// A row file of the rows with the IDs `ids`, each `planned` in E0a.
fn file(ids: &[&str]) -> String {
    let mut text = format!("{HEADER}\n");
    for id in ids {
        text.push_str(&format!(
            "{id}\tp1\tthe quote here\t-\tplanned\tE0a\t-\tr\n"
        ));
    }
    text
}

// spec: none - phase plan E1, 6.13: the phase that owes the writer half is
// the word after `writer:` in the clause that begins with it, when that
// word is a phase; prose names none.
#[test]
fn the_writer_phase_is_the_phase_after_writer() {
    let text = format!(
        "{HEADER}\n\
         d:s:1\tp1\tthe quote here\t-\tplanned\tE0a\tkind: k; writer: E3, later\tr\n\
         d:s:2\tp1\tthe quote here\t-\tplanned\tE0a\twriter: never emits it\tr\n\
         d:s:3\tp1\tthe quote here\t-\tplanned\tE0a\t-\tr\n"
    );
    let (rows, findings) = read(&text, true);
    assert_eq!(findings, Vec::<String>::new());
    let phases: Vec<Option<&str>> = rows.iter().map(Row::writer_phase).collect();
    assert_eq!(phases, [Some("E3"), None, None]);
}

// spec: none - phase plan E0, 3.3: a phase is `E` or `A`, a number without
// a leading zero, and at most one lower-case letter (`E0a`, `E12`, `A1`).
#[test]
fn a_phase_has_at_most_one_letter_after_its_number() {
    for (phase, expected) in [
        ("E0a", true),
        ("E12", true),
        ("A1", true),
        ("E0", true),
        ("E0ab", false),
        ("Ea", false),
        ("E01", false),
        ("B1", false),
    ] {
        assert_eq!(is_phase(phase), expected, "{phase}");
    }
}

// spec: none - phase plan E0, 3.3: a row file ends with a line feed; one
// that does not is reported on its last line.
#[test]
fn the_last_line_needs_a_line_feed() {
    let text = file(&["d:s:1"]);
    assert_eq!(read(&text, true).1, Vec::<String>::new());
    let cut = text.trim_end_matches('\n');
    assert_eq!(
        read(cut, true).1,
        ["SC001 p:2 the last line has no line feed"]
    );
}

// spec: none - phase plan E0, 3.3: the section of an ID is not empty and
// holds no white space; a model's rows carry the number 0.
#[test]
fn ids_have_their_forms() {
    assert_eq!(
        read(&file(&["d:a b:1"]), true).1,
        ["SC001 p:2 ID `d:a b:1` is not `d:<section>:<n>`"]
    );
    let text = file(&["d:Obj:Key"]);
    let (rows, findings) = read(&text, false);
    assert_eq!(findings, Vec::<String>::new());
    let numbers: Vec<(&str, usize)> = rows.iter().map(|r| (r.section, r.number)).collect();
    assert_eq!(numbers, [("Obj", 0)]);
}

// spec: none - phase plan E0, 3.3: "n running 1, 2, … per section without
// gaps"; a row whose predecessor is missing is reported.
#[test]
fn numbers_run_without_gaps() {
    assert_eq!(read(&file(&["d:s:1"]), true).1, Vec::<String>::new());
    assert_eq!(
        read(&file(&["d:s:2"]), true).1,
        ["SC001 p:2 ID `d:s:2` is out of sequence: `d:s:1` does not exist"]
    );
    assert_eq!(
        read(&file(&["d:s:1", "d:s:3"]), true).1,
        ["SC001 p:3 ID `d:s:3` is out of sequence: `d:s:2` does not exist"]
    );
}
