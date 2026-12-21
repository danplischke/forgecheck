//! `cargo xtask fontdata`: the data that `pdf-font` carries (phase plan E2b,
//! section 7): the 14 fonts of PDFium, taken out of its C++ sources, with
//! their notices; and the predefined CMaps, packed from Adobe's files below
//! `specs/` (D10). The format of these is described in
//! `crates/pdf-font/src/cmap/packed.rs`.
//!
//! The files are read here by a strict reader of its own, which refuses
//! whatever it does not know: so the test in `pdf-font` that reads the same
//! files with the CMap parser compares two readers.

use std::path::Path;

use testkit::deflate::{Kind, Token, deflate_blocks};

use crate::error::XtaskError;

/// Where the tables lie, relative to the root.
pub const TABLES_DIR: &str = "crates/pdf-font/data/cmaps";
/// Where Adobe's files lie, relative to the root.
const SOURCES: &str = "specs/fonts/adobe/cmap-resources";

/// The tables of each directory of [`SOURCES`]: the names of ISO 32000-1,
/// Table 118 but Identity-H and Identity-V, which `pdf-font` knows without a
/// table, and the four that only PDF 1.2 lists. A name without its end
/// stands for both writing modes.
const NAMES: [(&str, &str); 5] = [
    (
        "Adobe-GB1-6",
        "GB-EUC GBpc-EUC GBK-EUC GBKp-EUC GBK2K UniGB-UCS2 UniGB-UTF16",
    ),
    (
        "Adobe-CNS1-7",
        "B5pc HKscs-B5 ETen-B5 ETenms-B5 CNS-EUC UniCNS-UCS2 UniCNS-UTF16",
    ),
    (
        "Adobe-Japan1-7",
        "83pv-RKSJ-H 90ms-RKSJ 90msp-RKSJ 90pv-RKSJ-H Add-RKSJ EUC Ext-RKSJ H V UniJIS-UCS2 \
         UniJIS-UCS2-HW UniJIS-UTF16",
    ),
    (
        "Adobe-Korea1-2",
        "KSC-EUC KSCms-UHC KSCms-UHC-HW KSCpc-EUC-H UniKS-UCS2 UniKS-UTF16 KSC-Johab",
    ),
    ("deprecated/Adobe-Japan2-0", "Hojo-EUC"),
];

/// Where the fonts lie, relative to the root.
pub const FONTS_DIR: &str = "crates/pdf-font/data/fonts";
/// Where the notices of the fonts lie.
const NOTICES_DIR: &str = "crates/pdf-font/data/licences";
/// Where PDFium lies, relative to the root. It is not in the repository.
const PDFIUM: &str = "pdfium-upstream";
/// Where the fonts are in it, each an array in a C++ file.
const FONT_SOURCES: &str = "pdfium-upstream/core/fxge/fontdata/chromefontdata";

/// PDFium's fonts for the standard 14 (ISO 32000-1, 9.6.2.2). Its two
/// multiple-master fonts are left out (D8).
const FONTS: [&str; 14] = [
    "FoxitFixed",
    "FoxitFixedItalic",
    "FoxitFixedBold",
    "FoxitFixedBoldItalic",
    "FoxitSans",
    "FoxitSansItalic",
    "FoxitSansBold",
    "FoxitSansBoldItalic",
    "FoxitSerif",
    "FoxitSerifItalic",
    "FoxitSerifBold",
    "FoxitSerifBoldItalic",
    "FoxitSymbol",
    "FoxitDingbats",
];

/// A packed table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// Its name, which is that of its file.
    pub name: String,
    /// The file it is made from, relative to the root.
    pub source: String,
    /// The bytes of its file.
    pub packed: Vec<u8>,
}

/// Packs every table.
///
/// # Errors
///
/// A file that cannot be read, or that has what this reader does not know.
pub fn tables(root: &Path) -> Result<Vec<Table>, XtaskError> {
    let mut tables = Vec::new();
    for (directory, names) in NAMES {
        for name in names.split_whitespace().flat_map(both_modes) {
            let source = format!("{SOURCES}/{directory}/CMap/{name}");
            let text = std::fs::read(root.join(&source)).map_err(|e| failed(&source, e))?;
            let columns = read(&String::from_utf8_lossy(&text))
                .and_then(|file| file.columns())
                .map_err(|e| failed(&source, e))?;
            tables.push(Table {
                name,
                source,
                packed: deflate(&columns),
            });
        }
    }
    Ok(tables)
}

fn failed(path: &str, why: impl std::fmt::Display) -> XtaskError {
    XtaskError::Environment(format!("{path}: {why}"))
}

/// The names that a word of [`NAMES`] stands for.
fn both_modes(word: &str) -> Vec<String> {
    if word.ends_with("-H") || word.len() == 1 {
        vec![word.to_string()]
    } else {
        vec![format!("{word}-H"), format!("{word}-V")]
    }
}

/// A file that is taken over: its path, what it is from, and its bytes.
pub type Taken = (String, String, Vec<u8>);

/// The fonts and their two notices: PDFium's licence, unchanged, and the
/// lines above the array, which the files of all fonts have in common.
///
/// # Errors
///
/// A file that cannot be read, that has no array of the length it tells, or
/// whose head is not that of the others.
pub fn fonts(root: &Path) -> Result<Vec<Taken>, XtaskError> {
    let read = |path: &str| std::fs::read_to_string(root.join(path)).map_err(|e| failed(path, e));
    let mut taken = Vec::new();
    let mut head: Option<String> = None;
    for name in FONTS {
        let source = format!("{FONT_SOURCES}/{name}.cpp");
        let text = read(&source)?;
        let (own, font) = font(&text, name).map_err(|e| failed(&source, e))?;
        if *head.get_or_insert_with(|| own.clone()) != own {
            return Err(failed(&source, "its head is not that of the others"));
        }
        taken.push((format!("{FONTS_DIR}/{name}.cff"), source, font));
    }
    let heads = format!("{FONT_SOURCES}/*.cpp");
    let head = head.unwrap_or_default().into_bytes();
    taken.push((format!("{NOTICES_DIR}/pdfium-fonts.txt"), heads, head));
    let licence = format!("{PDFIUM}/LICENSE");
    let text = read(&licence)?.into_bytes();
    taken.push((format!("{NOTICES_DIR}/pdfium.txt"), licence, text));
    Ok(taken)
}

/// The comment that the C++ source `text` begins with, without its slashes,
/// and the bytes of the array `k<name>FontData`, as many as its type says.
fn font(text: &str, name: &str) -> Result<(String, Vec<u8>), String> {
    let name = format!("k{name}FontData");
    let (before, after) = text
        .split_once(&format!("> {name} = {{{{"))
        .ok_or_else(|| format!("no array `{name}`"))?;
    let count: usize = before
        .rsplit_once("std::array<uint8_t, ")
        .and_then(|(_, count)| count.parse().ok())
        .ok_or_else(|| format!("`{name}` is no array of bytes with a length"))?;
    let (body, _) = after
        .split_once("}};")
        .ok_or_else(|| format!("`{name}` has no end"))?;
    let words = body.split(',').map(str::trim);
    let bytes = words.filter(|word| !word.is_empty()).map(|word| {
        word.strip_prefix("0x")
            .and_then(|digits| u8::from_str_radix(digits, 16).ok())
            .ok_or_else(|| format!("`{word}` in `{name}` is no byte"))
    });
    let bytes = bytes.collect::<Result<Vec<u8>, String>>()?;
    if bytes.len() != count {
        return Err(format!("`{name}` has {} bytes, not {count}", bytes.len()));
    }
    let mut head = String::new();
    for line in before.lines().take_while(|line| !line.starts_with('#')) {
        let line = match line.strip_prefix("// ") {
            Some(line) => line,
            None if line.is_empty() => line,
            None => return Err(format!("a head that is no comment: `{line}`")),
        };
        head.push_str(line);
        head.push('\n');
    }
    Ok((format!("{}\n", head.trim_end()), bytes))
}

/// `fontdata`: writes the fonts and the tables and prints for each its row of the table
/// "Data" in `docs/dependencies.md`, without the decision.
///
/// # Errors
///
/// What [`tables`] refuses, and a file that cannot be written.
pub fn run(root: &Path) -> Result<(), XtaskError> {
    let mut files = fonts(root)?;
    files.extend(tables(root)?.into_iter().map(|table| {
        let path = format!("{TABLES_DIR}/{}", table.name);
        (path, table.source, table.packed)
    }));
    let mut bytes = 0;
    for (path, source, data) in &files {
        std::fs::write(root.join(path), data).map_err(|e| failed(path, e))?;
        bytes += data.len();
        let hash = testkit::sha256::digest(data).map(|hash| testkit::sha256::hex(&hash));
        let hash = hash.map_err(|e| failed(path, format!("{e:?}")))?;
        println!("| `{path}` | `{source}` | {hash} |");
    }
    println!("{} files, {bytes} bytes", files.len());
    Ok(())
}

/// Codes of one length, from the first to the last, and the first CID.
type Range = (usize, u32, u32, u32);

/// What a CMap file says.
#[derive(Debug, Default, PartialEq, Eq)]
struct File {
    wmode: Option<u8>,
    ordering: String,
    supplement: u8,
    parent: String,
    codespace: Vec<Range>,
    mapped: Vec<Range>,
    notdef: Vec<Range>,
}

/// Reads a CMap file of Adobe.
fn read(text: &str) -> Result<File, String> {
    let mut file = File::default();
    let lines = text.lines().filter(|line| !line.starts_with('%'));
    let mut words = lines.flat_map(str::split_whitespace);
    let mut before = "";
    while let Some(word) = words.next() {
        match word {
            "/WMode" => file.wmode = Some(number(words.next())?),
            "/Supplement" => file.supplement = number(words.next())?,
            "/Ordering" => {
                let text = words.next().and_then(|word| word.strip_prefix('('));
                let text = text.and_then(|word| word.strip_suffix(')'));
                file.ordering = text.ok_or("an ordering that is no string")?.to_string();
            }
            "/Registry" => {
                if words.next() != Some("(Adobe)") {
                    return Err("another registry than Adobe".to_string());
                }
            }
            "usecmap" => {
                let name = before.strip_prefix('/').ok_or("usecmap without a name")?;
                file.parent = name.to_string();
            }
            _ => {
                let Some(set) = word.strip_prefix("begin") else {
                    before = word;
                    continue;
                };
                let (ranges, to, cid) = match set {
                    "codespacerange" => (&mut file.codespace, true, false),
                    "cidrange" => (&mut file.mapped, true, true),
                    "cidchar" => (&mut file.mapped, false, true),
                    "notdefrange" => (&mut file.notdef, true, true),
                    "" | "cmap" => continue,
                    _ => return Err(format!("an unknown set {set}")),
                };
                for _ in 0..number::<u32>(Some(before))? {
                    let (length, first) = code(words.next())?;
                    let last = if to {
                        code(words.next())?
                    } else {
                        (length, first)
                    };
                    let value = if cid { number(words.next())? } else { 0 };
                    if last.0 != length || last.1 < first {
                        return Err(format!("the range from {first:X} to {:X}", last.1));
                    }
                    ranges.push((length, first, last.1, value));
                }
                if words.next().and_then(|end| end.strip_prefix("end")) != Some(set) {
                    return Err(format!("a set {set} without its end"));
                }
            }
        }
        before = word;
    }
    Ok(file)
}

fn number<T: std::str::FromStr>(word: Option<&str>) -> Result<T, String> {
    let number = word.and_then(|word| word.parse().ok());
    number.ok_or_else(|| format!("{word:?} is not the number it should be"))
}

/// The length of a code `<0A1b>` and its number.
fn code(word: Option<&str>) -> Result<(usize, u32), String> {
    let digits = word.and_then(|word| word.strip_prefix('<')?.strip_suffix('>'));
    let digits = digits.filter(|digits| [2, 4, 6, 8].contains(&digits.len()));
    let code =
        digits.and_then(|digits| Some((digits.len() / 2, u32::from_str_radix(digits, 16).ok()?)));
    code.ok_or_else(|| format!("{word:?} is not a code"))
}

impl File {
    /// The bytes that are deflated, in the parts that get codes of their own.
    fn columns(mut self) -> Result<Vec<Vec<u8>>, String> {
        let byte = |number: usize| u8::try_from(number).map_err(|e| e.to_string());
        let mut head = vec![self.wmode.ok_or("no WMode")?, self.supplement];
        for text in [&self.ordering, &self.parent] {
            head.push(byte(text.len())?);
            head.extend(text.bytes());
        }
        // By length, as `pdf-font` asks them.
        self.codespace.sort_by_key(|range| range.0);
        head.push(byte(self.codespace.len())?);
        for (length, first, last, _) in &self.codespace {
            head.push(byte(*length)?);
            for end in [first, last] {
                head.extend(end.to_be_bytes().iter().skip(4 - length));
            }
        }
        let mut parts = Vec::new();
        for (ranges, counting) in [(&mut self.notdef, false), (&mut self.mapped, true)] {
            let [counts, gaps, spans, high, low] = split(ranges, counting)?;
            head.extend(counts);
            if counting {
                parts.extend([gaps, spans, high, low]);
            } else {
                head.extend([gaps, spans, high, low].concat());
            }
        }
        parts.insert(0, head);
        Ok(parts)
    }
}

/// The columns of a list of ranges: how many there are for each length, the
/// codes between them, the codes they have beyond the first, and the high
/// and the low byte of what their CIDs differ from the one to be expected.
fn split(ranges: &mut [Range], counting: bool) -> Result<[Vec<u8>; 5], String> {
    ranges.sort_unstable();
    let mut columns = <[Vec<u8>; 5]>::default();
    let [counts, gaps, spans, high, low] = &mut columns;
    let mut expected = 0_u16;
    for length in 1..=4 {
        let of_length: Vec<&Range> = ranges.iter().filter(|range| range.0 == length).collect();
        group(of_length.len() as u32, counts);
        let mut next = 0;
        for (_, first, last, cid) in of_length {
            let gap = u64::from(*first).checked_sub(next);
            let gap = gap.ok_or_else(|| format!("two ranges have the code {first:X}"))?;
            group(gap as u32, gaps);
            group(last - first, spans);
            next = u64::from(*last) + 1;
            let end = if counting { cid + (last - first) } else { *cid };
            let end = u16::try_from(end).map_err(|e| format!("the CID {end}: {e}"))?;
            // Folded: small differences either way have a high byte of 0.
            let more = (*cid as u16).wrapping_sub(expected);
            let folded = if more < 0x8000 {
                more << 1
            } else {
                !(more << 1)
            };
            high.push((folded >> 8) as u8);
            low.push(folded as u8);
            expected = end.wrapping_add(1);
        }
    }
    Ok(columns)
}

/// Seven bits a byte, the lowest first, the high bit set but in the last.
fn group(mut number: u32, out: &mut Vec<u8>) {
    while number > 0x7F {
        out.push(number as u8 | 0x80);
        number >>= 7;
    }
    out.push(number as u8);
}

/// The shortest of three ways to deflate `parts`: each in a block of its own
/// codes, all in one such block, and all in one with the fixed codes.
fn deflate(parts: &[Vec<u8>]) -> Vec<u8> {
    let data = parts.concat();
    let mut ends = Vec::new();
    for part in parts {
        ends.push(ends.last().unwrap_or(&0) + part.len());
    }
    let blocks = tokens(&data, &ends);
    let whole = [blocks.concat()];
    let ways = [
        deflate_blocks(&blocks, Kind::Dynamic),
        deflate_blocks(&whole, Kind::Dynamic),
        deflate_blocks(&whole, Kind::Fixed),
    ];
    ways.into_iter().min_by_key(Vec::len).unwrap_or_default()
}

/// Every place of `data` by its first three bytes: the last place with the
/// same three, and for each place the one before it.
struct Places {
    last: std::collections::HashMap<[u8; 3], usize>,
    before: Vec<Option<usize>>,
}

impl Places {
    /// The longest match for the data at `at`, not past `end`, and how far
    /// back it lies; of the same length the nearest, and of the last 256
    /// places alone. `at` is added. They are asked for in order.
    fn longest(&mut self, data: &[u8], at: usize, end: usize) -> (usize, usize) {
        let rest = data.get(at..end.min(at + 258)).unwrap_or_default();
        let mut place = match rest.first_chunk() {
            Some(three) => self.last.insert(*three, at),
            None => None,
        };
        self.before.push(place);
        let mut best = (0, 0);
        for _ in 0..256 {
            let Some(from) = place.filter(|from| at - from <= 32_768) else {
                break;
            };
            let same = data.iter().skip(from).zip(rest);
            let length = same.take_while(|(one, other)| one == other).count();
            if length > best.0 {
                best = (length, at - from);
                if length == rest.len() {
                    break;
                }
            }
            place = self.before.get(from).copied().flatten();
        }
        best
    }
}

/// The literals and matches of RFC 1951, 4, a list for each part: a match is
/// put off when the next byte begins a longer one.
fn tokens(data: &[u8], ends: &[usize]) -> Vec<Vec<Token>> {
    let mut places = Places {
        last: Default::default(),
        before: Vec::new(),
    };
    let mut at = 0;
    let mut blocks = Vec::new();
    for &end in ends {
        let mut block = Vec::new();
        // The match at `at`, and the one after it when that was asked for.
        let mut here = None;
        while at < end {
            let (length, back) = here.take().unwrap_or_else(|| places.longest(data, at, end));
            let next = (at + 1 < end).then(|| places.longest(data, at + 1, end));
            if length < 3 || next.is_some_and(|next| next.0 > length) {
                block.push(Token::Literal(data.get(at).copied().unwrap_or_default()));
                at += 1;
                here = next;
                continue;
            }
            block.push(Token::Match(length as u16, back as u16));
            for passed in at + 2..at + length {
                places.longest(data, passed, end);
            }
            at += length;
        }
        blocks.push(block);
    }
    blocks
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    /// A file of Adobe in little.
    const FILE: &str = "%%Title: (A)\n/CIDInit /ProcSet findresource begin\nbegincmap\n\
        /Parent-H usecmap\n/Registry (Adobe) def\n/Ordering (GB1) def\n/Supplement 2 def\n\
        /WMode 1 def\n1 begincodespacerange\n <8140> <9ffC>\nendcodespacerange\n\
        1 begincidchar\n<41> 9\nendcidchar\n2 begincidrange\n<8140> <8240> 4\n\
        <42> <43> 6\nendcidrange\n1 beginnotdefrange\n<00> <1f> 7\nendnotdefrange\nendcmap\n";

    // spec: none - phase plan E2b, D10: the files are read and put into the
    // form that `crates/pdf-font/src/cmap/packed.rs` describes.
    #[test]
    fn a_cmap_file_is_packed() {
        let file = read(FILE).unwrap();
        let expected = File {
            wmode: Some(1),
            ordering: "GB1".to_string(),
            supplement: 2,
            parent: "Parent-H".to_string(),
            codespace: vec![(2, 0x8140, 0x9FFC, 0)],
            mapped: vec![
                (1, 0x41, 0x41, 9),
                (2, 0x8140, 0x8240, 4),
                (1, 0x42, 0x43, 6),
            ],
            notdef: vec![(1, 0, 0x1F, 7)],
        };
        assert_eq!(file, expected);
        // The differences are 9 (18), 6 - 10 = -4 (7) and 4 - 8 = -4 (7).
        let head = b"\x01\x02\x03GB1\x08Parent-H\x01\x02\x81\x40\x9F\xFC";
        let parts = [
            [&head[..], &[1, 0, 0, 0, 0, 0x1F, 0, 14, 2, 1, 0, 0]].concat(),
            vec![0x41, 0, 0xC0, 0x82, 2],
            vec![0, 1, 0x80, 2],
            vec![0, 0, 0],
            vec![18, 7, 7],
        ];
        assert_eq!(file.columns().unwrap(), parts);
    }

    // spec: none - phase plan E2b, D10: whatever the reader does not know, it
    // refuses, so that no table is made of half a file.
    #[test]
    fn a_file_that_is_not_as_expected_is_refused() {
        for (from, to) in [
            ("(Adobe)", "(Other)"),
            ("(GB1)", "GB1"),
            ("/Parent-H", "Parent-H"),
            ("/WMode 1", "/WMode x"),
            ("/WMode 1", "/Mode 1"),
            ("Supplement 2", "Supplement 256"),
            ("cidchar", "bfchar"),
            ("1 begincidchar", "2 begincidchar"),
            ("2 begincidrange", "1 begincidrange"),
            ("<8140> <8240>", "<8140> <40>"),
            ("<8140> <8240>", "<8140> <813F>"),
            ("<41> 9", "<4> 9"),
            ("<41> 9", "41 9"),
            ("<41> 9", "<4G> 9"),
            ("<41> 9", "<42> 9"),
            ("<43> 6", "<43> 65535"),
        ] {
            assert!(FILE.contains(from));
            let packed = read(&FILE.replace(from, to)).and_then(File::columns);
            assert!(packed.is_err(), "{from} as {to}");
        }
        assert!(
            read(&FILE.replace("<43> 6", "<43> 65534"))
                .and_then(File::columns)
                .is_ok()
        );
    }

    // spec: none - RFC 1951, 4: of the matches the longest, put off for a
    // longer one at the next byte; parts do not share a match, but later ones
    // reach back into earlier ones.
    #[test]
    fn matches_are_found() {
        use Token::{Literal, Match};
        let all = |data: &[u8]| tokens(data, &[data.len()]).concat();
        let abc = [Literal(b'a'), Literal(b'b'), Literal(b'c')];
        assert_eq!(all(b"abcabc"), [&abc[..], &[Match(3, 3)]].concat());
        // "bcde" at the next byte is longer than "abc".
        let lazy = all(b"abcxbcde-abcde");
        assert_eq!(lazy[lazy.len() - 2..], [Literal(b'a'), Match(4, 6)]);
        let run = all(&[7; 260]);
        assert_eq!(run, [Literal(7), Match(258, 1), Literal(7)]);
        let parts = tokens(b"abcabcabc", &[4, 9]);
        assert_eq!(parts[0], [&abc[..], &[Literal(b'a')]].concat());
        assert_eq!(parts[1], [Match(5, 3)]);
    }

    // spec: none - phase plan E2b, section 7: the form of PDFium's font files,
    // seen in pdfium-upstream: a head of comments, then hexadecimal bytes of
    // one or two digits, a comma after the last.
    #[test]
    fn a_font_is_read_as_long_as_it_says() {
        let source = |count: &str, body: &str| {
            format!(
                "// Copyright A\n// more.\n\n// Original B\n\n#include \"x.h\"\n\n\
                 const std::array<uint8_t, {count}> kSansFontData = {{{{\n{body}}}}};\n"
            )
        };
        let head = "Copyright A\nmore.\n\nOriginal B\n".to_string();
        assert_eq!(
            font(&source("4", "    0x1,  0x0,\n    0xff, 0x2a,\n"), "Sans"),
            Ok((head, vec![1, 0, 255, 42]))
        );
        for (count, body, wrong) in [
            ("3", "0x1, 0x2,", "`kSansFontData` has 2 bytes, not 3"),
            ("1", "0x1, 0x2,", "`kSansFontData` has 2 bytes, not 1"),
            ("1", "0x100,", "`0x100` in `kSansFontData` is no byte"),
            ("1", "17,", "`17` in `kSansFontData` is no byte"),
            (
                "n",
                "0x1,",
                "`kSansFontData` is no array of bytes with a length",
            ),
        ] {
            assert_eq!(font(&source(count, body), "Sans"), Err(wrong.to_string()));
        }
        let text = source("1", "0x1,");
        assert_eq!(
            font(&text, "SansBold"),
            Err("no array `kSansBoldFontData`".to_string())
        );
        assert_eq!(
            font(text.trim_end().trim_end_matches(';'), "Sans"),
            Err("`kSansFontData` has no end".to_string())
        );
        assert_eq!(
            font(&text.replace("// ", "//"), "Sans"),
            Err("a head that is no comment: `//Copyright A`".to_string())
        );
    }

    // spec: none - phase plan E2b, sections 5 and 7: the 14 fonts have
    // 264,741 bytes, and they, the licence and the head are those of PDFium,
    // byte for byte, where its tree is there. Where it is not, DP008 holds
    // the hashes that this comparison gave.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn the_committed_fonts_are_those_of_pdfium() {
        let root = Path::new(crate::fixture_root());
        let committed = |path: &str| std::fs::read(root.join(path)).unwrap();
        let of = |name| committed(&format!("{FONTS_DIR}/{name}.cff")).len();
        assert_eq!(FONTS.into_iter().map(of).sum::<usize>(), 264_741);
        let files = std::fs::read_dir(root.join(FONTS_DIR)).unwrap().count();
        assert_eq!(files, 14);
        if root.join(PDFIUM).exists() {
            let taken = fonts(root).unwrap();
            assert_eq!(taken.len(), 16);
            for (path, _, data) in taken {
                assert!(committed(&path) == data, "{path}");
            }
        }
    }

    // spec: none - phase plan E2b, section 7: the crate includes the text of
    // every licence of its data, so that a part that comes later cannot be
    // left out of the notices.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn every_notice_is_in_the_crate() {
        let root = Path::new(crate::fixture_root());
        let source = std::fs::read_to_string(root.join("crates/pdf-font/src/bundled.rs")).unwrap();
        let mut names = Vec::new();
        for file in std::fs::read_dir(root.join(NOTICES_DIR)).unwrap() {
            let name = file.unwrap().file_name().into_string().unwrap();
            let included = format!("include_str!(\"../data/licences/{name}\"),");
            assert_eq!(source.matches(&included).count(), 1, "{name}");
            names.push(name);
        }
        assert_eq!(names.len(), 4, "{names:?}");
    }

    // spec: none - phase plan E2b, D10: "a test regenerates and compares
    // them"; and section 5: 297,000 bytes for all of them.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn the_committed_tables_are_those_of_the_files() {
        let root = Path::new(crate::fixture_root());
        let tables = tables(root).unwrap();
        let mut bytes = 0;
        for table in &tables {
            let path = root.join(TABLES_DIR).join(&table.name);
            assert!(
                std::fs::read(&path).unwrap() == table.packed,
                "{}",
                table.name
            );
            bytes += table.packed.len();
        }
        let files = std::fs::read_dir(root.join(TABLES_DIR)).unwrap().count();
        assert_eq!((tables.len(), files), (63, 63));
        assert!(bytes <= 297_000, "{bytes}");
    }
}
