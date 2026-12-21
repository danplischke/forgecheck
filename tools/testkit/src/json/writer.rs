//! The writer.

use super::{MAX_DEPTH, Number, Value, first_repeat};

/// 2^53 - 1: section 6 calls the integers from its negative to itself
/// interoperable, because every binary64 reader holds them exactly.
const MAX_INTEGER: u64 = (1 << 53) - 1;

/// Why a value cannot be written as JSON that every reader understands
/// alike.
#[derive(Debug, Clone, PartialEq)]
pub enum WriteError {
    /// An object holds this name more than once.
    RepeatedName(String),
    /// An integer outside [-(2^53)+1, 2^53-1], the range section 6 calls
    /// interoperable.
    IntegerRange(i64),
    /// A number that is infinite or not a number; the grammar of section 6
    /// has no text for it.
    NonFinite,
    /// Arrays and objects are nested more deeply than
    /// [`MAX_DEPTH`](super::MAX_DEPTH), so the reader would refuse the text.
    TooDeep,
}

/// Writes values as JSON texts.
#[derive(Debug, Default, Clone, Copy)]
pub struct Writer;

impl Writer {
    /// A writer.
    // mutant-equivalent: `Writer` is a unit struct, whose derived `Default` is the same value
    pub fn new() -> Writer {
        Writer
    }

    /// The JSON text of `value`.
    pub fn write(&self, value: &Value<'_>) -> Result<String, WriteError> {
        let mut out = String::new();
        write_value(&mut out, value, 0)?;
        Ok(out)
    }
}

/// Appends the text of `value` (section 3), around which `depth` arrays
/// and objects are open. The function calls itself for each level of
/// nesting, and at most [`MAX_DEPTH`] times.
fn write_value(out: &mut String, value: &Value<'_>, depth: usize) -> Result<(), WriteError> {
    // mutant-equivalent: (`>=` to `==` only) depth starts at 0 and grows by one per call, and
    // the call at MAX_DEPTH returns, so depth never exceeds it
    if matches!(value, Value::Array(_) | Value::Object(_)) && depth >= MAX_DEPTH {
        return Err(WriteError::TooDeep);
    }
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(false) => out.push_str("false"),
        Value::Bool(true) => out.push_str("true"),
        Value::Number(Number::Int(n)) => {
            if n.unsigned_abs() > MAX_INTEGER {
                return Err(WriteError::IntegerRange(*n));
            }
            out.push_str(&n.to_string());
        }
        Value::Number(Number::Float(x)) => {
            if !x.is_finite() {
                return Err(WriteError::NonFinite);
            }
            // The standard library's `Debug` form of a finite `f64` is the
            // shortest decimal that reads back to the same value, with
            // either a fraction part (`1.0`) or an exponent (`1e300`), and
            // every such form is a `number` of section 6.
            out.push_str(&format!("{x:?}"));
        }
        Value::String(string) => write_string(out, string),
        Value::Object(members) => {
            if let Some(member) = first_repeat(members) {
                return Err(WriteError::RepeatedName(member.name.to_string()));
            }
            out.push('{');
            for (index, member) in members.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_string(out, &member.name);
                out.push(':');
                write_value(out, &member.value, depth + 1)?;
            }
            out.push('}');
        }
        Value::Array(elements) => {
            out.push('[');
            for (index, element) in elements.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_value(out, element, depth + 1)?;
            }
            out.push(']');
        }
    }
    Ok(())
}

/// Appends `string` as a `string` of section 7.
fn write_string(out: &mut String, string: &str) {
    out.push('"');
    for c in string.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // The other control characters, U+0000 to U+001F: `\u00` and
            // the two hexadecimal digits of the code point.
            '\u{0}'..='\u{1f}' => {
                out.push_str(&format!("\\u{:04X}", u32::from(c)));
            }
            // Everything else is `unescaped`. `out` is a `String`, so the
            // text is UTF-8 and holds scalar values only: no surrogate
            // can be written, escaped or not.
            _ => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::super::{Member, parse};
    use super::*;
    use std::borrow::Cow;

    fn written(value: &Value<'_>) -> String {
        match Writer::new().write(value) {
            Ok(text) => text,
            Err(error) => panic!("{value:?}: {error:?}"),
        }
    }

    // spec: RFC8259:3:5 RFC8259:3:6 RFC8259:3:7 RFC8259:3:2
    // RFC 8259, section 3 "Values", L310: "false = %x66.61.6c.73.65 ;
    // false"; L312: "null = %x6e.75.6c.6c ; null"; L314: "true =
    // %x74.72.75.65 ; true"; L305: "The literal names MUST be lowercase."
    // The writer emits exactly these bytes.
    #[test]
    fn the_literal_names_are_written_in_lower_case() {
        assert_eq!(
            written(&Value::Bool(false)).as_bytes(),
            [0x66, 0x61, 0x6c, 0x73, 0x65]
        );
        assert_eq!(written(&Value::Null).as_bytes(), [0x6e, 0x75, 0x6c, 0x6c]);
        assert_eq!(
            written(&Value::Bool(true)).as_bytes(),
            [0x74, 0x72, 0x75, 0x65]
        );
    }

    fn refused(value: &Value<'_>) -> WriteError {
        match Writer::new().write(value) {
            Ok(text) => panic!("{value:?}: written as {text}"),
            Err(error) => error,
        }
    }

    fn int(n: i64) -> Value<'static> {
        Value::Number(Number::Int(n))
    }

    fn float(x: f64) -> Value<'static> {
        Value::Number(Number::Float(x))
    }

    // spec: RFC8259:6:19 RFC8259:6:1 RFC8259:6:2 RFC8259:6:3 RFC8259:6:8 RFC8259:6:10 RFC8259:6:14 RFC8259:6:15 RFC8259:6:17
    // RFC 8259, section 6 "Numbers", L419-L422: "numbers that are integers
    // and are in the range [-(2**53)+1, (2**53)-1] are interoperable in the
    // sense that implementations will agree exactly on their numeric
    // values."; L365: "A number is represented in base 10 using decimal
    // digits."; L367-L368 (the optional minus sign); L368-L369: "Leading
    // zeros are not allowed."; L380, L384, L399, L401, L405 (the productions
    // number, digit1-9, int, minus, zero). The writer emits an integer in
    // base 10, a minus sign only for a negative one, no plus sign and no
    // leading zero, and only inside the range: 2**53 - 1 = 9007199254740991
    // is written, 2**53 is a typed error, on both sides of zero.
    #[test]
    fn integers_are_written_in_base_10_and_only_in_the_interoperable_range() {
        assert_eq!(written(&int(0)), "0");
        assert_eq!(written(&int(7)), "7");
        assert_eq!(written(&int(-1)), "-1");
        assert_eq!(written(&int(10)), "10");
        assert_eq!(written(&int(1234567890)), "1234567890");
        assert_eq!(written(&int(9007199254740991)), "9007199254740991");
        assert_eq!(written(&int(-9007199254740991)), "-9007199254740991");
        assert_eq!(
            refused(&int(9007199254740992)),
            WriteError::IntegerRange(9007199254740992)
        );
        assert_eq!(
            refused(&int(-9007199254740992)),
            WriteError::IntegerRange(-9007199254740992)
        );
        assert_eq!(refused(&int(i64::MAX)), WriteError::IntegerRange(i64::MAX));
        assert_eq!(refused(&int(i64::MIN)), WriteError::IntegerRange(i64::MIN));
    }

    // spec: RFC8259:6:20 RFC8259:6:7 RFC8259:6:4 RFC8259:6:5 RFC8259:6:6 RFC8259:6:9 RFC8259:6:11 RFC8259:6:12 RFC8259:6:13 RFC8259:6:18
    // RFC 8259, section 6 "Numbers", L408-L413: "Since software that
    // implements IEEE 754 binary64 (double precision) numbers [IEEE754] is
    // generally available and widely used, good interoperability can be
    // achieved by implementations that expect no more precision or range
    // than these provide"; L377-L378: "Numeric values that cannot be
    // represented in the grammar below (such as Infinity and NaN) are not
    // permitted."; L371, L373-L375 and the productions of L382, L386, L388,
    // L390 (fraction and exponent); L407-L408 (limits on range and
    // precision). A binary64 number is written with the fewest digits that
    // read back to the same bits, always with a fraction or an exponent (so
    // that it reads back as a non-integer number), with a digit on both
    // sides of the point; infinities and NaN are a typed error.
    #[test]
    fn binary64_numbers_are_written_shortest_and_non_finite_ones_are_refused() {
        assert_eq!(written(&float(1.5)), "1.5");
        assert_eq!(written(&float(-1.5)), "-1.5");
        assert_eq!(written(&float(0.1)), "0.1");
        assert_eq!(written(&float(37.7668)), "37.7668");
        assert_eq!(written(&float(-122.02602)), "-122.02602");
        // 0.1 + 0.2 in binary64 is not 0.3; 17 digits tell them apart.
        assert_eq!(written(&float(0.1 + 0.2)), "0.30000000000000004");
        assert_eq!(written(&float(0.3)), "0.3");
        // An integral binary64 value keeps a fraction part.
        assert_eq!(written(&float(1.0)), "1.0");
        assert_eq!(written(&float(0.0)), "0.0");
        assert_eq!(written(&float(-0.0)), "-0.0");
        assert_eq!(written(&float(100.0)), "100.0");
        // The exponent form: e, an optional minus sign, digits.
        assert_eq!(written(&float(1e300)), "1e300");
        assert_eq!(written(&float(-2.5e-300)), "-2.5e-300");
        assert_eq!(written(&float(f64::MAX)), "1.7976931348623157e308");
        assert_eq!(
            written(&float(f64::MIN_POSITIVE)),
            "2.2250738585072014e-308"
        );
        assert_eq!(written(&float(5e-324)), "5e-324");
        assert_eq!(refused(&float(f64::INFINITY)), WriteError::NonFinite);
        assert_eq!(refused(&float(f64::NEG_INFINITY)), WriteError::NonFinite);
        assert_eq!(refused(&float(f64::NAN)), WriteError::NonFinite);
    }

    fn string(s: &str) -> Value<'_> {
        Value::String(Cow::Borrowed(s))
    }

    // spec: RFC8259:7:2 writer RFC8259:7:25 writer RFC8259:7:1 RFC8259:7:7 RFC8259:7:8 RFC8259:7:9 RFC8259:7:11 RFC8259:7:12 RFC8259:7:13 RFC8259:7:14 RFC8259:7:15 RFC8259:7:16 RFC8259:7:17 RFC8259:7:18 RFC8259:7:22
    // RFC 8259, section 7 "Strings", L427-L431: "A string begins and ends
    // with quotation marks. All Unicode characters may be placed within the
    // quotation marks, except for the characters that MUST be escaped:
    // quotation mark, reverse solidus, and the control characters (U+0000
    // through U+001F)."; L442-L443 and the productions of L461-L477. The
    // writer escapes exactly those 34 characters: the quotation mark and the
    // reverse solidus by their two-character escapes, the five control
    // characters that have a two-character escape by it, and the other 27 by
    // the six-character escape with upper-case hexadecimal digits.
    #[test]
    fn the_characters_that_must_be_escaped_are_escaped() {
        assert_eq!(written(&string("")), "\"\"");
        assert_eq!(written(&string("abc")), "\"abc\"");
        assert_eq!(written(&string("a\"b")), r#""a\"b""#);
        assert_eq!(written(&string("\\")), r#""\\""#);
        assert_eq!(written(&string("\u{8}")), r#""\b""#);
        assert_eq!(written(&string("\u{c}")), r#""\f""#);
        assert_eq!(written(&string("\n")), r#""\n""#);
        assert_eq!(written(&string("\r")), r#""\r""#);
        assert_eq!(written(&string("\t")), r#""\t""#);
        assert_eq!(written(&string("\u{0}")), r#""\u0000""#);
        assert_eq!(written(&string("\u{1}")), r#""\u0001""#);
        assert_eq!(written(&string("\u{b}")), r#""\u000B""#);
        assert_eq!(written(&string("\u{1b}")), r#""\u001B""#);
        assert_eq!(written(&string("\u{1f}")), r#""\u001F""#);
        // Every control character: none is written raw.
        for code in 0u8..0x20 {
            let text = written(&string(&char::from(code).to_string()));
            let expected = match code {
                0x08 => "\"\\b\"".to_string(),
                0x09 => "\"\\t\"".to_string(),
                0x0A => "\"\\n\"".to_string(),
                0x0C => "\"\\f\"".to_string(),
                0x0D => "\"\\r\"".to_string(),
                _ => format!(
                    "\"\\u00{}{}\"",
                    code / 16,
                    char::from(b"0123456789ABCDEF"[usize::from(code % 16)])
                ),
            };
            assert_eq!(text, expected);
        }
        // Several in one string, between characters that stay as they are.
        assert_eq!(written(&string("a\"\\\n\u{0}z")), r#""a\"\\\n\u0000z""#);
    }

    // spec: RFC8259:7:19 RFC8259:7:3 RFC8259:7:10 RFC8259:8.1:1 writer RFC8259:8.2:2 RFC8259:7:6
    // RFC 8259, section 7 "Strings", L479: "unescaped = %x20-21 / %x23-5B /
    // %x5D-10FFFF"; L433: "Any character may be escaped." (may: the writer
    // escapes none it need not, the solidus of L467 included); section 8.1
    // "Character Encoding", L485-L486: "JSON text exchanged between systems
    // that are not part of a closed ecosystem MUST be encoded using UTF-8
    // [RFC3629]."; section 8.2 "Unicode Characters", L513-L516: "When all the
    // strings represented in a JSON text are composed entirely of Unicode
    // characters [UNICODE] (however escaped), then that JSON text is
    // interoperable"; section 7, L455-L457 (the surrogate pair escape, which
    // the writer never uses). Every other character is written as itself, in
    // UTF-8.
    #[test]
    fn every_other_character_is_written_as_itself_in_utf_8() {
        assert_eq!(written(&string(" !#[]~")), "\" !#[]~\"");
        assert_eq!(written(&string("/")), "\"/\"");
        assert_eq!(written(&string("'")), "\"'\"");
        assert_eq!(written(&string("\u{7f}")).as_bytes(), [0x22, 0x7F, 0x22]);
        assert_eq!(
            written(&string("\u{80}")).as_bytes(),
            [0x22, 0xC2, 0x80, 0x22]
        );
        assert_eq!(
            written(&string("\u{e9}")).as_bytes(),
            [0x22, 0xC3, 0xA9, 0x22]
        );
        assert_eq!(
            written(&string("\u{2028}")).as_bytes(),
            [0x22, 0xE2, 0x80, 0xA8, 0x22]
        );
        assert_eq!(
            written(&string("\u{ffff}")).as_bytes(),
            [0x22, 0xEF, 0xBF, 0xBF, 0x22]
        );
        // The G clef of section 7: four bytes of UTF-8, not twelve characters.
        assert_eq!(
            written(&string("\u{1D11E}")).as_bytes(),
            [0x22, 0xF0, 0x9D, 0x84, 0x9E, 0x22]
        );
        assert_eq!(
            written(&string("\u{10FFFF}")).as_bytes(),
            [0x22, 0xF4, 0x8F, 0xBF, 0xBF, 0x22]
        );
    }

    // spec: RFC8259:8.1:2
    // RFC 8259, section 8.1 "Character Encoding", L494-L495: "Implementations
    // MUST NOT add a byte order mark (U+FEFF) to the beginning of a
    // networked-transmitted JSON text." No text of the writer begins with
    // EF BB BF, whatever the value is; U+FEFF inside a string is a character
    // like any other and follows the quotation mark.
    #[test]
    fn no_byte_order_mark_is_written() {
        assert_eq!(written(&Value::Null).as_bytes()[0], b'n');
        assert_eq!(written(&int(1)).as_bytes()[0], b'1');
        assert_eq!(
            written(&string("\u{feff}")).as_bytes(),
            [0x22, 0xEF, 0xBB, 0xBF, 0x22]
        );
    }

    // spec: RFC8259:5:1 RFC8259:5:2 RFC8259:5:3 RFC8259:2:3 RFC8259:2:5 RFC8259:2:8 RFC8259:1:4
    // RFC 8259, section 5 "Arrays", L354-L355: "An array structure is
    // represented as square brackets surrounding zero or more values (or
    // elements). Elements are separated by commas."; L357: "array =
    // begin-array [ value *( value-separator value ) ] end-array"; section 2,
    // L261, L265, L271 (begin-array, end-array, value-separator); section 1,
    // L166: "An array is an ordered sequence of zero or more values." The
    // writer emits the brackets, one comma between two elements and none
    // after the last, and the elements in the order given.
    #[test]
    fn an_array_is_written_in_brackets_with_single_commas_in_order() {
        assert_eq!(written(&Value::Array(Vec::new())), "[]");
        assert_eq!(written(&Value::Array(vec![int(1)])), "[1]");
        assert_eq!(
            written(&Value::Array(vec![
                int(2),
                string("a"),
                Value::Null,
                int(1)
            ])),
            "[2,\"a\",null,1]"
        );
        assert_eq!(
            written(&Value::Array(vec![
                Value::Array(Vec::new()),
                Value::Array(vec![Value::Bool(true), Value::Array(vec![float(0.5)])]),
            ])),
            "[[],[true,[0.5]]]"
        );
    }

    /// An object written down by hand: members in the order given.
    fn object<'a>(members: Vec<(&'a str, Value<'a>)>) -> Value<'a> {
        Value::Object(
            members
                .into_iter()
                .map(|(name, value)| Member {
                    name: Cow::Borrowed(name),
                    offset: 0,
                    value,
                })
                .collect(),
        )
    }

    // spec: RFC8259:4:1 RFC8259:4:2 RFC8259:4:3 RFC8259:4:4 RFC8259:4:6 RFC8259:4:7 RFC8259:4:10 writer RFC8259:2:4 RFC8259:2:6 RFC8259:2:7 RFC8259:2:8
    // RFC 8259, section 4 "Objects", L318-L322: "An object structure is
    // represented as a pair of curly brackets surrounding zero or more
    // name/value pairs (or members). A name is a string. A single colon
    // comes after each name, separating the name from the value. A single
    // comma separates a value from a following name."; L324: "object =
    // begin-object [ member *( value-separator member ) ] end-object"; L327:
    // "member = string name-separator value"; L348-L350: "Implementations
    // whose behavior does not depend on member ordering will be
    // interoperable in the sense that they will not be affected by these
    // differences."; section 2, L263, L267, L269, L271 (begin-object,
    // end-object, name-separator, value-separator). The writer emits the
    // brackets, each name as a string (escaped as any string), one colon,
    // one comma between two members and none after the last, and the
    // members in the order the caller gives, so that the same value always
    // gives the same text.
    #[test]
    fn an_object_is_written_in_brackets_with_its_members_in_the_order_given() {
        assert_eq!(written(&object(Vec::new())), "{}");
        assert_eq!(written(&object(vec![("a", int(1))])), "{\"a\":1}");
        assert_eq!(
            written(&object(vec![
                ("b", int(1)),
                ("a", Value::Null),
                ("c", string("x"))
            ])),
            "{\"b\":1,\"a\":null,\"c\":\"x\"}"
        );
        assert_eq!(
            written(&object(vec![("a", int(1)), ("b", int(2))])),
            "{\"a\":1,\"b\":2}"
        );
        assert_eq!(
            written(&object(vec![("b", int(2)), ("a", int(1))])),
            "{\"b\":2,\"a\":1}"
        );
        assert_eq!(
            written(&object(vec![(
                "",
                object(vec![("x", Value::Array(vec![object(Vec::new())]))])
            )])),
            "{\"\":{\"x\":[{}]}}"
        );
        assert_eq!(
            written(&object(vec![("a\"\\\n\u{1}\u{e9}", int(1))])),
            r#"{"a\"\\\n\u0001é":1}"#
        );
    }

    // spec: RFC8259:4:5 writer RFC8259:4:8
    // RFC 8259, section 4 "Objects", L322: "The names within an object SHOULD
    // be unique."; L329-L331: "An object whose names are all unique is
    // interoperable in the sense that all software implementations receiving
    // that object will agree on the name-value mappings." The writer never
    // emits a repeated name: an object that holds one, at any depth, is a
    // typed error that carries the name, and nothing is written. Names are
    // compared as the strings they are, so names that differ only in case
    // are different.
    #[test]
    fn an_object_with_a_repeated_name_is_not_written() {
        assert_eq!(
            refused(&object(vec![("a", int(1)), ("a", int(2))])),
            WriteError::RepeatedName("a".to_string())
        );
        assert_eq!(
            refused(&object(vec![("a", int(1)), ("a", int(1))])),
            WriteError::RepeatedName("a".to_string())
        );
        assert_eq!(
            refused(&object(vec![
                ("b", int(1)),
                ("a", int(2)),
                ("c", int(3)),
                ("a", int(4))
            ])),
            WriteError::RepeatedName("a".to_string())
        );
        // Of two repeated names, the one whose repetition comes first.
        assert_eq!(
            refused(&object(vec![
                ("x", int(1)),
                ("y", int(2)),
                ("y", int(3)),
                ("x", int(4))
            ])),
            WriteError::RepeatedName("y".to_string())
        );
        assert_eq!(
            refused(&object(vec![
                ("y", int(1)),
                ("x", int(2)),
                ("x", int(3)),
                ("y", int(4))
            ])),
            WriteError::RepeatedName("x".to_string())
        );
        assert_eq!(
            refused(&Value::Array(vec![object(vec![(
                "k",
                object(vec![("", int(1)), ("", int(2))])
            )])])),
            WriteError::RepeatedName(String::new())
        );
        assert_eq!(
            written(&object(vec![("a", int(1)), ("A", int(2)), ("aa", int(3))])),
            "{\"a\":1,\"A\":2,\"aa\":3}"
        );
        // The same name in two different objects is no repetition.
        assert_eq!(
            written(&Value::Array(vec![
                object(vec![("a", int(1))]),
                object(vec![("a", object(vec![("a", int(1))]))])
            ])),
            "[{\"a\":1},{\"a\":{\"a\":1}}]"
        );
    }

    // spec: RFC8259:9:4
    // RFC 8259, section 9 "Parsers", L548-L549: "An implementation may set
    // limits on the maximum depth of nesting." The reader's limit is 64, so
    // the writer refuses what the reader would not take back: 64 arrays or
    // objects, one inside the other, are written, 65 are a typed error.
    #[test]
    fn nesting_of_64_is_written_and_of_65_is_refused() {
        fn arrays(depth: usize) -> Value<'static> {
            let mut value = Value::Array(Vec::new());
            for _ in 1..depth {
                value = Value::Array(vec![value]);
            }
            value
        }
        fn objects(depth: usize) -> Value<'static> {
            let mut value = int(1);
            for _ in 0..depth {
                value = object(vec![("a", value)]);
            }
            value
        }
        assert_eq!(written(&arrays(1)), "[]");
        assert_eq!(
            written(&arrays(64)),
            format!("{}{}", "[".repeat(64), "]".repeat(64))
        );
        assert_eq!(refused(&arrays(65)), WriteError::TooDeep);
        assert_eq!(
            written(&objects(64)),
            format!("{}1{}", "{\"a\":".repeat(64), "}".repeat(64))
        );
        assert_eq!(refused(&objects(65)), WriteError::TooDeep);
        // Side by side is not nested: 100 arrays in one are depth 2.
        let wide = Value::Array((0..100).map(|_| Value::Array(Vec::new())).collect());
        assert_eq!(written(&wide), format!("[{}[]]", "[],".repeat(99)));
    }

    // spec: RFC8259:10:1 writer RFC8259:2:1 RFC8259:2:2 RFC8259:2:9 RFC8259:2:10 RFC8259:2:11 RFC8259:2:12 RFC8259:2:13
    // RFC 8259, section 10 "Generators", L555-L556: "A JSON generator
    // produces JSON text. The resulting text MUST strictly conform to the
    // JSON grammar."; section 2 "JSON Grammar", L251: "A JSON text is a
    // serialized value."; L257: "JSON-text = ws value ws"; L287-L288:
    // "Insignificant whitespace is allowed before or after any of the six
    // structural characters." and the production ws of L289-L294. Checked by
    // example here (the property test over generated values is step A5):
    // each text below is written by hand in the writer's form, without any
    // insignificant whitespace; the reader accepts it, and writing what was
    // read gives the same bytes back. A value of any kind is a text.
    #[test]
    fn what_the_writer_writes_the_reader_reads_back() {
        let texts = [
            "null",
            "false",
            "true",
            "0",
            "-1",
            "9007199254740991",
            "1.5",
            "-0.0",
            "1e300",
            "5e-324",
            "\"\"",
            r#""a\"\\\b\f\n\r\t\u0000\u001F/ é""#,
            "\"\u{1D11E}\u{feff}\u{2028}\"",
            "[]",
            "{}",
            "[[],{},[{}],{\"a\":[]}]",
            r#"{"Image":{"Width":800,"Height":600,"Title":"View from 15th Floor","Thumbnail":{"Url":"http://www.example.com/image/481989943","Height":125,"Width":100},"Animated":false,"IDs":[116,943,234,38793]}}"#,
            r#"[{"precision":"zip","Latitude":37.7668,"Longitude":-122.3959,"Address":"","City":"SAN FRANCISCO","State":"CA","Zip":"94107","Country":"US"}]"#,
        ];
        for text in texts {
            let value = match parse(text.as_bytes()) {
                Ok(value) => value,
                Err(error) => panic!("{text}: {error:?}"),
            };
            assert_eq!(written(&value), text);
        }
        // The four whitespace characters are written only inside strings,
        // and there escaped or as the space itself.
        let value = parse(b" [ 1 ,\t{ \"a b\" :\r\n\"\\t\" } ] ").unwrap();
        assert_eq!(written(&value), r#"[1,{"a b":"\t"}]"#);
        // A number keeps its kind and its bits through the writer.
        for x in [
            0.0f64,
            -0.0,
            1.0,
            1e16,
            1e21,
            1e-7,
            0.1,
            123456789.125,
            f64::MAX,
            5e-324,
        ] {
            let text = written(&float(x));
            match parse(text.as_bytes()) {
                Ok(Value::Number(Number::Float(y))) => {
                    assert_eq!(y.to_bits(), x.to_bits(), "{text}")
                }
                other => panic!("{text}: {other:?}"),
            }
        }
        for n in [0i64, -1, 9007199254740991, -9007199254740991] {
            assert_eq!(parse(written(&int(n)).as_bytes()), Ok(int(n)));
        }
    }

    use crate::prop::Source;

    /// A string of at most 6 characters: those the writer must escape,
    /// those at the edges of the UTF-8 lengths and of the surrogate gap, or
    /// any scalar value.
    fn generated_text(source: &mut Source) -> String {
        const SPECIAL: [char; 18] = [
            'a',
            'b',
            ' ',
            '"',
            '\\',
            '/',
            '\u{0}',
            '\n',
            '\u{1f}',
            '\u{7f}',
            'é',
            '\u{2028}',
            '\u{feff}',
            '\u{d7ff}',
            '\u{e000}',
            '\u{ffff}',
            '\u{10000}',
            '\u{10ffff}',
        ];
        let character = |s: &mut Source| match SPECIAL.get(s.size(SPECIAL.len())) {
            Some(special) => *special,
            // A surrogate is no scalar value; U+FFFD stands in for it.
            None => u32::try_from(s.choice(0x10FFFF))
                .ok()
                .and_then(char::from_u32)
                .unwrap_or('\u{fffd}'),
        };
        source.list(6, character).into_iter().collect()
    }

    /// 2**53 - 1, the largest integer of the interoperable range.
    const LARGEST: i64 = 9007199254740991;

    /// A number: one of the edges, or any `i64`, or any `f64`. When
    /// `writable`, an integer outside the range is replaced by its
    /// remainder modulo 2**53, and an infinity or NaN by the finite number
    /// with the top bit of the exponent cleared.
    fn generated_number(source: &mut Source, writable: bool) -> Number {
        const INTS: [i64; 10] = [
            0,
            1,
            -1,
            10,
            LARGEST,
            -LARGEST,
            LARGEST + 1,
            -LARGEST - 1,
            i64::MAX,
            i64::MIN,
        ];
        const FLOATS: [f64; 13] = [
            0.0,
            -0.0,
            1.0,
            0.1,
            -1.5,
            1e21,
            1e-7,
            5e-324,
            f64::MAX,
            f64::MIN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
        ];
        let number = match source.choice(3) {
            0 => Number::Int(source.pick(&INTS).copied().unwrap_or(0)),
            1 => Number::Int(i64::from_le_bytes(source.choice(u64::MAX).to_le_bytes())),
            2 => Number::Float(source.pick(&FLOATS).copied().unwrap_or(0.0)),
            _ => Number::Float(f64::from_bits(source.choice(u64::MAX))),
        };
        match number {
            Number::Int(n) if writable => Number::Int(n % (LARGEST + 1)),
            Number::Float(x) if writable && !x.is_finite() => {
                Number::Float(f64::from_bits(x.to_bits() & !(1 << 62)))
            }
            other => other,
        }
    }

    /// A value with at most `depth` levels of arrays and objects, each of
    /// at most 4 parts. Names come from a short list, so that they repeat;
    /// when `writable`, a member whose name an earlier member has is left
    /// out, and the numbers are those the writer takes.
    fn generated_value(source: &mut Source, depth: u32, writable: bool) -> Value<'static> {
        const NAMES: [&str; 6] = ["", "a", "b", "A", "é", "\n"];
        let kinds = if depth == 0 { 3 } else { 5 };
        match source.choice(kinds) {
            0 => Value::Null,
            1 => Value::Bool(source.bool()),
            2 => Value::Number(generated_number(source, writable)),
            3 => Value::String(Cow::Owned(generated_text(source))),
            4 => Value::Array(source.list(4, |s| generated_value(s, depth - 1, writable))),
            _ => {
                let parts = source.list(4, |s| {
                    let name = if s.bool() {
                        generated_text(s)
                    } else {
                        s.pick(&NAMES).copied().unwrap_or("").to_string()
                    };
                    (name, generated_value(s, depth - 1, writable))
                });
                let mut members: Vec<Member<'static>> = Vec::new();
                for (name, value) in parts {
                    if writable && members.iter().any(|member| member.name == name) {
                        continue;
                    }
                    members.push(Member {
                        name: Cow::Owned(name),
                        offset: 0,
                        value,
                    });
                }
                Value::Object(members)
            }
        }
    }

    // spec: RFC8259:10:1
    // RFC 8259, section 10 "Generators", L555-L556: "A JSON generator
    // produces JSON text. The resulting text MUST strictly conform to the
    // JSON grammar." Phase plan E0, 4.6: "JSON `parse(write(v)) == v`".
    // Every generated value that the writer may take (unique names,
    // integers of the interoperable range, finite numbers; up to three
    // levels of nesting) is written; the reader, which accepts the grammar
    // and nothing more, reads the text as an equal value; and that value is
    // written as the same text, so numbers keep their kind and their bits
    // (the texts of -0.0 and 0.0 differ, where the values compare equal).
    #[test]
    fn every_written_value_is_read_back_equal() {
        crate::prop::check(
            "json_write_parse_round_trip",
            crate::prop::cases(),
            |source| generated_value(source, 3, true),
            |value| {
                let text = Writer::new()
                    .write(value)
                    .map_err(|error| format!("refused: {error:?}"))?;
                let read = parse(text.as_bytes()).map_err(|error| format!("{text}: {error:?}"))?;
                if read != *value {
                    return Err(format!("{text} read as {read:?}"));
                }
                let again = Writer::new()
                    .write(&read)
                    .map_err(|error| format!("{text}, read, is refused: {error:?}"))?;
                if again != text {
                    return Err(format!("{text} written again as {again}"));
                }
                Ok(())
            },
        );
    }

    /// `value` and every value inside it.
    fn parts<'v>(value: &'v Value<'static>, found: &mut Vec<&'v Value<'static>>) {
        found.push(value);
        match value {
            Value::Array(elements) => elements.iter().for_each(|element| parts(element, found)),
            Value::Object(members) => members
                .iter()
                .for_each(|member| parts(&member.value, found)),
            _ => {}
        }
    }

    /// Whether an object holds `name` twice, by comparing every pair.
    fn repeats(members: &[Member<'_>], name: Option<&str>) -> bool {
        members.iter().enumerate().any(|(index, member)| {
            name.is_none_or(|name| member.name == name)
                && members
                    .iter()
                    .skip(index + 1)
                    .any(|later| later.name == member.name)
        })
    }

    /// What in a written text is not interoperable or not allowed, read
    /// from the text alone.
    fn discouraged(text: &str) -> Result<(), String> {
        if !text.starts_with(|c: char| "\"[{-0123456789tfn".contains(c)) {
            return Err(format!("{text:?} does not begin with a value"));
        }
        let mut characters = text.chars();
        while let Some(c) = characters.next() {
            if c < ' ' {
                return Err(format!("{text:?} holds a raw control character"));
            }
            if c != '\\' {
                continue;
            }
            match characters.next() {
                Some('u') => {
                    let digits: String = characters.by_ref().take(4).collect();
                    match u32::from_str_radix(&digits, 16) {
                        Ok(code) if code < 0x20 && digits.len() == 4 => {}
                        _ => return Err(format!("{text:?}: escape \\u{digits}")),
                    }
                }
                Some('"' | '\\' | 'b' | 'f' | 'n' | 'r' | 't') => {}
                other => return Err(format!("{text:?}: escape {other:?}")),
            }
        }
        Ok(())
    }

    // spec: RFC8259:4:5 writer RFC8259:4:8 RFC8259:6:7 RFC8259:6:19 RFC8259:7:2 writer RFC8259:8.1:2 RFC8259:8.2:2
    // RFC 8259, section 4 "Objects", L322: "The names within an object SHOULD
    // be unique."; L329-L331: "An object whose names are all unique is
    // interoperable in the sense that all software implementations receiving
    // that object will agree on the name-value mappings."; section 6
    // "Numbers", L377-L378: "Numeric values that cannot be represented in
    // the grammar below (such as Infinity and NaN) are not permitted.";
    // L419-L422: "numbers that are integers and are in the range
    // [-(2**53)+1, (2**53)-1] are interoperable in the sense that
    // implementations will agree exactly on their numeric values."; section
    // 7 "Strings", L427-L431: "All Unicode characters may be placed within
    // the quotation marks, except for the characters that MUST be escaped:
    // quotation mark, reverse solidus, and the control characters (U+0000
    // through U+001F)."; section 8.1, L494-L495: "Implementations MUST NOT
    // add a byte order mark (U+FEFF) to the beginning of a
    // networked-transmitted JSON text."; section 8.2, L513-L516: "When all
    // the strings represented in a JSON text are composed entirely of
    // Unicode characters [UNICODE] (however escaped), then that JSON text is
    // interoperable". Phase plan E0, 4.1: "a writer property test shows we
    // never emit the discouraged form". For every generated value, writable
    // or not: a text is written only when no object in the value repeats a
    // name, every integer is in the range and every number is finite, and
    // the text then begins with the value, holds no control character, and
    // no escape other than those of the characters that must be escaped
    // (so none for a surrogate); a refusal names a defect the value has.
    #[test]
    fn the_writer_never_emits_the_discouraged_forms() {
        crate::prop::check(
            "json_writer_emits_only_interoperable_texts",
            crate::prop::cases(),
            |source| generated_value(source, 3, false),
            |value| {
                let mut all = Vec::new();
                parts(value, &mut all);
                let repeated = |name: Option<&str>| {
                    all.iter()
                        .any(|part| matches!(part, Value::Object(m) if repeats(m, name)))
                };
                let out_of_range = |n: i64| !(-LARGEST..=LARGEST).contains(&n);
                let holds = |number: &dyn Fn(&Number) -> bool| {
                    all.iter()
                        .any(|part| matches!(part, Value::Number(n) if number(n)))
                };
                match Writer::new().write(value) {
                    Ok(text) => {
                        if repeated(None) {
                            return Err(format!("{text}: a repeated name is written"));
                        }
                        if holds(&|n| matches!(n, Number::Int(n) if out_of_range(*n))) {
                            return Err(format!("{text}: an integer outside the range"));
                        }
                        if holds(&|n| matches!(n, Number::Float(x) if !x.is_finite())) {
                            return Err(format!("{text}: a number that is not finite"));
                        }
                        discouraged(&text)
                    }
                    Err(WriteError::RepeatedName(name)) if repeated(Some(&name)) => Ok(()),
                    Err(WriteError::IntegerRange(n))
                        if out_of_range(n)
                            && holds(&|m| matches!(m, Number::Int(m) if *m == n)) =>
                    {
                        Ok(())
                    }
                    Err(WriteError::NonFinite)
                        if holds(&|n| matches!(n, Number::Float(x) if !x.is_finite())) =>
                    {
                        Ok(())
                    }
                    Err(error) => Err(format!("refused without cause: {error:?}")),
                }
            },
        );
    }
}
