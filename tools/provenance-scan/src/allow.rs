//! The allow-list of numeric tables. Phase plan E0, 6.11: "an allow-list
//! keyed to requirement rows for tables a specification mandates (the
//! SHA-256 constants are the first entry)".
//!
//! Source: that sentence. The file is a table of three columns, `hash`,
//! `requirement` and `note`, under a header line: the hash of a run of
//! ours as `PV002` prints it, the requirement row that mandates the
//! values, and what the table is.

use std::collections::BTreeSet;

/// The header line of the allow-list.
pub const HEADER: &str = "hash\trequirement\tnote";

/// The hashes that the allow-list `text` lists. `known` holds the IDs of
/// the requirement rows that exist.
///
/// # Errors
///
/// A text that is no table of three columns under [`HEADER`], a hash that
/// is not 16 hexadecimal digits in lower case or is listed twice, a
/// requirement that is not in `known`, an empty note; each with its line.
pub fn parse(text: &str, known: &BTreeSet<String>) -> Result<BTreeSet<u64>, String> {
    let header = "line 1: the header must be: hash, requirement, note";
    let Some(body) = text.strip_suffix('\n') else {
        if text.is_empty() {
            return Err(header.to_string());
        }
        let last = text.split('\n').count();
        return Err(format!("line {last}: the last line lacks its line feed"));
    };
    let mut lines = body.split('\n');
    if lines.next() != Some(HEADER) {
        return Err(header.to_string());
    }
    let mut allowed = BTreeSet::new();
    for (number, line) in (2usize..).zip(lines) {
        let entry = entry(line, known).map_err(|error| format!("line {number}: {error}"))?;
        if !allowed.insert(entry) {
            return Err(format!("line {number}: {entry:016x} is listed twice"));
        }
    }
    Ok(allowed)
}

/// The hash of one line of the allow-list.
fn entry(line: &str, known: &BTreeSet<String>) -> Result<u64, String> {
    let fields: Vec<&str> = line.split('\t').collect();
    let [hash, requirement, note] = fields.as_slice() else {
        return Err(format!("{} fields where 3 are expected", fields.len()));
    };
    let canonical = hash.len() == 16
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let value = u64::from_str_radix(hash, 16)
        .ok()
        .filter(|_| canonical)
        .ok_or_else(|| format!("not a hash: {hash}"))?;
    if !known.contains(*requirement) {
        return Err(format!("no requirement row {requirement}"));
    }
    if note.is_empty() {
        return Err("the note is empty".to_string());
    }
    Ok(value)
}

/// The requirement IDs of one table of `spec-coverage/`: the first field
/// of every line but the header.
pub fn requirement_ids(table: &str) -> impl Iterator<Item = String> + '_ {
    table
        .lines()
        .skip(1)
        .filter_map(|line| line.split('\t').next())
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> BTreeSet<String> {
        BTreeSet::from(["FIPS180-4:4.2.2:1".to_string(), "X:1".to_string()])
    }

    // spec: none - the format stated in the module text; phase plan E0,
    // 6.11: "keyed to requirement rows".
    #[test]
    fn the_allow_list_is_a_table_of_hashes_keyed_to_requirement_rows() {
        let text = "hash\trequirement\tnote\n\
                    00000000000000ff\tFIPS180-4:4.2.2:1\tthe constants K\n\
                    a000000000000001\tX:1\ta table\n";
        assert_eq!(
            parse(text, &known()),
            Ok(BTreeSet::from([0xff, 0xa000_0000_0000_0001]))
        );
        assert_eq!(
            parse("hash\trequirement\tnote\n", &known()),
            Ok(BTreeSet::new())
        );
    }

    // spec: none - the same; an entry that names no existing row, or is
    // not what the tool prints, stops the scan instead of allowing
    // something by accident.
    #[test]
    fn an_allow_list_that_is_wrong_is_refused_with_its_line() {
        let cases = [
            ("", "line 1: the header must be: hash, requirement, note"),
            (
                "hash\trequirement\n",
                "line 1: the header must be: hash, requirement, note",
            ),
            (
                "hash\trequirement\tnote",
                "line 1: the last line lacks its line feed",
            ),
            (
                "hash\trequirement\tnote\n00000000000000ff\tX:1\n",
                "line 2: 2 fields where 3 are expected",
            ),
            (
                "hash\trequirement\tnote\n00000000000000ff\tX:2\tn\n",
                "line 2: no requirement row X:2",
            ),
            (
                "hash\trequirement\tnote\n00000000000000ff\t\tn\n",
                "line 2: no requirement row ",
            ),
            (
                "hash\trequirement\tnote\n00000000000000FF\tX:1\tn\n",
                "line 2: not a hash: 00000000000000FF",
            ),
            (
                "hash\trequirement\tnote\nff\tX:1\tn\n",
                "line 2: not a hash: ff",
            ),
            (
                "hash\trequirement\tnote\n00000000000000ff\tX:1\t\n",
                "line 2: the note is empty",
            ),
            (
                "hash\trequirement\tnote\n00000000000000ff\tX:1\tn\n00000000000000ff\tX:1\tm\n",
                "line 3: 00000000000000ff is listed twice",
            ),
        ];
        for (text, message) in cases {
            assert_eq!(parse(text, &known()), Err(message.to_string()), "{text:?}");
        }
    }

    // spec: none - CLAUDE.md, "Specification coverage": a requirement
    // list has one row per line, the ID first, under a header line.
    #[test]
    fn requirement_ids_are_the_first_fields_below_the_header() {
        let table = "id\tlocation\tquote\nA:1\tp1\tq\nB:2:3\tp2\tr\n\nC\n";
        let ids: Vec<String> = requirement_ids(table).collect();
        assert_eq!(ids, ["A:1", "B:2:3", "C"]);
        assert_eq!(requirement_ids("id\n").count(), 0);
        assert_eq!(requirement_ids("").count(), 0);
    }
}
