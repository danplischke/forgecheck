//! JSON as RFC 8259 defines it. Phase plan E0, 2.2 and 4.1.
mod document;
mod parser;
mod schema;
mod writer;

use std::borrow::Cow;

pub use document::{Document, Node};
pub use parser::{MAX_DEPTH, parse, parse_within};
pub use schema::{SchemaError, SchemaErrorKind, check_schema, unmarked_free_text};
pub use writer::{WriteError, Writer};

/// A JSON value (RFC 8259, section 3): one of the four primitive kinds or
/// one of the two structured kinds of section 1.
///
/// Strings are borrowed from the text where it holds them without an escape
/// and owned where an escape had to be decoded.
///
/// Two values are equal when they are of the same kind and hold the same;
/// for objects that means the same members, each as often as in the other,
/// in any order and wherever they stood in a text (section 1 calls an
/// object unordered; section 4 says that software which does not depend on
/// member order is interoperable). Names and strings are compared
/// unescaped, scalar value by scalar value (section 8.3). A number read as
/// an integer and one read as binary64 are different values even where
/// they are numerically equal.
#[derive(Debug, Clone)]
pub enum Value<'a> {
    /// The literal name `null`.
    Null,
    /// The literal names `false` and `true`.
    Bool(bool),
    /// A number.
    Number(Number),
    /// A string: a sequence of Unicode scalar values.
    String(Cow<'a, str>),
    /// An array: its elements in the order of the text.
    Array(Vec<Value<'a>>),
    /// An object: its members in the order of the text, repeated names
    /// included.
    Object(Vec<Member<'a>>),
}

impl<'a> Value<'a> {
    /// The members of an object in the order of the text, repeated names
    /// included, each with its name, the offset of the name and the value;
    /// `None` for a value that is not an object.
    ///
    /// There is no lookup by name here, because a name may stand more than
    /// once; [`Document`] offers it after it has shown that none does.
    pub fn members(&self) -> Option<&[Member<'a>]> {
        match self {
            Value::Object(members) => Some(members),
            _ => None,
        }
    }
}

impl PartialEq for Value<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Number(a), Value::Number(b)) => a == b,
            (Value::String(a), Value::String(b)) => a == b,
            (Value::Array(a), Value::Array(b)) => a == b,
            (Value::Object(a), Value::Object(b)) => same_members(a, b),
            _ => false,
        }
    }
}

/// Whether two objects hold the same members, each as often as the other.
///
/// Both lists are sorted by name (references only; the comparison of two
/// `str` is by bytes, which for UTF-8 is the order of the scalar values),
/// which brings members of one name together in both. Where a name stands
/// once, that is one comparison of values; where it is repeated k times,
/// each of the k values looks for a partner among those not yet taken, at
/// most k * k comparisons. Time is O(n log n) for n members with distinct
/// names, memory two vectors of n references.
fn same_members(a: &[Member<'_>], b: &[Member<'_>]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    fn by_name<'m, 'a>(members: &'m [Member<'a>]) -> Vec<&'m Member<'a>> {
        let mut sorted: Vec<&Member<'_>> = members.iter().collect();
        sorted.sort_by(|x, y| x.name.cmp(&y.name));
        sorted
    }
    // mutant-equivalent: with one group per list, the partner search still compares names and
    // values, so the answer is the same; only the time grows to n * n
    fn same_name(x: &&Member<'_>, y: &&Member<'_>) -> bool {
        x.name == y.name
    }
    let (a, b) = (by_name(a), by_name(b));
    // The lists are equally long, so if every pair of groups is equally
    // long, there are equally many groups and `zip` drops none.
    for (group_a, group_b) in a.chunk_by(same_name).zip(b.chunk_by(same_name)) {
        if group_a.len() != group_b.len() {
            return false;
        }
        let mut free: Vec<&Member<'_>> = group_b.to_vec();
        for member in group_a {
            let partner = free
                .iter()
                .position(|other| other.name == member.name && other.value == member.value);
            match partner {
                Some(index) => {
                    free.swap_remove(index);
                }
                None => return false,
            }
        }
    }
    true
}

/// The first member, in the order of the list, whose name an earlier member
/// has already; `None` when all names are different.
///
/// The members are sorted by name (references only, and stably, so that
/// members of one name keep their order); the second of each run of equal
/// names is that name's first repetition, and the earliest of those is the
/// answer. O(n log n) time and one vector of n references, where comparing
/// each name with every other would be O(n * n).
fn first_repeat<'m, 'a>(members: &'m [Member<'a>]) -> Option<&'m Member<'a>> {
    let mut sorted: Vec<(usize, &Member<'_>)> = members.iter().enumerate().collect();
    sorted.sort_by(|x, y| x.1.name.cmp(&y.1.name));
    sorted
        .chunk_by(|x, y| x.1.name == y.1.name)
        .filter_map(|run| run.get(1))
        .min_by_key(|(index, _)| *index)
        .map(|(_, member)| *member)
}

/// A number, within the limits section 6 allows an implementation to set: an
/// integer of the text that fits `i64` is kept exactly; every other number
/// is the nearest IEEE 754 binary64 value and must be finite.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Number {
    /// A number written without fraction and exponent that fits `i64`.
    Int(i64),
    /// Any other number, as the nearest binary64 value.
    Float(f64),
}

/// A name/value pair of an object.
#[derive(Debug, Clone)]
pub struct Member<'a> {
    /// The name, unescaped.
    pub name: Cow<'a, str>,
    /// The offset in bytes of the quotation mark that opens the name in the
    /// text the member was read from; 0 for a member that was not read.
    pub offset: usize,
    /// The value.
    pub value: Value<'a>,
}

/// What is wrong with a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonErrorKind {
    /// The bytes begin like a literal name and are not `false`, `null` or
    /// `true`.
    Literal,
    /// The bytes begin like a number and do not follow the grammar of
    /// section 6: a digit is missing where the offset points.
    Number,
    /// A number outside the limits of [`Number`]: its nearest binary64 value
    /// is not finite.
    NumberRange,
    /// The text is not UTF-8 (section 8.1); the offset is that of the first
    /// byte that is not part of a well-formed sequence.
    InvalidUtf8,
    /// The text begins with a byte order mark (section 8.1).
    ByteOrderMark,
    /// A control character, U+0000 to U+001F, stands unescaped in a string
    /// (section 7).
    ControlCharacter,
    /// A reverse solidus in a string is followed by a character that begins
    /// no escape of section 7; the offset is that of the reverse solidus.
    Escape,
    /// `\u` is not followed by four hexadecimal digits; the offset is that
    /// of the reverse solidus.
    UnicodeEscape,
    /// A `\u` escape names a UTF-16 surrogate that is not half of a pair
    /// (section 8.2), so the string would not be a sequence of Unicode
    /// characters; the offset is that of the reverse solidus.
    UnpairedSurrogate,
    /// After an element of an array, neither a comma nor the closing
    /// bracket follows.
    ExpectedCommaOrEndOfArray,
    /// In an object, a member name (a string) or, directly after the opening
    /// bracket, the closing bracket must stand here.
    ExpectedName,
    /// After a member name, no colon follows.
    ExpectedColon,
    /// After a member of an object, neither a comma nor the closing bracket
    /// follows.
    ExpectedCommaOrEndOfObject,
    /// A value must stand here, and the byte begins none.
    ExpectedValue,
    /// The text ends where a token must follow.
    UnexpectedEnd,
    /// The value is complete and something other than whitespace follows it.
    TrailingData,
    /// Arrays and objects are nested more deeply than the limit allows.
    TooDeep,
    /// The text is longer than the limit allows.
    TooLong,
    /// An object holds this name more than once; the offset is that of the
    /// second. Only [`Document::strict`] reports it: the grammar allows a
    /// repeated name, and [`parse`] accepts it.
    RepeatedName(String),
}

/// An error and the offset of the byte it was found at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    /// The offset in bytes from the start of the text.
    pub offset: usize,
    /// What is wrong there.
    pub kind: JsonErrorKind,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Value<'_> {
        match parse(text.as_bytes()) {
            Ok(value) => value,
            Err(error) => panic!("{text}: {error:?}"),
        }
    }

    // spec: RFC8259:1:3 RFC8259:4:10 RFC8259:8.3:1 RFC8259:8.3:3
    // RFC 8259, section 1 "Introduction", L162-L163: "An object is an
    // unordered collection of zero or more name/value pairs"; section 4
    // "Objects", L348-L350: "Implementations whose behavior does not depend
    // on member ordering will be interoperable in the sense that they will
    // not be affected by these differences."; section 8.3 "String
    // Comparison", L532-L536: "Implementations that transform the textual
    // representation into sequences of Unicode code units and then perform
    // the comparison numerically, code unit by code unit, are interoperable";
    // L536-L539: "For example, implementations that compare strings with
    // escaped characters unconverted may incorrectly find that "a\\b" and
    // "a\u005Cb" are not equal." Two objects are equal when they hold the
    // same members, each as often as the other, in any order and at any
    // place of the text; names are compared unescaped.
    #[test]
    fn objects_are_equal_as_multisets_of_members() {
        assert_eq!(read("{}"), read("{ }"));
        assert_eq!(read(r#"{"a":1,"b":2}"#), read(r#"{"b":2,"a":1}"#));
        assert_eq!(read(r#"{"a":1}"#), read(r#"  {"a" : 1}"#));
        assert_eq!(read(r#"{"a\\b":1}"#), read(r#"{"a\u005Cb":1}"#));
        assert_eq!(read(r#"{"\u00e9":1}"#), read("{\"\u{e9}\":1}"));
        // Nested, with the order changed at both levels.
        assert_eq!(
            read(r#"{"x":{"a":1,"b":[{"c":2,"d":3}]},"y":null}"#),
            read(r#"{"y":null,"x":{"b":[{"d":3,"c":2}],"a":1}}"#)
        );
        // A different name, a different value, a member more or less.
        assert_ne!(read(r#"{"a":1}"#), read(r#"{"b":1}"#));
        assert_ne!(read(r#"{"a":1}"#), read(r#"{"a":2}"#));
        assert_ne!(read(r#"{"a":1}"#), read(r#"{"a":1,"b":2}"#));
        assert_ne!(read(r#"{"a":1,"b":2}"#), read(r#"{"a":1}"#));
        assert_ne!(read(r#"{"a":1,"b":2}"#), read(r#"{"a":2,"b":1}"#));
        assert_ne!(read(r#"{"a":1,"b":2}"#), read(r#"{"a":1,"c":2}"#));
        assert_ne!(read("{}"), read("[]"));
        assert_ne!(read("{}"), read("null"));
        // Repeated names: every member counts, as often as it stands there.
        assert_eq!(read(r#"{"a":1,"a":2}"#), read(r#"{"a":2,"a":1}"#));
        assert_eq!(
            read(r#"{"a":1,"b":0,"a":2}"#),
            read(r#"{"a":2,"a":1,"b":0}"#)
        );
        assert_ne!(read(r#"{"a":1,"a":2}"#), read(r#"{"a":1,"a":1}"#));
        // As many members, and one name of the first as often as all three
        // names of the second together.
        assert_ne!(
            read(r#"{"a":1,"b":1,"c":1}"#),
            read(r#"{"a":1,"a":1,"a":1}"#)
        );
        assert_ne!(
            read(r#"{"a":1,"a":1,"a":1}"#),
            read(r#"{"a":1,"b":1,"c":1}"#)
        );
        assert_ne!(read(r#"{"a":1,"a":1}"#), read(r#"{"a":1,"a":2}"#));
        assert_ne!(read(r#"{"a":1,"a":1}"#), read(r#"{"a":1}"#));
        assert_ne!(
            read(r#"{"a":1,"a":1,"a":2}"#),
            read(r#"{"a":1,"a":2,"a":2}"#)
        );
        // Arrays stay ordered (row RFC8259:1:4).
        assert_ne!(read("[1,2]"), read("[2,1]"));
        assert_eq!(read("[1,2]"), read("[1 , 2]"));
    }

    // spec: RFC8259:4:9
    // RFC 8259, section 4 "Objects", L331-L333: "When the names within an
    // object are not unique, the behavior of software that receives such an
    // object is unpredictable." Ours is fixed: `members` yields every member
    // in file order with the offset of the quotation mark that opens its
    // name; nothing is dropped and nothing wins. A value that is not an
    // object has no members, which is not the same as having none.
    #[test]
    fn members_yields_name_offset_and_value_in_file_order() {
        let value = read(r#" {"b":1,"a":[2],"b":"x"}"#);
        let members = value.members().unwrap();
        assert_eq!(members.len(), 3);
        assert_eq!(members[0].name, "b");
        assert_eq!(members[0].offset, 2);
        assert_eq!(members[0].value, Value::Number(Number::Int(1)));
        assert_eq!(members[1].name, "a");
        assert_eq!(members[1].offset, 8);
        assert_eq!(
            members[1].value,
            Value::Array(vec![Value::Number(Number::Int(2))])
        );
        assert_eq!(members[2].name, "b");
        assert_eq!(members[2].offset, 16);
        assert_eq!(members[2].value, Value::String("x".into()));
        assert_eq!(read("{}").members().map(<[Member<'_>]>::len), Some(0));
        for other in ["null", "true", "1", "\"a\"", "[{}]"] {
            assert!(read(other).members().is_none(), "{other}");
        }
    }

    fn fails(text: &str) -> (JsonErrorKind, usize) {
        match parse(text.as_bytes()) {
            Ok(value) => panic!("{text}: accepted as {value:?}"),
            Err(error) => (error.kind, error.offset),
        }
    }

    fn int(n: i64) -> Value<'static> {
        Value::Number(Number::Int(n))
    }

    fn float(x: f64) -> Value<'static> {
        Value::Number(Number::Float(x))
    }

    fn string(s: &'static str) -> Value<'static> {
        Value::String(Cow::Borrowed(s))
    }

    /// An object written down by hand: members in the order given.
    fn object(members: Vec<(&'static str, Value<'static>)>) -> Value<'static> {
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

    // spec: RFC8259:1:1 RFC8259:2:1 RFC8259:3:1 RFC8259:3:4
    // RFC 8259, section 1 "Introduction", L154-L155: "JSON can represent four
    // primitive types (strings, numbers, booleans, and null) and two
    // structured types (objects and arrays)."; section 2 "JSON Grammar",
    // L251: "A JSON text is a serialized value."; section 3 "Values",
    // L298-L299: "A JSON value MUST be an object, array, number, or string,
    // or one of the following three literal names"; L308: "value = false /
    // null / true / object / array / number / string". Each of the seven
    // alternatives is a whole text, not only an object or an array, and reads
    // as its own kind; a text that is none of them is rejected at its first
    // byte.
    #[test]
    fn a_text_is_one_value_of_any_of_the_seven_alternatives() {
        assert_eq!(read("false"), Value::Bool(false));
        assert_eq!(read("null"), Value::Null);
        assert_eq!(read("true"), Value::Bool(true));
        assert_eq!(read("{}"), Value::Object(Vec::new()));
        assert_eq!(read("[]"), Value::Array(Vec::new()));
        assert_eq!(read("0"), int(0));
        assert_eq!(read("\"\""), string(""));
        // The kinds are distinct: none equals another.
        let kinds = ["false", "null", "true", "{}", "[]", "0", "\"\""];
        for (i, a) in kinds.iter().enumerate() {
            for (j, b) in kinds.iter().enumerate() {
                assert_eq!(read(a) == read(b), i == j, "{a} {b}");
            }
        }
        assert_eq!(fails(""), (JsonErrorKind::UnexpectedEnd, 0));
        assert_eq!(fails(" "), (JsonErrorKind::UnexpectedEnd, 1));
        assert_eq!(fails("@"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails(","), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails(":"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("]"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("}"), (JsonErrorKind::ExpectedValue, 0));
        // One value, not two.
        assert_eq!(fails("1 2"), (JsonErrorKind::TrailingData, 2));
        assert_eq!(fails("{}{}"), (JsonErrorKind::TrailingData, 2));
        assert_eq!(fails("null,"), (JsonErrorKind::TrailingData, 4));
    }

    // spec: RFC8259:1:2
    // RFC 8259, section 1 "Introduction", L157: "A string is a sequence of
    // zero or more Unicode characters [UNICODE]." Zero characters: the empty
    // string is a value, an element and a member name.
    #[test]
    fn the_empty_string_is_a_value_and_a_member_name() {
        assert_eq!(read("\"\""), string(""));
        assert_eq!(
            read("[\"\",\"\"]"),
            Value::Array(vec![string(""), string("")])
        );
        assert_eq!(read("{\"\":\"\"}"), object(vec![("", string(""))]));
        let value = read("{\"\":1}");
        let members = value.members().unwrap();
        assert_eq!((members[0].name.as_ref(), members[0].offset), ("", 1));
        assert_ne!(read("\"\""), read("\" \""));
    }

    // spec: RFC8259:2:15 RFC8259:2:16
    // RFC 8259, section 2 "JSON Grammar", L248: "A JSON text is a sequence of
    // tokens."; L248-L249: "The set of tokens includes six structural
    // characters, strings, numbers, and three literal names." One text holds
    // a token of every class; a byte that belongs to no token is an error at
    // that byte, wherever a token may stand.
    #[test]
    fn a_text_is_a_sequence_of_tokens_of_four_classes() {
        assert_eq!(
            read(r#"{"s":[1,"t",false,null,true]}"#),
            object(vec![(
                "s",
                Value::Array(vec![
                    int(1),
                    string("t"),
                    Value::Bool(false),
                    Value::Null,
                    Value::Bool(true)
                ])
            )])
        );
        assert_eq!(fails("@"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("[@]"), (JsonErrorKind::ExpectedValue, 1));
        assert_eq!(fails("[1@]"), (JsonErrorKind::ExpectedCommaOrEndOfArray, 2));
        assert_eq!(fails("[1,@]"), (JsonErrorKind::ExpectedValue, 3));
        assert_eq!(fails("{@}"), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(fails("{\"a\"@}"), (JsonErrorKind::ExpectedColon, 4));
        assert_eq!(fails("{\"a\":@}"), (JsonErrorKind::ExpectedValue, 5));
        assert_eq!(
            fails("{\"a\":1@}"),
            (JsonErrorKind::ExpectedCommaOrEndOfObject, 6)
        );
        assert_eq!(fails("{\"a\":1,@}"), (JsonErrorKind::ExpectedName, 7));
        assert_eq!(fails("[]@"), (JsonErrorKind::TrailingData, 2));
        // Two tokens need no whitespace between them, and a token is not
        // split by any: `nu ll` is not `null`.
        assert_eq!(fails("nu ll"), (JsonErrorKind::Literal, 0));
        assert_eq!(fails("1 0"), (JsonErrorKind::TrailingData, 2));
        assert_eq!(fails("\u{a0}1"), (JsonErrorKind::ExpectedValue, 0));
    }

    // spec: RFC8259:9:2
    // RFC 8259, section 9 "Parsers", L545: "A JSON parser MAY accept non-JSON
    // forms or extensions." Ours accepts none (phase plan E0, 4.1): comments,
    // trailing commas, single quotes, bare words, NaN and the infinities, a
    // leading zero or plus sign, hexadecimal, a number without a digit on
    // either side of the point, a bare control character in a string, and
    // whitespace other than the four characters are all errors.
    #[test]
    fn no_extension_of_the_grammar_is_accepted() {
        assert_eq!(fails("// c\n1"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("/* c */ 1"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("1 // c"), (JsonErrorKind::TrailingData, 2));
        assert_eq!(
            fails("[1 /* c */]"),
            (JsonErrorKind::ExpectedCommaOrEndOfArray, 3)
        );
        assert_eq!(fails("# c\n1"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("[1,]"), (JsonErrorKind::ExpectedValue, 3));
        assert_eq!(fails("[,]"), (JsonErrorKind::ExpectedValue, 1));
        assert_eq!(fails("{\"a\":1,}"), (JsonErrorKind::ExpectedName, 7));
        assert_eq!(fails("'a'"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("{'a':1}"), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(fails("{a:1}"), (JsonErrorKind::ExpectedName, 1));
        assert_eq!(fails("[a]"), (JsonErrorKind::ExpectedValue, 1));
        assert_eq!(fails("NaN"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("nan"), (JsonErrorKind::Literal, 0));
        assert_eq!(fails("Infinity"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("-Infinity"), (JsonErrorKind::Number, 1));
        assert_eq!(fails("undefined"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("01"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(fails("-01"), (JsonErrorKind::TrailingData, 2));
        assert_eq!(fails("+1"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("0x10"), (JsonErrorKind::TrailingData, 1));
        assert_eq!(fails(".5"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("1."), (JsonErrorKind::Number, 2));
        assert_eq!(fails("\"a\tb\""), (JsonErrorKind::ControlCharacter, 2));
        assert_eq!(fails("\"a\nb\""), (JsonErrorKind::ControlCharacter, 2));
        assert_eq!(fails("\"\\'\""), (JsonErrorKind::Escape, 1));
        assert_eq!(fails("\u{b}1"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("\u{c}1"), (JsonErrorKind::ExpectedValue, 0));
        assert_eq!(fails("1\u{2028}"), (JsonErrorKind::TrailingData, 1));
    }

    // spec: RFC8259:13:1 RFC8259:13:2
    // RFC 8259, section 13 "Examples", L643: "This is a JSON object:" and the
    // text of L645-L658; L660-L661: "Its Image member is an object whose
    // Thumbnail member is an object and whose IDs member is an array of
    // numbers." The expected value is written by hand from the printed text.
    #[test]
    fn the_object_example_of_section_13_reads_as_printed() {
        let text = r#"      {
            "Image": {
                "Width":  800,
                "Height": 600,
                "Title":  "View from 15th Floor",
                "Thumbnail": {
                    "Url":    "http://www.example.com/image/481989943",
                    "Height": 125,
                    "Width":  100
                },
                "Animated" : false,
                "IDs": [116, 943, 234, 38793]
              }
          }"#;
        let value = read(text);
        assert_eq!(
            value,
            object(vec![(
                "Image",
                object(vec![
                    ("Width", int(800)),
                    ("Height", int(600)),
                    ("Title", string("View from 15th Floor")),
                    (
                        "Thumbnail",
                        object(vec![
                            ("Url", string("http://www.example.com/image/481989943")),
                            ("Height", int(125)),
                            ("Width", int(100)),
                        ])
                    ),
                    ("Animated", Value::Bool(false)),
                    (
                        "IDs",
                        Value::Array(vec![int(116), int(943), int(234), int(38793)])
                    ),
                ])
            )])
        );
        // The structure the RFC describes, and the file order of the names.
        let top = value.members().unwrap();
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].name, "Image");
        let image = top[0].value.members().unwrap();
        let names: Vec<&str> = image.iter().map(|m| m.name.as_ref()).collect();
        assert_eq!(
            names,
            ["Width", "Height", "Title", "Thumbnail", "Animated", "IDs"]
        );
        assert_eq!(image[3].value.members().unwrap().len(), 3);
        let Value::Array(ids) = &image[5].value else {
            panic!("IDs is not an array");
        };
        assert_eq!(ids.len(), 4);
        assert!(ids.iter().all(|id| matches!(id, Value::Number(_))));
    }

    // spec: RFC8259:13:3
    // RFC 8259, section 13 "Examples", L679: "This is a JSON array containing
    // two objects:" and the text of L681-L702. The expected value is written
    // by hand from the printed text: the latitudes and longitudes are
    // non-integer numbers, the zip codes are strings.
    #[test]
    fn the_array_example_of_section_13_reads_as_printed() {
        let text = r#"      [
            {
               "precision": "zip",
               "Latitude":  37.7668,
               "Longitude": -122.3959,
               "Address":   "",
               "City":      "SAN FRANCISCO",
               "State":     "CA",
               "Zip":       "94107",
               "Country":   "US"
            },
            {
               "precision": "zip",
               "Latitude":  37.371991,
               "Longitude": -122.026020,
               "Address":   "",
               "City":      "SUNNYVALE",
               "State":     "CA",
               "Zip":       "94085",
               "Country":   "US"
            }
          ]"#;
        let Value::Array(elements) = read(text) else {
            panic!("not an array");
        };
        assert_eq!(elements.len(), 2);
        assert_eq!(
            elements[0],
            object(vec![
                ("precision", string("zip")),
                ("Latitude", float(37.7668)),
                ("Longitude", float(-122.3959)),
                ("Address", string("")),
                ("City", string("SAN FRANCISCO")),
                ("State", string("CA")),
                ("Zip", string("94107")),
                ("Country", string("US")),
            ])
        );
        assert_eq!(
            elements[1],
            object(vec![
                ("precision", string("zip")),
                ("Latitude", float(37.371991)),
                ("Longitude", float(-122.02602)),
                ("Address", string("")),
                ("City", string("SUNNYVALE")),
                ("State", string("CA")),
                ("Zip", string("94085")),
                ("Country", string("US")),
            ])
        );
        assert_ne!(elements[0].members().unwrap()[6].value, int(94107));
    }

    // spec: RFC8259:13:4
    // RFC 8259, section 13 "Examples", L704: "Here are three small JSON texts
    // containing only values:" and the texts of L706, L708 and L710.
    #[test]
    fn the_three_small_texts_of_section_13_read_as_printed() {
        assert_eq!(read("\"Hello world!\""), string("Hello world!"));
        assert_eq!(read("42"), int(42));
        assert_eq!(read("true"), Value::Bool(true));
    }
}
