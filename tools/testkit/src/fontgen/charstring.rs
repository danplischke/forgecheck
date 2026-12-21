//! Charstrings from text, for tests: `0 0 rmoveto 100 hlineto endchar`.

use super::cff::number;

/// The operators of Type 2 by name (Adobe Technical Note 5177, Appendix A,
/// pp. 31-32).
const TYPE2: [(&str, &[u8]); 48] = [
    ("hstem", &[1]),
    ("vstem", &[3]),
    ("vmoveto", &[4]),
    ("rlineto", &[5]),
    ("hlineto", &[6]),
    ("vlineto", &[7]),
    ("rrcurveto", &[8]),
    ("endchar", &[14]),
    ("hstemhm", &[18]),
    ("hintmask", &[19]),
    ("cntrmask", &[20]),
    ("rmoveto", &[21]),
    ("hmoveto", &[22]),
    ("vstemhm", &[23]),
    ("rcurveline", &[24]),
    ("rlinecurve", &[25]),
    ("vvcurveto", &[26]),
    ("hhcurveto", &[27]),
    ("vhcurveto", &[30]),
    ("hvcurveto", &[31]),
    ("dotsection", &[12, 0]),
    ("hflex", &[12, 34]),
    ("flex", &[12, 35]),
    ("hflex1", &[12, 36]),
    ("flex1", &[12, 37]),
    ("callsubr", &[10]),
    ("callgsubr", &[29]),
    ("return", &[11]),
    ("and", &[12, 3]),
    ("or", &[12, 4]),
    ("not", &[12, 5]),
    ("abs", &[12, 9]),
    ("add", &[12, 10]),
    ("sub", &[12, 11]),
    ("div", &[12, 12]),
    ("neg", &[12, 14]),
    ("eq", &[12, 15]),
    ("drop", &[12, 18]),
    ("put", &[12, 20]),
    ("get", &[12, 21]),
    ("ifelse", &[12, 22]),
    ("random", &[12, 23]),
    ("mul", &[12, 24]),
    ("sqrt", &[12, 26]),
    ("dup", &[12, 27]),
    ("exch", &[12, 28]),
    ("index", &[12, 29]),
    ("roll", &[12, 30]),
];

/// The commands of Type 1 by name (Adobe Type 1 Font Format, Appendix 2, p.
/// 89 (95)).
const TYPE1: [(&str, &[u8]); 25] = [
    ("hstem", &[1]),
    ("vstem", &[3]),
    ("vmoveto", &[4]),
    ("rlineto", &[5]),
    ("hlineto", &[6]),
    ("vlineto", &[7]),
    ("rrcurveto", &[8]),
    ("closepath", &[9]),
    ("callsubr", &[10]),
    ("return", &[11]),
    ("hsbw", &[13]),
    ("endchar", &[14]),
    ("rmoveto", &[21]),
    ("hmoveto", &[22]),
    ("vhcurveto", &[30]),
    ("hvcurveto", &[31]),
    ("dotsection", &[12, 0]),
    ("vstem3", &[12, 1]),
    ("hstem3", &[12, 2]),
    ("seac", &[12, 6]),
    ("sbw", &[12, 7]),
    ("div", &[12, 12]),
    ("callothersubr", &[12, 16]),
    ("pop", &[12, 17]),
    ("setcurrentpoint", &[12, 33]),
];

/// The Type 2 charstring that `text` spells: names of operators, integers of
/// 16 bits in their shortest form, and bytes as `0x80FF`.
///
/// # Panics
///
/// On any other word.
pub fn type2(text: &str) -> Vec<u8> {
    spell(text, &TYPE2, |value| {
        i16::try_from(value).ok().map(|value| number(value.into()))
    })
}

/// The Type 1 charstring that `text` spells, as [`type2`], with integers of
/// 32 bits (6.2, p. 48 (54)). It is not encrypted.
///
/// # Panics
///
/// On any other word.
pub fn type1(text: &str) -> Vec<u8> {
    spell(text, &TYPE1, |value| {
        Some(match value {
            -1131..=1131 => number(value),
            _ => [&[255][..], &value.to_be_bytes()].concat(),
        })
    })
}

fn spell(
    text: &str,
    commands: &[(&str, &[u8])],
    number: impl Fn(i32) -> Option<Vec<u8>>,
) -> Vec<u8> {
    let mut out = Vec::new();
    for word in text.split_whitespace() {
        if let Some((_, code)) = commands.iter().find(|(name, _)| *name == word) {
            out.extend(*code);
        } else if let Some(digits) = word.strip_prefix("0x") {
            out.extend((0..digits.len()).step_by(2).map(|at| {
                let byte = digits
                    .get(at..at + 2)
                    .map(|two| u8::from_str_radix(two, 16));
                let Some(Ok(byte)) = byte else {
                    panic!("no bytes: {word}");
                };
                byte
            }));
        } else if let Some(bytes) = word.parse().ok().and_then(&number) {
            out.extend(bytes);
        } else {
            panic!("no word of a charstring: {word}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{type1, type2};

    // spec: none - phase plan E2b, 4.2: the writer of test fonts is held
    // against bytes it did not make: the example of 5177, p. 25, with the
    // codes of its Appendix A, p. 31, and the numbers of its Table 1, p. 13.
    #[test]
    fn a_charstring_is_spelled_as_the_specification_codes_it() {
        assert_eq!(
            type2("280 100 -70 40 hstemhm 400 50 hintmask 0xa0"),
            [0xF7, 0xAC, 0xEF, 0x45, 0xB3, 18, 0xF8, 0x24, 0xBD, 19, 0xA0]
        );
        assert_eq!(type2("1132 flex1 hflex"), [28, 0x04, 0x6C, 12, 37, 12, 34]);
        assert_eq!(
            type2("callsubr callgsubr return roll"),
            [10, 29, 11, 12, 30]
        );
    }

    // spec: none - the same for Type 1: the example of the Type 1 book, 6.6,
    // pp. 58-59 (64-65), with its bytes, the numbers of p. 48 (54) and the
    // codes of p. 89 (95).
    #[test]
    fn a_type_1_charstring_is_spelled_as_the_book_codes_it() {
        assert_eq!(
            type1("50 800 hsbw 700 hlineto -600 hlineto closepath endchar"),
            [0xBD, 0xF9, 0xB4, 13, 0xF9, 0x50, 6, 0xFC, 0xEC, 6, 9, 14]
        );
        assert_eq!(
            type1("1131 1132 -1132 100000"),
            [
                0xFA, 0xFF, 0xFF, 0, 0, 0x04, 0x6C, 0xFF, 0xFF, 0xFF, 0xFB, 0x94, 0xFF, 0, 1, 0x86,
                0xA0
            ]
        );
        assert_eq!(
            type1("pop seac callothersubr 0x0F"),
            [12, 17, 12, 6, 12, 16, 15]
        );
    }

    // spec: none - the same: a word that is misspelt must not become a font.
    #[test]
    #[should_panic(expected = "no word of a charstring: rmove")]
    fn an_unknown_word_is_refused() {
        type2("0 0 rmove");
    }

    // spec: none - the same for a byte of one digit.
    #[test]
    #[should_panic(expected = "no bytes: 0xA01")]
    fn half_a_byte_is_refused() {
        type2("0xA01");
    }
}
